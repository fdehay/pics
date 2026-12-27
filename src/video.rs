//! Video playback through mpv. mpv writes video frames as JPEGs while playing
//! the original audio stream, so pause and mute operate on one synchronized
//! process instead of two independent decoders.

use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub duration: Option<f64>,
    pub has_audio: bool,
}

#[derive(Debug)]
pub struct Poll {
    pub finished: bool,
    pub position: Option<f64>,
}

/// Probe the streams needed to display and time a video.
pub fn probe(path: &Path) -> Result<Info, String> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .map_err(|error| format!("Could not start ffprobe: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Could not inspect {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let value: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        format!(
            "Could not read ffprobe output for {}: {error}",
            path.display()
        )
    })?;
    parse_info(&value).ok_or_else(|| format!("No usable video stream in {}", path.display()))
}

fn parse_info(value: &Value) -> Option<Info> {
    let streams = value.get("streams")?.as_array()?;
    let video = streams
        .iter()
        .find(|stream| stream.get("codec_type").and_then(Value::as_str) == Some("video"))?;
    let width = video.get("width")?.as_u64()?.try_into().ok()?;
    let height = video.get("height")?.as_u64()?.try_into().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    let duration = value
        .pointer("/format/duration")
        .and_then(number)
        .or_else(|| video.get("duration").and_then(number));
    let has_audio = streams
        .iter()
        .any(|stream| stream.get("codec_type").and_then(Value::as_str) == Some("audio"));
    Some(Info {
        width,
        height,
        duration,
        has_audio,
    })
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

/// A running mpv process and its temporary frame directory.
pub struct Player {
    child: Child,
    ipc: BufReader<std::os::unix::net::UnixStream>,
    // Keeping the TempDir alive keeps all frames and the IPC socket alive.
    _temp: TempDir,
    frames: PathBuf,
    log: PathBuf,
    pub info: Info,
    next_request: u64,
}

impl Player {
    pub fn start(path: &Path, muted: bool, paused: bool) -> Result<Self, String> {
        let info = probe(path)?;
        let temp = video_tempdir()?;
        let frames = temp.path().join("frames");
        fs::create_dir(&frames)
            .map_err(|error| format!("Could not create video frame folder: {error}"))?;
        let socket = temp.path().join("mpv.sock");
        let log = temp.path().join("mpv.log");
        let log_file =
            File::create(&log).map_err(|error| format!("Could not create mpv log: {error}"))?;

        let mut command = Command::new("mpv");
        command
            .arg("--no-config")
            .arg("--input-terminal=no")
            .arg("--input-default-bindings=no")
            .arg("--msg-level=all=warn")
            .arg(format!("--input-ipc-server={}", socket.display()))
            .arg("--vo=image")
            .arg(format!("--vo-image-outdir={}", frames.display()))
            .arg("--vo-image-format=jpg")
            .arg("--vo-image-jpeg-quality=85")
            // Bound both dimensions, including portrait phone recordings.
            .arg("--vf=scale=1280:720:force_original_aspect_ratio=decrease")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log_file));
        if muted {
            command.arg("--mute");
        }
        if paused {
            command.arg("--pause");
        }
        // Useful for headless testing and machines without an audio device.
        if let Ok(audio_output) =
            std::env::var("PICS_MPV_AO").or_else(|_| std::env::var("PIC_MPV_AO"))
        {
            command.arg(format!("--ao={audio_output}"));
        }
        command.arg(path);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start mpv for {}: {error}", path.display()))?;
        let stream = match connect_ipc(&socket, &mut child) {
            Ok(stream) => stream,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(with_log(error, &log));
            }
        };
        Ok(Self {
            child,
            ipc: BufReader::new(stream),
            _temp: temp,
            frames,
            log,
            info,
            next_request: 0,
        })
    }

    /// Poll process completion and the current playback position.
    pub fn poll(&mut self) -> Result<Poll, String> {
        if let Some(status) = self
            .child
            .try_wait()
            .map_err(|error| format!("Could not check mpv: {error}"))?
        {
            if status.success() {
                return Ok(Poll {
                    finished: true,
                    position: None,
                });
            }
            return Err(with_log(format!("mpv exited with {status}"), &self.log));
        }
        let position = self
            .get_property("time-pos")
            .ok()
            .and_then(|value| value.as_f64());
        Ok(Poll {
            finished: false,
            position,
        })
    }

    pub fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        self.set_property("pause", Value::Bool(paused))
    }

    pub fn set_muted(&mut self, muted: bool) -> Result<(), String> {
        self.set_property("mute", Value::Bool(muted))
    }

    /// The newest complete frame written by mpv. mpv writes JPEGs directly to
    /// their final filenames, so wait for the end marker before decoding them.
    /// The image crate otherwise accepts truncated JPEGs and displays grey
    /// areas instead of returning an error.
    pub fn latest_frame(&self) -> Option<PathBuf> {
        latest_frame_in(&self.frames)
    }

    fn set_property(&mut self, name: &str, value: Value) -> Result<(), String> {
        let response = self.request(json!(["set_property", name, value]))?;
        if response.get("error").and_then(Value::as_str) == Some("success") {
            Ok(())
        } else {
            Err(format!(
                "mpv could not change {name}: {}",
                response
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error")
            ))
        }
    }

    fn get_property(&mut self, name: &str) -> Result<Value, String> {
        let response = self.request(json!(["get_property", name]))?;
        if response.get("error").and_then(Value::as_str) == Some("success") {
            Ok(response.get("data").cloned().unwrap_or(Value::Null))
        } else {
            Err(format!(
                "mpv could not read {name}: {}",
                response
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error")
            ))
        }
    }

    fn request(&mut self, command: Value) -> Result<Value, String> {
        self.next_request = self.next_request.wrapping_add(1);
        let request_id = self.next_request;
        let message = json!({"command": command, "request_id": request_id});
        let mut bytes = serde_json::to_vec(&message)
            .map_err(|error| format!("Could not encode mpv command: {error}"))?;
        bytes.push(b'\n');
        self.ipc
            .get_mut()
            .write_all(&bytes)
            .map_err(|error| format!("Could not send mpv command: {error}"))?;

        // mpv can emit asynchronous events before the response. Wait for the
        // response carrying our request id rather than assuming line order.
        for _ in 0..32 {
            let mut line = String::new();
            let count = self
                .ipc
                .read_line(&mut line)
                .map_err(|error| format!("Could not read mpv response: {error}"))?;
            if count == 0 {
                return Err("mpv closed its control connection".into());
            }
            let response: Value = serde_json::from_str(line.trim())
                .map_err(|error| format!("Invalid mpv response: {error}"))?;
            if response.get("request_id").and_then(Value::as_u64) == Some(request_id) {
                return Ok(response);
            }
        }
        Err("mpv did not answer the control command".into())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn video_tempdir() -> Result<TempDir, String> {
    let base = Path::new("/tmp/opencode");
    fs::create_dir_all(base)
        .map_err(|error| format!("Could not create {}: {error}", base.display()))?;
    tempfile::Builder::new()
        .prefix("pics-video-")
        .tempdir_in(base)
        .map_err(|error| format!("Could not create video temporary folder: {error}"))
}

fn connect_ipc(socket: &Path, child: &mut Child) -> Result<std::os::unix::net::UnixStream, String> {
    for _ in 0..100 {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("Could not check mpv: {error}"))?
        {
            return Err(format!("mpv exited before accepting controls: {status}"));
        }
        match std::os::unix::net::UnixStream::connect(socket) {
            Ok(stream) => {
                stream
                    .set_read_timeout(Some(Duration::from_millis(250)))
                    .map_err(|error| format!("Could not configure mpv control: {error}"))?;
                return Ok(stream);
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    Err("Timed out waiting for mpv controls".into())
}

fn with_log(message: String, log: &Path) -> String {
    let details = fs::read_to_string(log).unwrap_or_default();
    let details = details.trim();
    if details.is_empty() {
        message
    } else {
        let details: String = details.chars().take(500).collect();
        format!("{message}: {details}")
    }
}

fn latest_frame_in(directory: &Path) -> Option<PathBuf> {
    let mut frames: Vec<PathBuf> = fs::read_dir(directory)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "jpg"))
        .collect();
    frames.sort();
    frames.into_iter().rev().find(|path| is_complete_jpeg(path))
}

/// mpv writes directly to the final JPEG filename. A complete JPEG ends in
/// `FF D9`; checking that marker avoids decoding a partially written frame.
fn is_complete_jpeg(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let Ok(length) = file.metadata().map(|metadata| metadata.len()) else {
        return false;
    };
    if length < 4 || file.seek(SeekFrom::End(-2)).is_err() {
        return false;
    }
    let mut marker = [0; 2];
    file.read_exact(&mut marker).is_ok() && marker == [0xff, 0xd9]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_video_and_audio_stream_information() {
        let value = json!({
            "streams": [
                {"codec_type": "video", "width": 1920, "height": 1080},
                {"codec_type": "audio"}
            ],
            "format": {"duration": "12.5"}
        });
        assert_eq!(
            parse_info(&value),
            Some(Info {
                width: 1920,
                height: 1080,
                duration: Some(12.5),
                has_audio: true,
            })
        );
    }

    fn write_jpeg(path: &Path) {
        image::RgbImage::from_pixel(2, 2, image::Rgb([255, 0, 0]))
            .save_with_format(path, image::ImageFormat::Jpeg)
            .unwrap();
    }

    #[test]
    fn latest_frame_ignores_other_files_and_uses_numeric_names() {
        let directory = tempfile::tempdir().unwrap();
        write_jpeg(&directory.path().join("00000002.jpg"));
        write_jpeg(&directory.path().join("00000010.jpg"));
        std::fs::write(directory.path().join("notes.txt"), b"ignored").unwrap();
        assert_eq!(
            latest_frame_in(directory.path()),
            Some(directory.path().join("00000010.jpg"))
        );
    }

    #[test]
    fn latest_frame_waits_for_a_complete_jpeg() {
        let directory = tempfile::tempdir().unwrap();
        let complete = directory.path().join("00000002.jpg");
        let partial = directory.path().join("00000010.jpg");
        write_jpeg(&complete);
        write_jpeg(&partial);
        let bytes = std::fs::read(&partial).unwrap();
        std::fs::write(&partial, &bytes[..bytes.len() - 2]).unwrap();

        assert!(!is_complete_jpeg(&partial));
        assert_eq!(latest_frame_in(directory.path()), Some(complete));
    }
}

use fs2::FileExt;
use notify::{RecursiveMode, Watcher};
use pics::browser::FolderBrowser;
use pics::config;
use pics::decode::{self, Pixels};
use pics::library;
use pics::playback::{self, Options, Slideshow};
use pics::theme::{self, Palette};
use pics::video;
use slint::{ComponentHandle, Image, ModelRc, Timer, VecModel};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

slint::include_modules!();

/// How often the UI thread checks the clock, the watcher and the decoder.
const TICK: Duration = Duration::from_millis(50);
/// A burst of filesystem events (e.g. saving a file) turns into one rescan
/// this long after the last event.
const RESCAN_DELAY: Duration = Duration::from_millis(400);
#[derive(Clone)]
struct DecodeRequest {
    generation: u64,
    path: PathBuf,
}

struct DecodeResult {
    generation: u64,
    path: PathBuf,
    outcome: Result<Pixels, String>,
}

/// Loads pictures off the UI thread. Only the most recent request is decoded;
/// stale results are dropped. A completed request stays requested so polling
/// the current picture does not decode it again.
struct Wheels {
    jobs: mpsc::Sender<DecodeRequest>,
    results: mpsc::Receiver<DecodeResult>,
    requested: Option<DecodeRequest>,
    outcome: Option<Result<Pixels, String>>,
    next_generation: u64,
}

impl Wheels {
    fn new() -> Self {
        let (jobs, job_rx) = mpsc::channel::<DecodeRequest>();
        let (result_tx, results) = mpsc::channel::<DecodeResult>();
        std::thread::spawn(move || {
            while let Ok(mut latest) = job_rx.recv() {
                // Drain to the newest request before decoding: scrubbing with
                // the arrows should not queue pictures already passed.
                while let Ok(newer) = job_rx.try_recv() {
                    latest = newer;
                }
                let outcome = decode::decode(&latest.path);
                if result_tx
                    .send(DecodeResult {
                        generation: latest.generation,
                        path: latest.path,
                        outcome,
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        Self {
            jobs,
            results,
            requested: None,
            outcome: None,
            next_generation: 0,
        }
    }

    /// Ask for `path` once, unless the picture or its contents were invalidated.
    fn request(&mut self, path: &Path) {
        if self
            .requested
            .as_ref()
            .is_some_and(|request| request.path.as_path() == path)
        {
            return;
        }
        let request = DecodeRequest {
            generation: self.next_generation,
            path: path.to_path_buf(),
        };
        self.next_generation = self.next_generation.wrapping_add(1);
        self.outcome = None;
        let _ = self.jobs.send(request.clone());
        self.requested = Some(request);
    }

    /// Discard the current request and any result that may still be in flight.
    /// The next request for the same path gets a new generation.
    fn invalidate(&mut self) {
        self.requested = None;
        self.outcome = None;
    }

    /// Collect decodes that still match `wanted`; keep the latest one.
    fn collect(&mut self, wanted: &Path) {
        while let Ok(result) = self.results.try_recv() {
            let Some(request) = self.requested.as_ref() else {
                continue;
            };
            if result.generation != request.generation
                || result.path.as_path() != wanted
                || request.path.as_path() != wanted
            {
                continue;
            }
            self.outcome = Some(result.outcome);
        }
    }

    fn take_outcome(&mut self) -> Option<Result<Pixels, String>> {
        self.outcome.take()
    }
}

struct VideoPlayback {
    path: PathBuf,
    player: video::Player,
    last_frame: Option<PathBuf>,
    position: f64,
    duration: f64,
    paused: bool,
    muted: bool,
    finished: bool,
}

impl VideoPlayback {
    fn start(path: PathBuf, muted: bool, paused: bool) -> Result<Self, String> {
        let player = video::Player::start(&path, muted, paused)?;
        let duration = player.info.duration.unwrap_or(0.0);
        Ok(Self {
            path,
            player,
            last_frame: None,
            position: 0.0,
            duration,
            paused,
            muted,
            finished: false,
        })
    }

    fn sync_controls(&mut self, playing: bool, muted: bool) -> Result<(), String> {
        let paused = !playing;
        if self.paused != paused {
            self.player.set_paused(paused)?;
            self.paused = paused;
        }
        if self.muted != muted {
            self.player.set_muted(muted)?;
            self.muted = muted;
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<bool, String> {
        if self.finished {
            return Ok(true);
        }
        let poll = self.player.poll()?;
        if let Some(position) = poll.position {
            self.position = position;
        }
        if poll.finished {
            self.finished = true;
        }
        Ok(poll.finished)
    }

    fn progress(&self) -> f32 {
        if self.finished {
            1.0
        } else if self.duration > 0.0 {
            (self.position as f32 / self.duration as f32).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// What the window currently shows besides the metadata: whether a decoded
/// picture is on screen and the transient status line.
struct View {
    shown: Option<PathBuf>,
    status: String,
    video: Option<VideoPlayback>,
    video_failed: Option<PathBuf>,
    muted: bool,
    browser: FolderBrowser,
}

impl View {
    fn new() -> Self {
        Self {
            shown: None,
            status: String::new(),
            video: None,
            video_failed: None,
            muted: false,
            browser: FolderBrowser::default(),
        }
    }
}

fn apply_palette(window: &PicsWindow, palette: &Palette) {
    window.set_theme_accent(palette.accent.to_slint());
    window.set_theme_accent_foreground(palette.accent_foreground.to_slint());
    window.set_theme_yellow(palette.yellow.to_slint());
    window.set_theme_background(palette.background.to_slint());
    window.set_theme_foreground(palette.foreground.to_slint());
    window.set_theme_selection(palette.selection.to_slint());
    window.set_theme_muted(palette.muted.to_slint());
    window.set_theme_lighter_background(palette.lighter_background.to_slint());
}

fn watch_theme(window: &PicsWindow, path: PathBuf) -> Result<notify::RecommendedWatcher, String> {
    let window_weak = window.as_weak();
    let watched_path = path.clone();
    let theme_dir = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| path.clone());
    let current_dir = theme_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| theme_dir.clone());
    let omarchy_dir = current_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| current_dir.clone());

    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else {
            return;
        };
        if !should_reload_theme(&event, &watched_path) {
            return;
        }
        let window_weak = window_weak.clone();
        let path = watched_path.clone();
        let _ = window_weak.upgrade_in_event_loop(move |window| {
            apply_palette(&window, &Palette::load(&path));
        });
    })
    .map_err(|error| format!("Could not watch the Omarchy theme: {error}"))?;

    // Non-recursive on the three directories that matter: theme switches
    // replace `current` or `theme`, ordinary edits touch colors.toml directly.
    for directory in [&theme_dir, &current_dir, &omarchy_dir] {
        watcher
            .watch(directory, RecursiveMode::NonRecursive)
            .map_err(|error| format!("Could not watch the Omarchy theme: {error}"))?;
    }
    Ok(watcher)
}

fn is_theme_component(name: &std::ffi::OsStr) -> bool {
    name == "colors.toml" || name == "light.mode" || name == "current" || name == "theme"
}

fn should_reload_theme(event: &notify::Event, watched_path: &Path) -> bool {
    // Reading a theme file produces access events. Reloading on those events
    // would read it again and keep the event loop busy forever.
    if event.kind.is_access() {
        return false;
    }
    // Ignore unrelated Omarchy state changes (shell activity etc.).
    event.paths.iter().any(|event_path| {
        event_path == watched_path || event_path.file_name().is_some_and(is_theme_component)
    })
}

/// Watch every combined slideshow root. Any change only raises a flag that the
/// timer debounces before rescanning. Missing saved roots are ignored until
/// they exist; an explicitly supplied command-line root is validated in `run`.
fn watch_folders(
    folders: &[PathBuf],
    dirty: Arc<AtomicBool>,
) -> Result<notify::RecommendedWatcher, String> {
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else {
            return;
        };
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        dirty.store(true, Ordering::SeqCst);
    })
    .map_err(|error| format!("Could not watch pictures: {error}"))?;
    let mut watched = BTreeSet::new();
    for folder in folders {
        if folder.is_dir() && watched.insert(folder.clone()) {
            watcher
                .watch(folder, RecursiveMode::Recursive)
                .map_err(|error| format!("Could not watch {}: {error}", folder.display()))?;
        }
    }
    Ok(watcher)
}

fn instance_lock(path: &Path) -> Result<fs::File, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| format!("Could not open the instance lock: {error}"))?;
    file.try_lock_exclusive()
        .map_err(|_| "pics is already running".to_string())?;
    Ok(file)
}

fn main() {
    match playback::parse_args(std::env::args().skip(1)) {
        Ok(None) => {}
        Ok(Some(options)) => {
            if let Err(error) = run(options) {
                eprintln!("pics: {error}");
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("pics: {error}");
            std::process::exit(2);
        }
    }
}

fn run(options: Options) -> Result<(), String> {
    if let Some(folder) = &options.folder
        && !folder.is_dir()
    {
        return Err(format!("Not a folder: {}", folder.display()));
    }
    config::migrate_legacy_config()
        .map_err(|error| format!("Could not migrate settings: {error}"))?;
    let _instance = instance_lock(&config::data_dir().join("pics/instance.lock"))?;

    let mut options = options;
    // Canonical folder so the saved setting does not depend on the current
    // directory of the next launch.
    options.folder = options
        .folder
        .map(|folder| fs::canonicalize(&folder).unwrap_or(folder));
    let folder_override = options.folder.is_some();
    let interval_override = options.interval.is_some();
    let slideshow = Rc::new(RefCell::new(Slideshow::load(
        config::config_path(),
        options,
    )));
    // Persist command-line choices immediately so they stick without waiting
    // for the first picture change.
    if (folder_override || interval_override)
        && let Err(error) = slideshow.borrow_mut().save()
    {
        return Err(error);
    }
    let view = Rc::new(RefCell::new(View::new()));

    let window = PicsWindow::new().map_err(|error| error.to_string())?;
    slint::set_xdg_app_id("pics").map_err(|error| error.to_string())?;
    let theme_path = std::env::var_os("PICS_THEME_FILE")
        .or_else(|| std::env::var_os("PIC_THEME_FILE"))
        .map(PathBuf::from)
        .unwrap_or_else(theme::default_theme_path);
    apply_palette(&window, &Palette::load(&theme_path));
    let _theme_watcher = watch_theme(&window, theme_path)?;

    let dirty = Arc::new(AtomicBool::new(false));
    let folder_watcher = Rc::new(RefCell::new(Some(watch_folders(
        &slideshow.borrow().folders,
        dirty.clone(),
    )?)));
    let watched_folders = Rc::new(RefCell::new(slideshow.borrow().folders.clone()));

    let wheels = Rc::new(RefCell::new(Wheels::new()));
    render(&window, &slideshow.borrow(), &view.borrow());
    wire(&window, &slideshow, &view, &wheels);
    window.show().map_err(|error| error.to_string())?;
    focus_keys(&window);

    let timer = Timer::default();
    let mut rescan_due: Option<Instant> = None;
    {
        let window_weak = window.as_weak();
        let slideshow = slideshow.clone();
        let view = view.clone();
        let wheels = wheels.clone();
        let dirty = dirty.clone();
        let folder_watcher = folder_watcher.clone();
        let watched_folders = watched_folders.clone();
        timer.start(slint::TimerMode::Repeated, TICK, move || {
            let Some(window) = window_weak.upgrade() else {
                return;
            };
            let mut slideshow = slideshow.borrow_mut();
            let mut view = view.borrow_mut();

            // Adding marked folders creates new roots. Replace the watcher so
            // changes in every combined folder trigger the normal rescan path.
            let folders_changed =
                watched_folders.borrow().as_slice() != slideshow.folders.as_slice();
            if folders_changed {
                match watch_folders(&slideshow.folders, dirty.clone()) {
                    Ok(watcher) => {
                        *folder_watcher.borrow_mut() = Some(watcher);
                        *watched_folders.borrow_mut() = slideshow.folders.clone();
                    }
                    Err(error) => view.status = error,
                }
            }

            // Debounce the folder watcher: a burst of events (saving a file
            // writes many times) turns into one rescan, a fixed delay after
            // the first event so a steady stream of events cannot starve it.
            if dirty.swap(false, Ordering::SeqCst) && rescan_due.is_none() {
                rescan_due = Some(Instant::now() + RESCAN_DELAY);
            }
            if rescan_due.is_some_and(|due| Instant::now() >= due) {
                rescan_due = None;
                // Events that arrived during the delay are covered by this
                // rescan; the ones after it schedule the next.
                dirty.store(false, Ordering::SeqCst);
                // A rescan can change the current file without changing its
                // path, so cached decode results must not survive it.
                wheels.borrow_mut().invalidate();
                if slideshow
                    .current_path()
                    .is_some_and(|path| library::is_video(&path))
                {
                    // A replaced video must not keep playing the old inode.
                    view.video.take();
                    view.video_failed = None;
                }
                let was_empty = slideshow.slides.is_empty();
                if slideshow.rescan() || was_empty != slideshow.slides.is_empty() {
                    if let Err(error) = slideshow.save() {
                        view.status = error;
                    }
                    render(&window, &slideshow, &view);
                }
                // Position text follows the slide count even when the current
                // picture stays put.
                window.set_position_text(slideshow.position_text().into());
            }

            // Videos advance when mpv reaches their end, not on the image
            // interval timer. Images keep the configured automatic advance.
            let current_is_video = slideshow
                .current_path()
                .is_some_and(|path| library::is_video(&path));
            if !current_is_video && slideshow.tick(TICK) {
                if let Err(error) = slideshow.save() {
                    view.status = error;
                }
                render(&window, &slideshow, &view);
            }

            if sync_video(&window, &mut slideshow, &mut view) {
                render(&window, &slideshow, &view);
            }

            // Fetch the picture for whatever is current. Video frames are
            // loaded from mpv's output folder below instead of `Wheels`.
            let current_is_video = slideshow
                .current_path()
                .is_some_and(|path| library::is_video(&path));
            if current_is_video {
                wheels.borrow_mut().invalidate();
                let latest = view
                    .video
                    .as_ref()
                    .and_then(|playback| playback.player.latest_frame());
                if let Some(frame) = latest
                    && view.video.as_ref().is_some_and(|playback| {
                        playback.last_frame.as_deref() != Some(frame.as_path())
                    })
                {
                    match decode::decode(&frame) {
                        Ok(pixels) => {
                            window.set_current_image(pixels.into_image());
                            window.set_has_image(true);
                            if let Some(playback) = view.video.as_mut() {
                                playback.last_frame = Some(frame);
                                view.shown = Some(playback.path.clone());
                            }
                            view.status.clear();
                            render(&window, &slideshow, &view);
                        }
                        Err(_) => {
                            // Keep the previous good frame if a complete JPEG is
                            // invalid, and retry it on the next UI tick.
                        }
                    }
                }
            } else {
                match slideshow.current_path() {
                    Some(path) => {
                        let mut wheels = wheels.borrow_mut();
                        wheels.request(&path);
                        wheels.collect(&path);
                        if let Some(outcome) = wheels.take_outcome() {
                            match outcome {
                                Ok(pixels) => {
                                    window.set_current_image(pixels.into_image());
                                    window.set_has_image(true);
                                    view.shown = Some(path);
                                    view.status.clear();
                                }
                                Err(message) => {
                                    window.set_current_image(Image::default());
                                    window.set_has_image(false);
                                    view.shown = None;
                                    view.status = message;
                                }
                            }
                            render(&window, &slideshow, &view);
                        }
                    }
                    None => {
                        wheels.borrow_mut().invalidate();
                        if view.shown.take().is_some() || window.get_has_image() {
                            window.set_current_image(Image::default());
                            window.set_has_image(false);
                            render(&window, &slideshow, &view);
                        }
                    }
                }
            }

            window.set_progress(slideshow.progress());
            if window.get_status() != view.status.as_str() {
                window.set_status(view.status.as_str().into());
            }
        });
    }

    let result = slint::run_event_loop().map_err(|error| error.to_string());
    drop(timer);
    result
}

/// Start, stop, and poll the current video without involving the image decoder.
/// Returns true when the caller should refresh the rest of the window.
fn sync_video(window: &PicsWindow, slideshow: &mut Slideshow, view: &mut View) -> bool {
    let current_video = slideshow
        .current_path()
        .as_ref()
        .filter(|path| library::is_video(path))
        .cloned();
    let mut changed = false;

    if view
        .video_failed
        .as_ref()
        .is_some_and(|failed| current_video.as_ref() != Some(failed))
    {
        view.video_failed = None;
    }

    let path_changed = view
        .video
        .as_ref()
        .is_some_and(|playback| current_video.as_ref() != Some(&playback.path))
        || (view.video.is_some() && current_video.is_none());
    if path_changed {
        // Dropping Player kills mpv, stopping both its audio and frame writer.
        view.video.take();
        changed = true;
        view.status.clear();
    }

    let Some(path) = current_video else {
        window.set_video_progress(0.0);
        return changed;
    };

    if view.video.is_none() && view.video_failed.as_deref() != Some(path.as_path()) {
        // Keep the previous good frame until the first video frame arrives.
        // If startup fails, clear it below so the error is visible instead.
        match VideoPlayback::start(path.clone(), view.muted, !slideshow.playing) {
            Ok(playback) => {
                view.video = Some(playback);
                changed = true;
            }
            Err(error) => {
                view.video_failed = Some(path.clone());
                view.shown = None;
                window.set_current_image(Image::default());
                window.set_has_image(false);
                view.status = error;
                changed = true;
            }
        }
    }

    let mut control_error = None;
    let mut poll_error = None;
    if let Some(playback) = view.video.as_mut()
        && !playback.finished
    {
        if let Err(error) = playback.sync_controls(slideshow.playing, view.muted) {
            control_error = Some(error);
        }
        if let Err(error) = playback.poll() {
            poll_error = Some(error);
        }
    }
    if let Some(error) = control_error {
        view.status = error;
        changed = true;
    }
    if let Some(error) = poll_error {
        view.video.take();
        view.video_failed = Some(path.clone());
        view.shown = None;
        window.set_current_image(Image::default());
        window.set_has_image(false);
        view.status = error;
        changed = true;
    }

    let finished = view
        .video
        .as_ref()
        .is_some_and(|playback| playback.finished);
    if finished && slideshow.playing && slideshow.slides.len() > 1 {
        view.video.take();
        slideshow.step(1);
        view.video_failed = None;
        if let Err(error) = slideshow.save() {
            view.status = error;
        }
        changed = true;
    }

    window.set_video_progress(
        view.video
            .as_ref()
            .map(VideoPlayback::progress)
            .unwrap_or(0.0),
    );
    changed
}

/// Connect buttons and keyboard shortcuts. Every callback mutates the
/// slideshow, saves settings on changes worth remembering, and redraws.
fn wire(
    window: &PicsWindow,
    slideshow: &Rc<RefCell<Slideshow>>,
    view: &Rc<RefCell<View>>,
    wheels: &Rc<RefCell<Wheels>>,
) {
    macro_rules! on_change {
        ($setter:ident, |$show:ident| $body:expr) => {{
            let slideshow = slideshow.clone();
            let view = view.clone();
            let window_weak = window.as_weak();
            window.$setter(move || {
                let Some(window) = window_weak.upgrade() else {
                    return;
                };
                let mut slideshow = slideshow.borrow_mut();
                let mut view = view.borrow_mut();
                let changed: bool = {
                    let $show = &mut *slideshow;
                    $body
                };
                if changed {
                    if let Err(error) = slideshow.save() {
                        view.status = error;
                    }
                }
                if changed {
                    sync_video(&window, &mut slideshow, &mut view);
                    render(&window, &slideshow, &view);
                }
            });
        }};
    }

    on_change!(on_previous, |show| show.step(-1));
    on_change!(on_next, |show| show.step(1));
    on_change!(on_previous_folder, |show| show.step_folder(-1));
    on_change!(on_next_folder, |show| show.step_folder(1));
    on_change!(on_toggle_play, |show| {
        show.toggle_play();
        true
    });
    on_change!(on_cycle_interval, |show| {
        show.cycle_interval();
        true
    });
    on_change!(on_shorten_interval, |show| {
        show.shorten_interval();
        true
    });
    on_change!(on_toggle_recursive, |show| {
        show.toggle_recursive();
        true
    });
    on_change!(on_toggle_favourite, |show| show.toggle_favourite());
    on_change!(on_toggle_favourites_only, |show| {
        show.toggle_favourites_only();
        true
    });

    macro_rules! on_browser {
        ($setter:ident, ($($arg:ident),*), |$browser:ident| $body:expr) => {{
            let slideshow = slideshow.clone();
            let view = view.clone();
            let window_weak = window.as_weak();
            window.$setter(move |$($arg),*| {
                let Some(window) = window_weak.upgrade() else {
                    return;
                };
                let slideshow = slideshow.borrow();
                let mut view = view.borrow_mut();
                {
                    let $browser = &mut view.browser;
                    $body
                }
                refresh_browser(&window, &slideshow, &view);
            });
        }};
    }

    on_browser!(on_close_browser, (), |browser| browser.close());
    on_browser!(on_browser_move, (delta), |browser| browser
        .move_cursor(delta));
    on_browser!(on_browser_open, (), |browser| {
        browser.descend();
    });
    on_browser!(on_browser_parent, (), |browser| {
        browser.go_parent();
    });
    on_browser!(on_browser_toggle_mark, (), |browser| browser.toggle_mark());
    on_browser!(on_browser_select, (index), |browser| {
        browser.select(index.max(0) as usize);
    });

    let window_weak = window.as_weak();
    let open_slideshow = slideshow.clone();
    let open_view = view.clone();
    window.on_open_browser(move || {
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        let start = open_slideshow.borrow().browser_folder();
        let mut view = open_view.borrow_mut();
        view.browser = FolderBrowser::new(start);
        let slideshow = open_slideshow.borrow();
        refresh_browser(&window, &slideshow, &view);
    });

    let window_weak = window.as_weak();
    let apply_slideshow = slideshow.clone();
    let apply_view = view.clone();
    let apply_wheels = wheels.clone();
    window.on_browser_apply(move || {
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        let mut slideshow = apply_slideshow.borrow_mut();
        let mut view = apply_view.borrow_mut();
        let marked = view.browser.marked_folders();
        if marked.is_empty() {
            view.browser.status = "Mark folders with Space first.".into();
            refresh_browser(&window, &slideshow, &view);
            return;
        }

        let previous = slideshow.current_path();
        match slideshow.add_folders(marked) {
            Ok(true) => {
                view.browser.close();
                if previous != slideshow.current_path() {
                    apply_wheels.borrow_mut().invalidate();
                }
                view.status.clear();
                if let Err(error) = slideshow.save() {
                    view.status = error;
                }
                sync_video(&window, &mut slideshow, &mut view);
                refresh_browser(&window, &slideshow, &view);
            }
            Ok(false) => {
                view.browser.status = "Those folders are already included.".into();
                refresh_browser(&window, &slideshow, &view);
            }
            Err(error) => {
                view.browser.status = error;
                refresh_browser(&window, &slideshow, &view);
            }
        }
    });

    let window_weak = window.as_weak();
    let rotate_slideshow = slideshow.clone();
    let rotate_view = view.clone();
    let rotate_wheels = wheels.clone();
    window.on_rotate_current(move || {
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        let mut slideshow = rotate_slideshow.borrow_mut();
        let mut view = rotate_view.borrow_mut();
        match slideshow.rotate_current() {
            Ok(_) => {
                // In-place rotation keeps the same path, so cached pixels must
                // be discarded before the normal timer requests a fresh decode.
                rotate_wheels.borrow_mut().invalidate();
                view.video.take();
                view.video_failed = None;
                // Keep the last good frame visible while the rotated picture
                // is decoded; clearing it here causes a blank transition.
                view.status.clear();
                if let Err(error) = slideshow.save() {
                    view.status = error;
                }
                render(&window, &slideshow, &view);
            }
            Err(error) => {
                view.status = error;
                render(&window, &slideshow, &view);
            }
        }
    });

    let window_weak = window.as_weak();
    let mute_slideshow = slideshow.clone();
    let mute_view = view.clone();
    window.on_toggle_mute(move || {
        if let Some(window) = window_weak.upgrade() {
            let slideshow = mute_slideshow.borrow();
            let mut view = mute_view.borrow_mut();
            view.muted = !view.muted;
            let muted = view.muted;
            if let Some(playback) = view.video.as_mut() {
                match playback.player.set_muted(muted) {
                    Ok(()) => playback.muted = muted,
                    Err(error) => view.status = error,
                }
            }
            render(&window, &slideshow, &view);
        }
    });

    let window_weak = window.as_weak();
    let delete_slideshow = slideshow.clone();
    let delete_view = view.clone();
    let delete_wheels = wheels.clone();
    window.on_delete_current(move || {
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        let mut slideshow = delete_slideshow.borrow_mut();
        let mut view = delete_view.borrow_mut();
        if slideshow.current().is_none() {
            view.status = "No picture to delete.".into();
            render(&window, &slideshow, &view);
            return;
        }

        view.video.take();
        view.video_failed = None;
        match slideshow.delete_current() {
            Ok(true) => {
                delete_wheels.borrow_mut().invalidate();
                view.status.clear();
                if slideshow.current().is_none() {
                    // Only an empty slideshow should clear the stage. With a
                    // next slide, keep the last good frame until its decode
                    // completes instead of flashing text and a black frame.
                    view.shown = None;
                    window.set_current_image(Image::default());
                    window.set_has_image(false);
                }
                if let Err(error) = slideshow.save() {
                    view.status = error;
                }
                render(&window, &slideshow, &view);
            }
            Ok(false) => {
                view.status = "No picture to delete.".into();
                render(&window, &slideshow, &view);
            }
            Err(error) => {
                view.status = error;
                render(&window, &slideshow, &view);
            }
        }
    });

    let window_weak = window.as_weak();
    let undo_slideshow = slideshow.clone();
    let undo_view = view.clone();
    let undo_wheels = wheels.clone();
    window.on_undo_delete(move || {
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        let mut slideshow = undo_slideshow.borrow_mut();
        let mut view = undo_view.borrow_mut();
        match slideshow.undo_delete() {
            Ok(true) => {
                undo_wheels.borrow_mut().invalidate();
                view.video.take();
                view.video_failed = None;
                view.status.clear();
                if slideshow.current().is_none() {
                    view.shown = None;
                    window.set_current_image(Image::default());
                    window.set_has_image(false);
                }
                sync_video(&window, &mut slideshow, &mut view);
                if let Err(error) = slideshow.save() {
                    view.status = error;
                }
                render(&window, &slideshow, &view);
            }
            Ok(false) => {
                view.status = "Nothing to undo.".into();
                render(&window, &slideshow, &view);
            }
            Err(error) => {
                view.status = error;
                render(&window, &slideshow, &view);
            }
        }
    });

    let window_weak = window.as_weak();
    window.on_toggle_fit(move || {
        if let Some(window) = window_weak.upgrade() {
            window.set_fit_mode(!window.get_fit_mode());
        }
    });
    let window_weak = window.as_weak();
    window.on_toggle_hints(move || {
        if let Some(window) = window_weak.upgrade() {
            window.set_show_hints(!window.get_show_hints());
        }
    });
    let window_weak = window.as_weak();
    window.on_toggle_veil(move || {
        if let Some(window) = window_weak.upgrade() {
            window.set_show_chrome(!window.get_show_chrome());
        }
    });
    let window_weak = window.as_weak();
    window.on_quit(move || {
        if let Some(window) = window_weak.upgrade() {
            let _ = window.hide();
            let _ = slint::quit_event_loop();
        }
    });
}

/// Give keyboard focus to the window-wide key surface, so shortcuts work
/// immediately without first clicking the picture.
fn focus_keys(window: &PicsWindow) {
    use i_slint_core::accessibility::AccessibleStringProperty;
    use i_slint_core::input::FocusReason;
    use i_slint_core::item_tree::ItemRc;
    use i_slint_core::window::WindowInner;
    use std::ops::ControlFlow;

    let inner = WindowInner::from_pub(window.window());
    let root = ItemRc::new_root(inner.component());
    let target = root.visit_descendants(|item| {
        let matches = item
            .accessible_string_property(AccessibleStringProperty::Label)
            .is_some_and(|label| label.as_str() == "pics-keys");
        if matches {
            ControlFlow::Break(item.clone())
        } else {
            ControlFlow::Continue(())
        }
    });
    if let Some(target) = target {
        inner.set_focus_item(&target, true, FocusReason::Programmatic);
    }
}

/// Copy the filesystem-only browser state into Slint's row model.
fn sync_browser(window: &PicsWindow, browser: &FolderBrowser) {
    let rows = browser
        .entries
        .iter()
        .map(|entry| BrowserRow {
            name: entry.name.clone().into(),
            path: entry.path.to_string_lossy().into_owned().into(),
            marked: browser.marked.contains(&entry.path),
            is_dir: entry.is_dir,
            is_parent: entry.is_parent,
        })
        .collect::<Vec<_>>();
    window.set_browser_entries(ModelRc::new(VecModel::from(rows)));
    window.set_browser_cursor(browser.cursor as i32);
    window.set_browser_path(browser.dir.to_string_lossy().into_owned().into());
    window.set_browser_mark_count(browser.marked_folders().len() as i32);
    window.set_browser_status(browser.status.as_str().into());
    window.set_browser_visible(browser.visible);
}

fn refresh_browser(window: &PicsWindow, slideshow: &Slideshow, view: &View) {
    sync_browser(window, &view.browser);
    render(window, slideshow, view);
}

/// Update the cheap parts of the window (everything except the pixels).
fn render(window: &PicsWindow, slideshow: &Slideshow, view: &View) {
    window.set_folder_text(slideshow.folder_text().into());
    window.set_position_text(slideshow.position_text().into());
    window.set_caption(caption_to_show(slideshow, view).into());
    window.set_picture_name(slideshow.display_name().into());
    window.set_playing(slideshow.playing);
    window.set_interval_text(playback::mmss(slideshow.config.interval_secs).into());
    window.set_progress(slideshow.progress());
    let is_video = slideshow
        .current_path()
        .is_some_and(|path| library::is_video(&path));
    window.set_is_video(is_video);
    window.set_muted(view.muted);
    window.set_recursive(slideshow.config.recursive);
    window.set_favourite(slideshow.current_is_favourite());
    window.set_favourites_only(slideshow.config.favourites_only);
    window.set_video_progress(if is_video {
        view.video
            .as_ref()
            .map(VideoPlayback::progress)
            .unwrap_or(0.0)
    } else {
        0.0
    });
    window.set_status(view.status.as_str().into());
    window.set_undo_available(slideshow.undo_available());
}

/// The big text shown in place of a picture: a decode error, or the
/// empty-folder message. While a picture is on screen or a current picture is
/// decoding, this is empty; the filename is already in the header.
fn caption_to_show(slideshow: &Slideshow, view: &View) -> String {
    if view.shown.is_some() {
        String::new()
    } else if !view.status.is_empty() {
        view.status.clone()
    } else if slideshow.current().is_some() {
        // A current slide may still be decoding. Showing its filename here
        // looks like a second, unexpected slide during navigation/deletion.
        String::new()
    } else {
        slideshow.caption()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;
    use slint::platform::Key;

    fn test_window() -> (
        PicsWindow,
        Rc<RefCell<Slideshow>>,
        Rc<RefCell<View>>,
        tempfile::TempDir,
    ) {
        i_slint_backend_testing::init_no_event_loop();
        let directory = tempfile::tempdir().unwrap();
        for name in ["b10.jpg", "a.png", "c.png"] {
            std::fs::write(directory.path().join(name), b"").unwrap();
        }
        let slideshow = Slideshow::load(
            directory.path().join("config.json"),
            Options {
                folder: Some(directory.path().to_path_buf()),
                interval: Some(60),
            },
        );
        let slideshow = Rc::new(RefCell::new(slideshow));
        let view = Rc::new(RefCell::new(View::new()));
        let window = PicsWindow::new().unwrap();
        let wheels = Rc::new(RefCell::new(Wheels::new()));
        render(&window, &slideshow.borrow(), &view.borrow());
        wire(&window, &slideshow, &view, &wheels);
        window.show().unwrap();
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(true));
        focus_keys(&window);
        (window, slideshow, view, directory)
    }

    fn press(window: &PicsWindow, text: impl Into<slint::SharedString>) {
        let text = text.into();
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
    }

    fn shift_press(window: &PicsWindow, text: impl Into<slint::SharedString>) {
        let shift: slint::SharedString = slint::platform::Key::Shift.into();
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::KeyPressed {
                text: shift.clone(),
            });
        press(window, text);
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::KeyReleased { text: shift });
    }

    fn scroll(window: &PicsWindow, delta_y: f32) {
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(100.0, 100.0),
                delta_x: 0.0,
                delta_y,
            });
    }

    #[test]
    fn buttons_move_between_pictures_and_persist() {
        let (window, slideshow, _view, directory) = test_window();
        assert_eq!(window.get_position_text(), "1 / 3");
        assert_eq!(window.get_picture_name(), "a.png");
        assert_eq!(window.get_interval_text(), "1:00");
        assert!(
            window.get_folder_text().starts_with(".tmp"),
            "{}",
            window.get_folder_text()
        );

        window.invoke_next();
        assert_eq!(slideshow.borrow().current(), Some("b10.jpg"));
        assert_eq!(window.get_position_text(), "2 / 3");
        assert_eq!(window.get_picture_name(), "b10.jpg");

        window.invoke_previous();
        window.invoke_previous();
        assert_eq!(slideshow.borrow().current(), Some("c.png"));
        assert_eq!(window.get_position_text(), "3 / 3");

        let saved = config::Config::load(&directory.path().join("config.json"));
        assert_eq!(saved.last.as_deref(), Some("c.png"));
        assert_eq!(saved.interval_secs, 60);
    }

    #[test]
    fn recursive_button_rescans_and_saves() {
        let (window, slideshow, _view, directory) = test_window();
        std::fs::create_dir(directory.path().join("sub")).unwrap();
        std::fs::write(directory.path().join("sub/nested.mp4"), b"").unwrap();
        assert!(!window.get_recursive());

        window.invoke_toggle_recursive();
        assert!(window.get_recursive());
        assert!(
            slideshow
                .borrow()
                .slides
                .iter()
                .any(|slide| slide == "sub/nested.mp4")
        );
        assert!(config::Config::load(&directory.path().join("config.json")).recursive);

        window.invoke_toggle_recursive();
        assert!(!window.get_recursive());
        assert!(!config::Config::load(&directory.path().join("config.json")).recursive);
    }

    #[test]
    fn subfolders_shortcut_uses_s() {
        let (window, slideshow, _view, _directory) = test_window();
        press(&window, "s");
        assert!(slideshow.borrow().config.recursive);
        assert!(window.get_recursive());
        press(&window, "s");
        assert!(!slideshow.borrow().config.recursive);
        assert!(!window.get_recursive());
    }

    #[test]
    fn arrow_keys_change_folders() {
        let (window, slideshow, _view, directory) = test_window();
        std::fs::create_dir(directory.path().join("sub")).unwrap();
        std::fs::write(directory.path().join("sub/b.png"), b"").unwrap();

        press(&window, Key::DownArrow);
        assert_eq!(slideshow.borrow().current(), Some("sub/b.png"));
        assert!(slideshow.borrow().config.recursive);
        press(&window, Key::UpArrow);
        assert_eq!(slideshow.borrow().current(), Some("a.png"));
    }

    #[test]
    fn rotate_shortcut_overwrites_and_keeps_picture_active() {
        let (window, slideshow, _view, directory) = test_window();
        let original = directory.path().join("a.png");
        let image = image::RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        image.save(&original).unwrap();

        press(&window, "r");
        assert!(original.exists());
        assert!(!directory.path().join("a.rotated.png").exists());
        assert_eq!(slideshow.borrow().current(), Some("a.png"));
        assert!(
            !slideshow.borrow().config.recursive,
            "R must not toggle subfolders"
        );
        assert_eq!(window.get_picture_name(), "a.png");
        let saved = config::Config::load(&directory.path().join("config.json"));
        assert_eq!(saved.last.as_deref(), Some("a.png"));
        let pixels = decode::decode(&original).unwrap();
        assert_eq!((pixels.width, pixels.height), (1, 2));
    }

    #[test]
    fn favourite_shortcuts_and_fit_key() {
        let (window, slideshow, _view, directory) = test_window();
        assert!(!window.get_favourite());

        press(&window, "f");
        assert!(window.get_favourite());
        assert!(slideshow.borrow().current_is_favourite());
        assert!(
            config::Config::load(&directory.path().join("config.json"))
                .favourites
                .contains(&directory.path().join("a.png"))
        );

        shift_press(&window, "F");
        assert!(window.get_favourites_only());
        assert_eq!(slideshow.borrow().slides, vec!["a.png"]);
        shift_press(&window, "F");
        assert!(!window.get_favourites_only());
        assert_eq!(slideshow.borrow().slides.len(), 3);

        press(&window, "i");
        assert!(window.get_fit_mode());
        press(&window, "i");
        assert!(!window.get_fit_mode());

        press(&window, "f");
        assert!(!window.get_favourite());
    }

    #[test]
    fn play_interval_fit_hints_and_veil_callbacks() {
        let (window, slideshow, _view, _directory) = test_window();
        assert!(window.get_playing());
        window.invoke_toggle_play();
        assert!(!window.get_playing());
        assert!(!slideshow.borrow().playing);

        window.invoke_cycle_interval();
        assert_eq!(window.get_interval_text(), "2:00");
        window.invoke_shorten_interval();
        assert_eq!(window.get_interval_text(), "1:00");
        window.invoke_shorten_interval();
        assert_eq!(window.get_interval_text(), "0:30");

        assert!(!window.get_fit_mode());
        window.invoke_toggle_fit();
        assert!(window.get_fit_mode());

        assert!(!window.get_show_hints());
        window.invoke_toggle_hints();
        assert!(window.get_show_hints());

        assert!(window.get_show_chrome());
        window.invoke_toggle_veil();
        assert!(!window.get_show_chrome());
    }

    #[test]
    fn keyboard_shortcuts_work_after_startup_focus() {
        let (window, slideshow, _view, _directory) = test_window();
        press(&window, Key::RightArrow);
        assert_eq!(slideshow.borrow().current(), Some("b10.jpg"));
        press(&window, Key::LeftArrow);
        assert_eq!(slideshow.borrow().current(), Some("a.png"));
        press(&window, Key::Space);
        assert!(!slideshow.borrow().playing);
        press(&window, Key::RightArrow);
        assert_eq!(slideshow.borrow().current(), Some("b10.jpg"));
        press(&window, Key::F1);
        assert!(window.get_show_hints());
        press(&window, Key::F1);
        assert!(!window.get_show_hints());
    }

    #[test]
    fn super_keys_do_not_quit() {
        let (window, _slideshow, _view, _directory) = test_window();
        assert!(window.window().is_visible());

        press(&window, Key::Meta);
        assert!(window.window().is_visible(), "left Super must not quit");
        press(&window, Key::MetaR);
        assert!(window.window().is_visible(), "right Super must not quit");
    }

    #[test]
    fn control_quit_shortcuts_still_work() {
        let (window, _slideshow, _view, _directory) = test_window();
        for (index, text) in ["q", "w", "\u{11}", "\u{17}"].into_iter().enumerate() {
            if index > 0 {
                window.show().unwrap();
                window
                    .window()
                    .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(true));
                focus_keys(&window);
            }
            press(&window, Key::Control);
            press(&window, text);
            press(&window, Key::Control);
            assert!(
                !window.window().is_visible(),
                "Ctrl+{} must quit",
                text.escape_default()
            );
        }
    }

    #[test]
    fn escape_toggles_playback_without_quitting() {
        let (window, slideshow, _view, _directory) = test_window();
        assert!(window.window().is_visible());
        assert!(slideshow.borrow().playing);

        press(&window, Key::Escape);
        assert!(!slideshow.borrow().playing);
        assert!(window.window().is_visible(), "Escape must not close pics");

        press(&window, Key::Escape);
        assert!(slideshow.borrow().playing);
        assert!(window.window().is_visible());
    }

    #[test]
    fn mute_button_toggles_video_audio_preference() {
        let (window, _slideshow, _view, _directory) = test_window();
        assert!(!window.get_muted());
        window.invoke_toggle_mute();
        assert!(window.get_muted());
        window.invoke_toggle_mute();
        assert!(!window.get_muted());
    }

    #[test]
    fn mouse_wheel_changes_picture_in_both_directions() {
        let (window, slideshow, _view, _directory) = test_window();
        assert_eq!(slideshow.borrow().current(), Some("a.png"));

        scroll(&window, -60.0);
        assert_eq!(slideshow.borrow().current(), Some("b10.jpg"));
        scroll(&window, 60.0);
        assert_eq!(slideshow.borrow().current(), Some("a.png"));
    }

    #[test]
    fn delete_removes_picture_on_first_press_and_offers_undo() {
        let (window, slideshow, _view, directory) = test_window();
        let picture = directory.path().join("a.png");

        press(&window, Key::Delete);

        assert!(!picture.exists(), "Delete must delete immediately");
        assert_eq!(slideshow.borrow().current(), Some("b10.jpg"));
        assert_eq!(window.get_position_text(), "1 / 2");
        assert!(window.get_undo_available());
        assert!(slideshow.borrow().undo_available());
    }

    #[test]
    fn loading_current_picture_does_not_show_its_filename() {
        let (window, slideshow, view, _directory) = test_window();
        view.borrow_mut().shown = None;
        render(&window, &slideshow.borrow(), &view.borrow());

        assert_eq!(window.get_caption(), "");
    }

    #[test]
    fn delete_keeps_the_last_good_frame_while_next_loads() {
        let (window, slideshow, view, directory) = test_window();
        let shown = directory.path().join("a.png");
        view.borrow_mut().shown = Some(shown.clone());
        window.set_current_image(test_pixels().into_image());
        window.set_has_image(true);
        render(&window, &slideshow.borrow(), &view.borrow());

        press(&window, Key::Delete);

        assert_eq!(slideshow.borrow().current(), Some("b10.jpg"));
        assert!(
            window.get_has_image(),
            "the next decode must not blank the stage"
        );
        assert_eq!(window.get_caption(), "");
        assert_eq!(view.borrow().shown, Some(shown));
    }

    #[test]
    fn deleting_the_last_picture_clears_the_frame_and_shows_empty_state() {
        let (window, slideshow, view, directory) = test_window();
        view.borrow_mut().shown = Some(directory.path().join("a.png"));
        window.set_current_image(test_pixels().into_image());
        window.set_has_image(true);

        for _ in 0..3 {
            press(&window, Key::Delete);
        }

        assert!(slideshow.borrow().current().is_none());
        assert!(view.borrow().shown.is_none());
        assert!(!window.get_has_image());
        assert!(window.get_caption().contains("No pictures"));
    }

    #[test]
    fn enter_deletes_immediately() {
        let (window, slideshow, _view, directory) = test_window();
        let picture = directory.path().join("a.png");

        press(&window, Key::Return);

        assert!(!picture.exists());
        assert_eq!(slideshow.borrow().current(), Some("b10.jpg"));
        assert!(window.get_undo_available());
    }

    #[test]
    fn undo_button_and_u_restore_deleted_picture() {
        let (window, slideshow, _view, directory) = test_window();
        let picture = directory.path().join("a.png");

        press(&window, Key::Delete);
        assert!(!picture.exists());
        window.invoke_undo_delete();
        assert!(picture.exists());
        assert_eq!(slideshow.borrow().current(), Some("a.png"));
        assert!(!window.get_undo_available());
        assert!(!slideshow.borrow().undo_available());

        press(&window, Key::Delete);
        assert!(!picture.exists());
        press(&window, "u");
        assert!(picture.exists());
        assert_eq!(slideshow.borrow().current(), Some("a.png"));
        assert!(!window.get_undo_available());
    }

    #[test]
    fn navigation_does_not_cancel_undo() {
        let (window, slideshow, _view, directory) = test_window();
        let picture = directory.path().join("a.png");

        press(&window, Key::Delete);
        press(&window, Key::RightArrow);
        assert_eq!(slideshow.borrow().current(), Some("c.png"));
        assert!(window.get_undo_available());

        press(&window, "u");
        assert!(picture.exists());
        assert_eq!(slideshow.borrow().current(), Some("a.png"));
    }

    #[test]
    fn folder_browser_opens_with_o_and_escape_cancels() {
        let (window, slideshow, _view, directory) = test_window();
        std::fs::create_dir(directory.path().join("alpha")).unwrap();
        std::fs::write(directory.path().join("alpha/nested.png"), b"").unwrap();

        press(&window, "o");
        assert!(window.get_browser_visible());
        assert_eq!(window.get_browser_entries().row_count(), 2);
        assert_eq!(
            slideshow.borrow().current_path(),
            Some(directory.path().join("a.png"))
        );

        press(&window, Key::DownArrow);
        assert_eq!(window.get_browser_cursor(), 1);
        press(&window, Key::Space);
        assert_eq!(window.get_browser_mark_count(), 1);
        press(&window, Key::Escape);

        assert!(!window.get_browser_visible());
        assert_eq!(slideshow.borrow().folders.len(), 1);
        assert_eq!(
            slideshow.borrow().current_path(),
            Some(directory.path().join("a.png"))
        );
    }

    #[test]
    fn folder_browser_marks_and_combines_multiple_folders() {
        let (window, slideshow, _view, directory) = test_window();
        for folder in ["alpha", "beta"] {
            std::fs::create_dir(directory.path().join(folder)).unwrap();
            std::fs::write(directory.path().join(folder).join("nested.png"), b"").unwrap();
        }

        press(&window, "O");
        press(&window, Key::DownArrow);
        press(&window, Key::Space);
        press(&window, Key::Space);
        assert_eq!(window.get_browser_mark_count(), 2);
        press(&window, Key::Return);

        assert!(!window.get_browser_visible());
        assert_eq!(slideshow.borrow().folders.len(), 3);
        assert_eq!(slideshow.borrow().slides.len(), 5);
        assert_eq!(
            slideshow.borrow().current_path(),
            Some(directory.path().join("a.png"))
        );
        let saved = config::Config::load(&directory.path().join("config.json"));
        assert_eq!(saved.folders.len(), 3);
    }

    #[test]
    fn folder_browser_enter_opens_and_left_goes_back() {
        let (window, _slideshow, _view, directory) = test_window();
        std::fs::create_dir(directory.path().join("alpha")).unwrap();

        press(&window, "o");
        press(&window, Key::DownArrow);
        press(&window, Key::Return);
        assert!(window.get_browser_visible());
        assert_eq!(
            PathBuf::from(window.get_browser_path().as_str()),
            directory.path().join("alpha")
        );
        press(&window, Key::LeftArrow);
        assert_eq!(
            PathBuf::from(window.get_browser_path().as_str()),
            directory.path()
        );
        press(&window, Key::Escape);
    }

    fn test_wheels() -> (
        Wheels,
        mpsc::Receiver<DecodeRequest>,
        mpsc::Sender<DecodeResult>,
    ) {
        let (jobs, job_rx) = mpsc::channel();
        let (result_tx, results) = mpsc::channel();
        (
            Wheels {
                jobs,
                results,
                requested: None,
                outcome: None,
                next_generation: 0,
            },
            job_rx,
            result_tx,
        )
    }

    fn test_pixels() -> Pixels {
        Pixels {
            width: 1,
            height: 1,
            rgba: vec![255, 0, 0, 255],
        }
    }

    #[test]
    fn theme_watcher_ignores_reads_but_reloads_changes() {
        let path = PathBuf::from("/theme/colors.toml");
        let access = notify::Event::new(notify::EventKind::Access(
            notify::event::AccessKind::Close(notify::event::AccessMode::Read),
        ))
        .add_path(path.clone());
        assert!(!should_reload_theme(&access, &path));

        let modified = notify::Event::new(notify::EventKind::Modify(
            notify::event::ModifyKind::Data(notify::event::DataChange::Content),
        ))
        .add_path(path.clone());
        assert!(should_reload_theme(&modified, &path));
    }

    #[test]
    fn completed_picture_is_not_requested_again() {
        let (mut wheels, jobs, results) = test_wheels();
        let path = PathBuf::from("picture.png");
        wheels.request(&path);
        let request = jobs.try_recv().unwrap();
        wheels.request(&path);
        assert!(jobs.try_recv().is_err());

        results
            .send(DecodeResult {
                generation: request.generation,
                path: path.clone(),
                outcome: Ok(test_pixels()),
            })
            .unwrap();
        wheels.collect(&path);
        assert!(wheels.take_outcome().is_some());

        wheels.request(&path);
        assert!(jobs.try_recv().is_err());
        assert!(wheels.take_outcome().is_none());
    }

    #[test]
    fn invalidated_result_cannot_replace_new_request() {
        let (mut wheels, jobs, results) = test_wheels();
        let path = PathBuf::from("picture.png");
        wheels.request(&path);
        let old_request = jobs.try_recv().unwrap();
        wheels.invalidate();
        wheels.request(&path);
        let new_request = jobs.try_recv().unwrap();
        assert_ne!(old_request.generation, new_request.generation);

        results
            .send(DecodeResult {
                generation: old_request.generation,
                path: path.clone(),
                outcome: Err("stale".into()),
            })
            .unwrap();
        wheels.collect(&path);
        assert!(wheels.take_outcome().is_none());

        results
            .send(DecodeResult {
                generation: new_request.generation,
                path,
                outcome: Ok(test_pixels()),
            })
            .unwrap();
        wheels.collect(&PathBuf::from("picture.png"));
        assert!(wheels.take_outcome().is_some());
    }

    #[test]
    fn empty_folder_renders_message_without_picture() {
        i_slint_backend_testing::init_no_event_loop();
        let directory = tempfile::tempdir().unwrap();
        let slideshow = Slideshow::load(
            directory.path().join("config.json"),
            Options {
                folder: Some(directory.path().to_path_buf()),
                interval: None,
            },
        );
        let view = View::new();
        let window = PicsWindow::new().unwrap();
        render(&window, &slideshow, &view);
        assert!(!window.get_has_image());
        assert!(window.get_caption().contains("No pictures"));
        assert_eq!(window.get_position_text(), "0 / 0");
    }
}

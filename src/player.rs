//! bloodmpv playback core.
//!
//! * Every call into `libbloodmpv` happens on the dedicated `bloodmpv-play`
//!   thread, which owns the thread-enter/leave pair and steps the player.
//! * Player state and tracks are cached snapshots so UI reads never block on
//!   the player core.
//! * Decoded NV12 frames are copied into an IOSurface-backed `CVPixelBuffer`
//!   (see [`crate::gpu_video`]) and published as a [`VideoFrame`] that GPUI
//!   draws with Metal.

use crate::bloodmpv_sys as sys;
use crate::gpu_video::Nv12Pool;
use anyhow::{Result, anyhow, bail};
use core_video::pixel_buffer::{CVPixelBuffer, kCVPixelBufferLock_ReadOnly};
use parking_lot::Mutex;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long a UI-thread call waits for the play thread to answer.
const COMMAND_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Upper bound on a subtitle response body, matching the UI's memory budget.
const MAX_SUBTITLE_BYTES: usize = 10 * 1024 * 1024;
const SUBTITLE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const SUBTITLE_READ_TIMEOUT: Duration = Duration::from_secs(10);
const SUBTITLE_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// One display-ready frame: an IOSurface-backed NV12 (BT.601 full range)
/// pixel buffer that GPUI's `surface()` element draws directly.
pub struct VideoFrame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The frame's pixels, never written again after publication.
    pub pixel_buffer: CVPixelBuffer,
    /// Increases by one for every rendered frame.
    pub seq: u64,
}

// SAFETY: CVPixelBuffer is a reference-counted CoreFoundation object whose
// retain/release are thread-safe. The play thread finishes writing before
// publishing, and the pool only recycles a buffer once every reference is
// gone, so shared access is read-only.
#[expect(unsafe_code, reason = "CVPixelBuffer is not marked Send by core-video")]
unsafe impl Send for VideoFrame {}
// SAFETY: see the Send impl; `&VideoFrame` only allows reads.
#[expect(unsafe_code, reason = "CVPixelBuffer is not marked Sync by core-video")]
unsafe impl Sync for VideoFrame {}

impl std::fmt::Debug for VideoFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("seq", &self.seq)
            .finish_non_exhaustive()
    }
}

/// One entry of the player's track list.
#[derive(Clone, Debug, Default)]
pub struct Track {
    /// Track id, unique per track type within the current file.
    pub id: i64,
    /// `"audio"`, `"sub"` or `"video"`.
    pub kind: String,
    /// Language tag as reported by the player (e.g. `"eng"`), possibly empty.
    pub language: String,
    /// Track title, possibly empty.
    pub title: String,
    /// Human-readable name for the UI.
    pub label: String,
    /// Whether this track is currently selected.
    pub selected: bool,
}

/// A subtitle file served separately from the video stream (e.g. a Jellyfin
/// sidecar `.srt`), added to the player once the video has loaded.
#[derive(Clone, Debug)]
pub struct ExternalSubtitle {
    /// HTTP(S) URL of the subtitle file.
    pub url: String,
    /// Track title shown in the subtitle picker.
    pub title: String,
    /// Language tag (e.g. `"vie"`), possibly empty.
    pub language: String,
}

/// The subtitle choice remembered across playbacks. Tracks are matched by
/// language and title rather than id, because ids differ between files.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SubtitlePreference {
    /// Subtitles turned off.
    Off,
    /// A specific track.
    Track {
        /// The track's language tag.
        language: String,
        /// The track's title.
        title: String,
    },
}

impl SubtitlePreference {
    /// The preference that reproduces choosing `track` (`None` = off).
    pub fn from_track(track: Option<&Track>) -> Self {
        match track {
            Some(track) => Self::Track {
                language: track.language.clone(),
                title: track.title.clone(),
            },
            None => Self::Off,
        }
    }
}

/// `Some(None)` = turn subtitles off, `Some(Some(id))` = select that track,
/// `None` = nothing matches the preference, leave the player's choice alone.
pub fn choose_subtitle(tracks: &[Track], preference: &SubtitlePreference) -> Option<Option<i64>> {
    let (language, title) = match preference {
        SubtitlePreference::Off => return Some(None),
        SubtitlePreference::Track { language, title } => (language, title),
    };
    // Extracted subtitles are appended after embedded ones; prefer the later
    // tracks because embedded streams are not decoded into cues.
    let subs = || tracks.iter().filter(|t| t.kind == "sub").rev();
    let exact = subs().find(|t| &t.language == language && &t.title == title);
    let same_language = || subs().find(|t| !language.is_empty() && &t.language == language);
    exact.or_else(same_language).map(|t| Some(t.id))
}

struct PendingSubtitles {
    external: Vec<ExternalSubtitle>,
    preference: Option<SubtitlePreference>,
    headers: Vec<String>,
}

struct FetchedSubtitle {
    subtitle: ExternalSubtitle,
    data: std::result::Result<Vec<u8>, String>,
}

/// Play-thread state that spans loop iterations.
#[derive(Default)]
struct PlayState {
    at_eof: bool,
    pending_subtitle_preference: Option<(u64, Option<SubtitlePreference>)>,
}

/// Snapshot of playback state, kept current by the play thread.
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Playback position in seconds.
    pub position: f64,
    /// File duration in seconds (0 until known).
    pub duration: f64,
    /// Whether playback is paused.
    pub paused: bool,
    /// Whether the end of the file was reached.
    pub eof: bool,
    /// Whether playback is waiting for the network cache.
    pub buffering: bool,
    /// Whether audio is muted.
    pub muted: bool,
    /// Volume in percent.
    pub volume: f64,
    /// Video codec description.
    pub video_codec: String,
    /// Source video width in pixels.
    pub width: i64,
    /// Source video height in pixels.
    pub height: i64,
    /// Active hardware decoder, `"no"` or empty for software decoding.
    pub hwdec: String,
    /// Frames dropped by the video output clock.
    pub frame_drops: i64,
    /// Frames dropped by the decoder.
    pub decoder_drops: i64,
    /// Failure from the most recent load, cleared when a new load starts.
    pub error: Option<String>,
}

/// Options fixed when a [`Player`] is created.
#[derive(Clone, Debug)]
pub struct PlayerOptions {
    /// Disable audio output (headless tests).
    pub no_audio: bool,
    /// Start muted (audio still decoded; toggle with `toggle_mute`).
    pub muted: bool,
    /// Initial volume in percent.
    pub volume: i64,
}

impl Default for PlayerOptions {
    fn default() -> Self {
        Self {
            no_audio: false,
            muted: false,
            volume: 100,
        }
    }
}

/// Frame notification. Runs on the play thread: it MUST be non-blocking and
/// must not call into `Player` (send on a channel / set a flag, nothing else).
type FrameCallback = Arc<dyn Fn() + Send + Sync>;

struct Shared {
    latest: Mutex<Option<Arc<VideoFrame>>>,
    frames_rendered: AtomicU64,
    /// `frames_rendered` when the current file loaded, or `u64::MAX` from the
    /// moment another file is requested until it has loaded, so frames of the
    /// previous file never count as the new one playing.
    frames_before_current_file: AtomicU64,
    status: Mutex<Status>,
    tracks: Mutex<Vec<Track>>,
    /// Applied by the play thread on the next `file_loaded`.
    pending_subtitles: Mutex<Option<PendingSubtitles>>,
    /// Incremented for every load so stale subtitle fetches are discarded.
    load_generation: AtomicU64,
    stop: AtomicBool,
    on_frame: Mutex<Option<FrameCallback>>,
    events: Mutex<Vec<String>>,
    version: String,
    started: Instant,
}

impl Shared {
    fn log_event(&self, message: String) {
        let line = format!("[{:>8.3}s] {message}", self.started.elapsed().as_secs_f64());
        log::info!("mpv: {message}");
        self.events.lock().push(line);
    }
}

enum Command {
    Load {
        generation: u64,
        url: String,
        start_secs: f64,
        headers: Vec<String>,
        reply: SyncSender<Result<()>>,
    },
    Stop,
    SetPaused(bool),
    Seek {
        value: f64,
        mode: i32,
    },
    SetVolume(f64),
    Cycle(String),
    SelectTrack {
        kind: i32,
        id: i64,
        reply: SyncSender<Result<()>>,
    },
    GetProperty {
        name: String,
        reply: SyncSender<String>,
    },
    SubtitleBatchFetched {
        generation: u64,
        fetched: Vec<FetchedSubtitle>,
    },
}

/// A bloodmpv player instance with its play thread.
pub struct Player {
    handle: u64,
    shared: Arc<Shared>,
    commands: Sender<Command>,
    play_thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player")
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

/// Raw client API version of the *loaded* `libbloodmpv` dylib.
pub fn client_api_version() -> (u64, u64) {
    let _thread = match BloodThread::enter() {
        Ok(thread) => thread,
        Err(error) => {
            log::warn!("bloodmpv runtime unavailable: {error:#}");
            return (0, 0);
        }
    };
    let version = sys::bloodmpv_api_version();
    (version >> 16, version & 0xffff)
}

fn version_string() -> String {
    let _thread = match BloodThread::enter() {
        Ok(thread) => thread,
        Err(error) => {
            log::warn!("bloodmpv runtime unavailable: {error:#}");
            return String::new();
        }
    };
    let mut buffer = vec![0u8; 256];
    let mut length = sys::bloodmpv_version_string(&mut buffer);
    if length > buffer.len() {
        let target = length.min(64 * 1024);
        buffer.resize(target, 0);
        length = sys::bloodmpv_version_string(&mut buffer);
    }
    let take = length.min(buffer.len());
    c_field_string(&buffer[..take])
}

fn create_handle(options: &PlayerOptions) -> Result<u64> {
    let _thread = BloodThread::enter()?;
    let handle = sys::bloodmpv_create(options.no_audio, options.muted, options.volume);
    if handle == 0 {
        let trap = sys::blood_last_trap_code();
        bail!("bloodmpv_create failed (trap code {trap})");
    }
    Ok(handle)
}

fn destroy_handle(handle: u64) {
    if handle == 0 {
        return;
    }
    match BloodThread::enter() {
        Ok(_thread) => sys::bloodmpv_destroy(handle),
        Err(error) => log::error!("bloodmpv destroy skipped: {error:#}"),
    }
}

impl Player {
    /// Create bloodmpv and start its play thread.
    pub fn new(options: PlayerOptions) -> Result<Self> {
        let (maj, min) = client_api_version();
        if maj < 2 || (maj == 2 && min < 6) {
            bail!("bloodmpv client API {maj}.{min} is too old; mpv 0.42 (API >= 2.6) required");
        }
        let handle = create_handle(&options)?;
        let version = version_string();
        let version = if version.is_empty() {
            "bloodmpv".to_string()
        } else {
            version
        };
        let shared = Arc::new(Shared {
            latest: Mutex::new(None),
            frames_rendered: AtomicU64::new(0),
            frames_before_current_file: AtomicU64::new(0),
            status: Mutex::new(Status::default()),
            tracks: Mutex::new(Vec::new()),
            pending_subtitles: Mutex::new(None),
            load_generation: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            on_frame: Mutex::new(None),
            events: Mutex::new(Vec::new()),
            version: version.clone(),
            started: Instant::now(),
        });
        shared.log_event(format!(
            "bloodmpv loaded: client API {maj}.{min}, {version}"
        ));

        let (commands, command_receiver) = channel();
        let thread = {
            let shared = shared.clone();
            let command_sender = commands.clone();
            std::thread::Builder::new()
                .name("bloodmpv-play".into())
                .spawn(move || play_loop(handle, shared, command_receiver, command_sender))
        };
        let play_thread = match thread {
            Ok(thread) => thread,
            Err(error) => {
                destroy_handle(handle);
                return Err(error.into());
            }
        };
        Ok(Self {
            handle,
            shared,
            commands,
            play_thread: Some(play_thread),
        })
    }

    /// Called on the play thread every time a new frame is published.
    /// The callback must be non-blocking and must not call into `Player`.
    pub fn set_frame_callback(&self, callback: impl Fn() + Send + Sync + 'static) {
        *self.shared.on_frame.lock() = Some(Arc::new(callback));
    }

    /// Load a URL, optionally starting at `start_secs`, with optional HTTP
    /// headers (e.g. auth). Both are *per-file* options, so neither leaks into
    /// later loads, and the header is not set globally on the player handle.
    pub fn load(&self, url: &str, start_secs: f64, headers: &[String]) -> Result<()> {
        self.load_with_subtitles(url, start_secs, headers, Vec::new(), None)
    }

    /// Like [`Self::load`], plus external subtitles (fetched with the same
    /// per-file HTTP headers) and the subtitle preference to apply once the
    /// file's tracks are known.
    pub fn load_with_subtitles(
        &self,
        url: &str,
        start_secs: f64,
        headers: &[String],
        external: Vec<ExternalSubtitle>,
        preference: Option<SubtitlePreference>,
    ) -> Result<()> {
        drop(format_http_headers(headers)?);
        let generation = self.shared.load_generation.fetch_add(1, Ordering::AcqRel) + 1;
        *self.shared.pending_subtitles.lock() = Some(PendingSubtitles {
            external,
            preference,
            headers: headers.to_vec(),
        });
        self.shared
            .frames_before_current_file
            .store(u64::MAX, Ordering::Release);
        {
            let mut status = self.shared.status.lock();
            status.error = None;
            status.buffering = false;
            status.eof = false;
        }
        let result = (|| -> Result<()> {
            let (reply, response) = sync_channel(1);
            if let Err(error) = self.send_command(Command::Load {
                generation,
                url: url.to_string(),
                start_secs,
                headers: headers.to_vec(),
                reply,
            }) {
                bail!("{error:#}");
            }
            receive_reply(response, "load")??;
            Ok(())
        })();
        if result.is_err()
            && self
                .shared
                .load_generation
                .compare_exchange(
                    generation,
                    generation + 1,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
        {
            *self.shared.pending_subtitles.lock() = None;
        }
        result
    }

    fn send_command(&self, command: Command) -> Result<()> {
        self.commands
            .send(command)
            .map_err(|_| anyhow!("bloodmpv play thread stopped"))
    }

    fn post(&self, command: Command) {
        if let Err(error) = self.send_command(command) {
            self.shared.log_event(format!("command failed: {error:#}"));
        }
    }

    /// The newest rendered frame, if any.
    pub fn latest_frame(&self) -> Option<Arc<VideoFrame>> {
        self.shared.latest.lock().clone()
    }

    /// Number of frames rendered since creation.
    pub fn frames_rendered(&self) -> u64 {
        self.shared.frames_rendered.load(Ordering::Relaxed)
    }

    /// Frames rendered from the file loaded last; 0 until it has loaded.
    pub fn frames_of_current_file(&self) -> u64 {
        match self
            .shared
            .frames_before_current_file
            .load(Ordering::Acquire)
        {
            u64::MAX => 0,
            before => self.frames_rendered().saturating_sub(before),
        }
    }

    /// Timestamped log of notable player events.
    pub fn events(&self) -> Vec<String> {
        self.shared.events.lock().clone()
    }

    /// Current playback snapshot. Reads the live status from the player so
    /// buffering is visible while the play thread is blocked on a slow read.
    pub fn status(&self) -> Status {
        let mut raw = sys::BloodMpvStatus::default();
        let rc = match BloodThread::enter() {
            Ok(_thread) => sys::bloodmpv_get_status(self.handle, &mut raw),
            Err(error) => {
                log::warn!("bloodmpv status unavailable: {error:#}");
                return self.shared.status.lock().clone();
            }
        };
        if rc != 0 {
            return self.shared.status.lock().clone();
        }
        let mut status = self.shared.status.lock();
        apply_status(&mut status, &raw);
        status.clone()
    }

    /// Read a player property as a string (empty if unavailable).
    pub fn property_string(&self, name: &str) -> String {
        let (reply, response) = sync_channel(1);
        if self
            .send_command(Command::GetProperty {
                name: name.to_string(),
                reply,
            })
            .is_err()
        {
            return String::new();
        }
        let value = receive_reply(response, "property").unwrap_or_default();
        if value.is_empty() && name == "mpv-version" {
            self.shared.version.clone()
        } else {
            value
        }
    }

    /// Toggle between playing and paused.
    pub fn toggle_pause(&self) {
        self.post(Command::Cycle("pause".into()));
    }

    /// Pause or resume.
    pub fn set_paused(&self, paused: bool) {
        self.post(Command::SetPaused(paused));
    }

    /// Seek by `secs` (negative = backwards).
    pub fn seek_relative(&self, secs: f64) {
        self.post(Command::Seek {
            value: secs,
            mode: 0,
        });
    }

    /// Seek to `secs` from the start.
    pub fn seek_absolute(&self, secs: f64) {
        self.post(Command::Seek {
            value: secs,
            mode: 1,
        });
    }

    /// Seek to `pct` percent of the duration.
    pub fn seek_percent(&self, pct: f64) {
        self.post(Command::Seek {
            value: pct,
            mode: 2,
        });
    }

    /// Cached track list.
    pub fn tracks(&self) -> Vec<Track> {
        self.shared.tracks.lock().clone()
    }

    /// Cycle `"aid"`, `"sid"` or another cycleable property.
    pub fn cycle(&self, prop: &str) {
        self.post(Command::Cycle(prop.to_string()));
    }

    /// Select a subtitle track by id, or turn subtitles off with `None`.
    pub fn select_subtitle(&self, id: Option<i64>) -> Result<()> {
        let (reply, response) = sync_channel(1);
        self.send_command(Command::SelectTrack {
            kind: 2,
            id: id.unwrap_or(-1),
            reply,
        })?;
        receive_reply(response, "select subtitle")??;
        Ok(())
    }

    /// Set the volume in percent (clamped to 0–130).
    pub fn set_volume(&self, volume: i64) {
        self.post(Command::SetVolume(f64::from(volume.clamp(0, 130) as i32)));
    }

    /// Cached volume.
    pub fn volume(&self) -> i64 {
        self.shared.status.lock().volume.round() as i64
    }

    /// Toggle mute.
    pub fn toggle_mute(&self) {
        self.post(Command::Cycle("mute".into()));
    }

    /// Cached mute state.
    pub fn is_muted(&self) -> bool {
        self.shared.status.lock().muted
    }

    /// Stop playback and unload the file.
    pub fn stop(&self) {
        self.post(Command::Stop);
        self.abort_io();
    }

    /// Abort a blocking open/read on the play thread so commands (especially
    /// stop and drop) do not wait for a stalled network operation.
    fn abort_io(&self) {
        match BloodThread::enter() {
            Ok(_thread) => {
                let rc = sys::bloodmpv_stop(self.handle);
                if rc != 0 {
                    log::warn!("bloodmpv_stop abort failed ({rc})");
                }
            }
            Err(error) => log::warn!("bloodmpv abort skipped: {error:#}"),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = self.shared.load_generation.fetch_add(1, Ordering::AcqRel);
        self.abort_io();
        if let Some(thread) = self.play_thread.take()
            && thread.join().is_err()
        {
            log::error!("bloodmpv play thread panicked");
        }
        destroy_handle(self.handle);
    }
}

fn receive_reply<T>(response: Receiver<T>, operation: &str) -> Result<T> {
    match response.recv_timeout(COMMAND_REPLY_TIMEOUT) {
        Ok(value) => Ok(value),
        Err(RecvTimeoutError::Timeout) => {
            bail!("bloodmpv play thread timed out while trying to {operation}")
        }
        Err(RecvTimeoutError::Disconnected) => bail!("bloodmpv play thread stopped"),
    }
}

struct BloodThread;

impl BloodThread {
    fn enter() -> Result<Self> {
        let rc = sys::blood_thread_enter();
        if rc != 0 {
            let trap = sys::blood_last_trap_code();
            bail!("blood_thread_enter failed (rc {rc}, trap code {trap})");
        }
        let trap = sys::blood_last_trap_code();
        if trap != 0 {
            bail!("blood_thread_enter refused (trap code {trap})");
        }
        Ok(Self)
    }
}

impl Drop for BloodThread {
    fn drop(&mut self) {
        sys::blood_thread_leave();
    }
}

fn play_loop(
    handle: u64,
    shared: Arc<Shared>,
    commands: Receiver<Command>,
    command_sender: Sender<Command>,
) {
    let _thread = match BloodThread::enter() {
        Ok(thread) => thread,
        Err(error) => {
            let message = format!("bloodmpv runtime unavailable: {error:#}");
            shared.log_event(message.clone());
            shared.status.lock().error = Some(message);
            return;
        }
    };
    let mut pool = Nv12Pool::new();
    let mut errors = ErrorOnce::default();
    let mut state = PlayState::default();
    let mut last_drop_poll = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) {
        if state.at_eof {
            // Park on the command channel so an ended file costs no CPU.
            match commands.recv_timeout(Duration::from_millis(50)) {
                Ok(command) => handle_command(handle, &shared, command, &mut state),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            continue;
        }
        process_commands(handle, &shared, &commands, &mut state);
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        update_status(handle, &shared);
        if last_drop_poll.elapsed() >= Duration::from_millis(250) {
            last_drop_poll = Instant::now();
            poll_drop_counts(handle, &shared);
        }
        let code = sys::bloodmpv_step(handle, 16);
        match code {
            0 => {}
            1 => handle_frame(handle, &shared, &mut pool, &mut errors),
            2 => {
                state.at_eof = false;
                handle_file_loaded(handle, &shared, &command_sender, &mut state);
            }
            3 => {
                if !state.at_eof {
                    state.at_eof = true;
                    update_status(handle, &shared);
                    shared.log_event("eof".into());
                }
            }
            -1 => {
                let trap = sys::blood_last_trap_code();
                let message = if trap != 0 {
                    format!("failed to open stream (trap code {trap})")
                } else {
                    "failed to open stream".to_string()
                };
                *shared.pending_subtitles.lock() = None;
                state.pending_subtitle_preference = None;
                state.at_eof = false;
                set_load_error(&shared, &message);
                shared.log_event(format!("load failed: {message}"));
                // A failed handle can report -1 repeatedly; avoid a hot loop while
                // keeping the thread alive for subsequent load/retry commands.
                std::thread::sleep(Duration::from_millis(16));
            }
            other => errors.report(&shared, format!("unexpected bloodmpv_step result {other}")),
        }
    }
}

fn set_load_error(shared: &Shared, message: &str) {
    let mut status = shared.status.lock();
    status.error = Some(message.to_string());
    status.buffering = false;
    status.eof = false;
}

fn format_http_headers(headers: &[String]) -> Result<String> {
    let mut formatted = String::new();
    for header in headers {
        if header.contains('\r') || header.contains('\n') {
            bail!("HTTP header must not contain CR or LF characters");
        }
        formatted.push_str(header);
        formatted.push_str("\r\n");
    }
    Ok(formatted)
}

fn poll_drop_counts(handle: u64, shared: &Shared) {
    let frame_drops = get_property_string(handle, "frame-drop-count")
        .parse::<i64>()
        .unwrap_or(0);
    let decoder_drops = get_property_string(handle, "decoder-frame-drop-count")
        .parse::<i64>()
        .unwrap_or(0);
    let mut status = shared.status.lock();
    status.frame_drops = frame_drops;
    status.decoder_drops = decoder_drops;
}

fn process_commands(
    handle: u64,
    shared: &Shared,
    commands: &Receiver<Command>,
    state: &mut PlayState,
) {
    for command in commands.try_iter() {
        handle_command(handle, shared, command, state);
    }
}

fn handle_command(handle: u64, shared: &Shared, command: Command, state: &mut PlayState) {
    match command {
        Command::Load {
            generation,
            url,
            start_secs,
            headers,
            reply,
        } => {
            if generation != shared.load_generation.load(Ordering::Acquire) {
                let result = Err(anyhow!("load superseded"));
                if let Err(error) = reply.send(result) {
                    shared.log_event(format!("load reply dropped: {error}"));
                }
                return;
            }
            state.at_eof = false;
            state.pending_subtitle_preference = None;
            shared.status.lock().error = None;
            let result = execute_load(handle, shared, &url, start_secs, &headers);
            if let Err(error) = reply.send(result) {
                shared.log_event(format!("load reply dropped: {error}"));
            }
        }
        Command::Stop => {
            state.at_eof = false;
            state.pending_subtitle_preference = None;
            let rc = sys::bloodmpv_stop(handle);
            if rc != 0 {
                shared.log_event(format!("stop failed ({rc})"));
            }
        }
        Command::SetPaused(paused) => {
            let rc = sys::bloodmpv_set_paused(handle, paused);
            if rc != 0 {
                shared.log_event(format!("set pause failed ({rc})"));
            }
        }
        Command::Seek { value, mode } => {
            state.at_eof = false;
            let rc = sys::bloodmpv_seek(handle, value, mode);
            if rc != 0 {
                shared.log_event(format!("seek failed ({rc})"));
            }
        }
        Command::SetVolume(volume) => {
            let rc = sys::bloodmpv_set_volume(handle, volume);
            if rc != 0 {
                shared.log_event(format!("set volume failed ({rc})"));
            }
        }
        Command::Cycle(prop) => {
            let rc = sys::bloodmpv_cycle(handle, prop.as_bytes());
            if rc != 0 {
                shared.log_event(format!("cycle {prop} failed ({rc})"));
            }
            refresh_tracks(handle, shared);
        }
        Command::SelectTrack { kind, id, reply } => {
            state.pending_subtitle_preference = None;
            let rc = sys::bloodmpv_select_track(handle, kind, id);
            let result = if rc == 0 {
                refresh_tracks(handle, shared);
                Ok(())
            } else {
                Err(anyhow!("select track failed ({rc})"))
            };
            if let Err(error) = reply.send(result) {
                shared.log_event(format!("select track reply dropped: {error}"));
            }
        }
        Command::GetProperty { name, reply } => {
            let value = get_property_string(handle, &name);
            let value = if value.is_empty() && name == "mpv-version" {
                shared.version.clone()
            } else {
                value
            };
            if let Err(error) = reply.send(value) {
                shared.log_event(format!("property reply dropped: {error}"));
            }
        }
        Command::SubtitleBatchFetched {
            generation,
            fetched,
        } => apply_fetched_subtitles(handle, shared, state, generation, fetched),
    }
}

fn execute_load(
    handle: u64,
    shared: &Shared,
    url: &str,
    start_secs: f64,
    headers: &[String],
) -> Result<()> {
    let header_fields = match format_http_headers(headers) {
        Ok(fields) => fields,
        Err(error) => {
            *shared.pending_subtitles.lock() = None;
            set_load_error(shared, &format!("{error:#}"));
            return Err(error);
        }
    };
    let rc = sys::bloodmpv_load(handle, url.as_bytes(), start_secs, header_fields.as_bytes());
    if rc != 0 {
        let trap = sys::blood_last_trap_code();
        let message = if trap != 0 {
            format!("bloodmpv_load failed ({rc}, trap code {trap})")
        } else {
            format!("bloodmpv_load failed ({rc})")
        };
        *shared.pending_subtitles.lock() = None;
        set_load_error(shared, &message);
        shared.log_event(message.clone());
        bail!("{message}");
    }
    shared.log_event("start-file".into());
    let pause_rc = sys::bloodmpv_set_paused(handle, false);
    if pause_rc != 0 {
        shared.log_event(format!("unpause after load failed ({pause_rc})"));
    }
    Ok(())
}

fn update_status(handle: u64, shared: &Shared) {
    let mut raw = sys::BloodMpvStatus::default();
    let rc = sys::bloodmpv_get_status(handle, &mut raw);
    if rc != 0 {
        return;
    }
    let mut status = shared.status.lock();
    apply_status(&mut status, &raw);
}

fn apply_status(status: &mut Status, raw: &sys::BloodMpvStatus) {
    status.position = raw.position;
    status.duration = raw.duration;
    status.volume = raw.volume;
    status.width = raw.width;
    status.height = raw.height;
    status.paused = raw.paused != 0;
    status.eof = raw.eof != 0;
    status.buffering = raw.buffering != 0;
    status.muted = raw.muted != 0;
}

fn get_property_string(handle: u64, name: &str) -> String {
    let mut buffer = vec![0u8; 8192];
    let length = sys::bloodmpv_get_property_string(handle, name.as_bytes(), &mut buffer);
    if length > buffer.len() {
        let target = length.min(1024 * 1024);
        buffer.resize(target, 0);
        let length = sys::bloodmpv_get_property_string(handle, name.as_bytes(), &mut buffer);
        let take = length.min(buffer.len());
        return c_field_string(&buffer[..take]);
    }
    let take = length.min(buffer.len());
    c_field_string(&buffer[..take])
}

fn c_field_string(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn read_tracks(handle: u64) -> Vec<Track> {
    let count = sys::bloodmpv_track_count(handle);
    let mut tracks = Vec::new();
    for index in 0..count {
        let mut raw = sys::BloodMpvTrack::default();
        if sys::bloodmpv_get_track(handle, index, &mut raw) != 0 {
            continue;
        }
        let language = c_field_string(&raw.lang);
        let title = c_field_string(&raw.title);
        let codec = c_field_string(&raw.codec);
        let label = if title.is_empty() {
            [language.as_str(), codec.as_str()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
        } else {
            title.clone()
        };
        let kind = match raw.kind {
            0 => "video",
            1 => "audio",
            2 => "sub",
            _ => "",
        };
        tracks.push(Track {
            id: raw.id,
            kind: kind.to_string(),
            language,
            title,
            label,
            selected: raw.selected != 0,
        });
    }
    tracks
}

fn refresh_tracks(handle: u64, shared: &Shared) {
    *shared.tracks.lock() = read_tracks(handle);
}

fn handle_file_loaded(
    handle: u64,
    shared: &Arc<Shared>,
    command_sender: &Sender<Command>,
    state: &mut PlayState,
) {
    update_status(handle, shared);
    let codec = get_property_string(handle, "video-codec");
    let hwdec = get_property_string(handle, "hwdec-current");
    let (width, height, duration) = {
        let mut status = shared.status.lock();
        status.video_codec = codec.clone();
        status.hwdec = hwdec.clone();
        status.error = None;
        (status.width, status.height, status.duration)
    };
    shared.log_event(format!(
        "file-loaded: {width}x{height} codec={codec} duration={duration:.1}s"
    ));
    let frames = shared.frames_rendered.load(Ordering::Relaxed);
    shared
        .frames_before_current_file
        .store(frames, Ordering::Release);
    apply_pending_subtitles(handle, shared, command_sender, state);
    refresh_tracks(handle, shared);
}

fn apply_pending_subtitles(
    handle: u64,
    shared: &Arc<Shared>,
    command_sender: &Sender<Command>,
    state: &mut PlayState,
) {
    let Some(pending) = shared.pending_subtitles.lock().take() else {
        return;
    };
    let generation = shared.load_generation.load(Ordering::Acquire);
    state.pending_subtitle_preference = Some((generation, pending.preference.clone()));
    if pending.external.is_empty() {
        if let Some(preference) = &pending.preference {
            apply_subtitle_preference(handle, shared, preference);
        }
        state.pending_subtitle_preference = None;
        *shared.tracks.lock() = read_tracks(handle);
        return;
    }
    let worker_shared = shared.clone();
    let worker_sender = command_sender.clone();
    let worker_generation = generation;
    let worker_subtitles = pending.external;
    let worker_headers = pending.headers;
    let spawn = std::thread::Builder::new()
        .name("bloodmpv-subtitle".into())
        .spawn(move || {
            let agent = subtitle_agent();
            let cancelled = || subtitle_cancelled(&worker_shared, worker_generation);
            let mut fetched = Vec::with_capacity(worker_subtitles.len());
            for subtitle in worker_subtitles {
                if cancelled() {
                    return;
                }
                let data = fetch_subtitle(&agent, &subtitle, &worker_headers, &cancelled)
                    .map_err(|error| format!("{error:#}"));
                fetched.push(FetchedSubtitle { subtitle, data });
            }
            if cancelled() {
                return;
            }
            if let Err(error) = worker_sender.send(Command::SubtitleBatchFetched {
                generation: worker_generation,
                fetched,
            }) {
                worker_shared.log_event(format!("subtitle result dropped: {error}"));
            }
        });
    if let Err(error) = spawn {
        shared.log_event(format!("subtitle fetch worker failed to start: {error}"));
        if let Some((_, Some(preference))) = state.pending_subtitle_preference.take() {
            apply_subtitle_preference(handle, shared, &preference);
        }
    }
}

fn subtitle_cancelled(shared: &Shared, generation: u64) -> bool {
    shared.stop.load(Ordering::SeqCst)
        || shared.load_generation.load(Ordering::Acquire) != generation
}

fn apply_fetched_subtitles(
    handle: u64,
    shared: &Shared,
    state: &mut PlayState,
    generation: u64,
    fetched: Vec<FetchedSubtitle>,
) {
    if generation != shared.load_generation.load(Ordering::Acquire)
        || shared.stop.load(Ordering::SeqCst)
    {
        return;
    }
    for item in fetched {
        match item.data {
            Ok(data) => {
                let format = subtitle_format(&item.subtitle.url);
                let id = sys::bloodmpv_add_subtitle_data(
                    handle,
                    &data,
                    format.as_bytes(),
                    item.subtitle.title.as_bytes(),
                    item.subtitle.language.as_bytes(),
                );
                if id >= 0 {
                    shared.log_event(format!("sub-add: {} (track {id})", item.subtitle.title));
                } else {
                    shared.log_event(format!("sub-add {} failed ({id})", item.subtitle.title));
                }
            }
            Err(error) => {
                shared.log_event(format!("sub-add {} failed: {error}", item.subtitle.title));
            }
        }
    }
    refresh_tracks(handle, shared);
    if let Some((pending_generation, Some(preference))) = state.pending_subtitle_preference.take()
        && pending_generation == generation
    {
        apply_subtitle_preference(handle, shared, &preference);
    }
    *shared.tracks.lock() = read_tracks(handle);
}

fn apply_subtitle_preference(handle: u64, shared: &Shared, preference: &SubtitlePreference) {
    let tracks = read_tracks(handle);
    if let Some(choice) = choose_subtitle(&tracks, preference) {
        let rc = sys::bloodmpv_select_track(handle, 2, choice.unwrap_or(-1));
        if rc != 0 {
            shared.log_event(format!("restoring subtitle preference failed ({rc})"));
        }
    }
}

fn subtitle_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(SUBTITLE_CONNECT_TIMEOUT)
        .timeout_read(SUBTITLE_READ_TIMEOUT)
        .timeout_write(SUBTITLE_CONNECT_TIMEOUT)
        .timeout(SUBTITLE_REQUEST_TIMEOUT)
        .build()
}

fn fetch_subtitle(
    agent: &ureq::Agent,
    subtitle: &ExternalSubtitle,
    headers: &[String],
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<u8>> {
    if cancelled() {
        bail!("cancelled");
    }
    let mut request = agent.get(&subtitle.url);
    for header in headers {
        if let Some((name, value)) = header.split_once(':') {
            request = request.set(name.trim(), value.trim());
        }
    }
    let response = request
        .call()
        .map_err(|error| anyhow!("fetch {}: {error}", subtitle.title))?;
    let mut reader = response.into_reader();
    let mut data = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if cancelled() {
            bail!("cancelled");
        }
        let read = reader
            .read(&mut chunk)
            .map_err(|error| anyhow!("fetch {}: {error}", subtitle.title))?;
        if read == 0 {
            break;
        }
        if data.len().saturating_add(read) > MAX_SUBTITLE_BYTES {
            bail!(
                "subtitle {} exceeds {MAX_SUBTITLE_BYTES} bytes",
                subtitle.title
            );
        }
        data.extend_from_slice(&chunk[..read]);
    }
    if cancelled() {
        bail!("cancelled");
    }
    if data.is_empty() {
        bail!("empty subtitle response");
    }
    Ok(data)
}

fn subtitle_format(url: &str) -> String {
    let path = url::Url::parse(url)
        .map(|parsed| parsed.path().to_ascii_lowercase())
        .unwrap_or_else(|_| url.to_ascii_lowercase());
    let extension = path.rsplit('.').next().unwrap_or_default();
    match extension {
        "ass" => "ass",
        "ssa" => "ssa",
        "vtt" | "webvtt" => "vtt",
        _ => "srt",
    }
    .to_string()
}

fn handle_frame(handle: u64, shared: &Shared, pool: &mut Nv12Pool, errors: &mut ErrorOnce) {
    let mut view = sys::BloodMpvFrameView::default();
    if !sys::bloodmpv_lock_latest_frame(handle, &mut view) {
        return;
    }
    let uploaded = upload_frame_view(&view, pool);
    sys::bloodmpv_unlock_latest_frame(handle);
    let (width, height, pixel_buffer) = match uploaded {
        Ok(frame) => frame,
        Err(error) => {
            errors.report(shared, format!("NV12 upload: {error:#}"));
            return;
        }
    };
    publish_frame(shared, width, height, pixel_buffer);
}

#[expect(
    unsafe_code,
    reason = "borrows the locked libbloodmpv NV12 plane memory"
)]
fn upload_frame_view(
    view: &sys::BloodMpvFrameView,
    pool: &mut Nv12Pool,
) -> Result<(u32, u32, CVPixelBuffer)> {
    let _sequence = view.seq;
    let (width, height) = (view.width, view.height);
    if width == 0 || height == 0 {
        bail!("empty frame {width}x{height}");
    }
    if view.y_ptr.is_null() || view.uv_ptr.is_null() {
        bail!("null frame plane pointer");
    }
    let y_stride = usize::try_from(view.y_stride)?;
    let uv_stride = usize::try_from(view.uv_stride)?;
    let height_usize = usize::try_from(height)?;
    let chroma_height = height_usize.div_ceil(2);
    let y_length = y_stride
        .checked_mul(height_usize)
        .ok_or_else(|| anyhow!("Y plane size overflow"))?;
    let uv_length = uv_stride
        .checked_mul(chroma_height)
        .ok_or_else(|| anyhow!("UV plane size overflow"))?;
    // SAFETY: `bloodmpv_lock_latest_frame` returned true, so both plane
    // pointers stay valid until `bloodmpv_unlock_latest_frame`; the lengths are
    // derived from the view's own dimensions and strides.
    let y_plane = unsafe { std::slice::from_raw_parts(view.y_ptr, y_length) };
    let uv_plane = unsafe { std::slice::from_raw_parts(view.uv_ptr, uv_length) };
    let pixel_buffer = pool.upload_nv12(width, height, y_plane, y_stride, uv_plane, uv_stride)?;
    Ok((width, height, pixel_buffer))
}

fn publish_frame(shared: &Shared, width: u32, height: u32, pixel_buffer: CVPixelBuffer) {
    let seq = shared.frames_rendered.fetch_add(1, Ordering::Relaxed) + 1;
    *shared.latest.lock() = Some(Arc::new(VideoFrame {
        width,
        height,
        pixel_buffer,
        seq,
    }));
    let callback = shared.on_frame.lock().clone();
    if let Some(callback) = callback {
        callback();
    }
}

/// Logs an error once rather than for every frame, so a persistent failure
/// cannot grow the event log without bound.
#[derive(Default)]
struct ErrorOnce(Option<String>);

impl ErrorOnce {
    fn report(&mut self, shared: &Shared, message: String) {
        if self.0.as_ref() != Some(&message) {
            shared.log_event(message.clone());
            self.0 = Some(message);
        }
    }
}

/// CPU view of a frame's NV12 planes (proof artifacts and tests only).
struct Nv12Planes<'a> {
    luma: &'a [u8],
    luma_stride: usize,
    chroma: &'a [u8],
    chroma_stride: usize,
}

impl Nv12Planes<'_> {
    /// `(y, cb, cr)` at pixel `(x, y)`; out-of-range reads give black.
    fn sample(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let luma = self
            .luma
            .get(y * self.luma_stride + x)
            .copied()
            .unwrap_or(0);
        let chroma = (y / 2) * self.chroma_stride + (x / 2) * 2;
        let cb = self.chroma.get(chroma).copied().unwrap_or(128);
        let cr = self.chroma.get(chroma + 1).copied().unwrap_or(128);
        (luma, cb, cr)
    }
}

impl VideoFrame {
    #[expect(unsafe_code, reason = "reads the locked CVPixelBuffer planes")]
    fn read_planes<R>(&self, read: impl FnOnce(&Nv12Planes<'_>) -> R) -> Result<R> {
        let buffer = &self.pixel_buffer;
        let locked = buffer.lock_base_address(kCVPixelBufferLock_ReadOnly);
        if locked != 0 {
            bail!("CVPixelBufferLockBaseAddress failed ({locked})");
        }
        let plane = |index: usize| -> &[u8] {
            // SAFETY: the buffer is locked until after `read` returns, so the plane's
            // base address stays valid for `bytes_per_row * height` bytes.
            let base = unsafe { buffer.get_base_address_of_plane(index) };
            if base.is_null() {
                return &[];
            }
            let length =
                buffer.get_bytes_per_row_of_plane(index) * buffer.get_height_of_plane(index);
            // SAFETY: see above; the slice is only read.
            unsafe { std::slice::from_raw_parts(base.cast::<u8>(), length) }
        };
        let planes = Nv12Planes {
            luma: plane(0),
            luma_stride: buffer.get_bytes_per_row_of_plane(0),
            chroma: plane(1),
            chroma_stride: buffer.get_bytes_per_row_of_plane(1),
        };
        let result = read(&planes);
        let unlocked = buffer.unlock_base_address(kCVPixelBufferLock_ReadOnly);
        if unlocked != 0 {
            log::warn!("CVPixelBufferUnlockBaseAddress failed ({unlocked})");
        }
        Ok(result)
    }

    /// Save as PNG for proof artifacts, using the same BT.601 full-range
    /// conversion as GPUI's surface shader.
    pub fn save_png(&self, path: &std::path::Path) -> Result<()> {
        let (width, height) = (self.width as usize, self.height as usize);
        let rgba = self.read_planes(|planes| {
            let mut rgba = Vec::with_capacity(width * height * 4);
            for y in 0..height {
                for x in 0..width {
                    let (luma, cb, cr) = planes.sample(x, y);
                    let (luma, cb, cr) = (
                        f32::from(luma),
                        f32::from(cb) - 128.0,
                        f32::from(cr) - 128.0,
                    );
                    let channel = |value: f32| value.round().clamp(0.0, 255.0) as u8;
                    rgba.extend_from_slice(&[
                        channel(luma + 1.402 * cr),
                        channel(luma - 0.3441 * cb - 0.7141 * cr),
                        channel(luma + 1.772 * cb),
                        255,
                    ]);
                }
            }
            rgba
        })?;
        let img = image::RgbaImage::from_raw(self.width, self.height, rgba)
            .ok_or_else(|| anyhow!("bad frame buffer"))?;
        img.save(path)?;
        Ok(())
    }

    /// Luma variance — a solid/black frame has ~0.
    pub fn luma_variance(&self) -> Result<f64> {
        let (width, height) = (self.width as usize, self.height as usize);
        self.read_planes(|planes| {
            let (mut n, mut sum, mut sq) = (0f64, 0f64, 0f64);
            for y in (0..height).step_by(7) {
                for x in (0..width).step_by(7) {
                    let luma = f64::from(planes.sample(x, y).0);
                    n += 1.0;
                    sum += luma;
                    sq += luma * luma;
                }
            }
            if n == 0.0 {
                return 0.0;
            }
            let mean = sum / n;
            sq / n - mean * mean
        })
    }

    /// Cheap content fingerprint (FNV-1a over a pixel sample).
    pub fn fingerprint(&self) -> Result<u64> {
        let (width, height) = (self.width as usize, self.height as usize);
        self.read_planes(|planes| {
            let mut h: u64 = 0xcbf29ce484222325;
            for index in (0..width * height).step_by(97) {
                let (luma, cb, cr) = planes.sample(index % width.max(1), index / width.max(1));
                for byte in [luma, cb, cr] {
                    h ^= u64::from(byte);
                    h = h.wrapping_mul(0x100000001b3);
                }
            }
            h
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subtitle(id: i64, language: &str, title: &str) -> Track {
        Track {
            id,
            kind: "sub".into(),
            language: language.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    fn preference(language: &str, title: &str) -> SubtitlePreference {
        SubtitlePreference::Track {
            language: language.into(),
            title: title.into(),
        }
    }

    #[test]
    fn choose_subtitle_matches_preference() {
        let tracks = [
            Track {
                id: 1,
                kind: "audio".into(),
                language: "vie".into(),
                ..Default::default()
            },
            subtitle(1, "eng", "English - Hearing Impaired - SUBRIP - External"),
            subtitle(2, "vie", "Vietnamese - SUBRIP - External"),
            subtitle(3, "eng", "English - SUBRIP - External"),
        ];
        assert_eq!(
            choose_subtitle(&tracks, &SubtitlePreference::Off),
            Some(None)
        );
        assert_eq!(
            choose_subtitle(
                &tracks,
                &preference("vie", "Vietnamese - SUBRIP - External")
            ),
            Some(Some(2))
        );
        assert_eq!(
            choose_subtitle(&tracks, &preference("eng", "English - SUBRIP - External")),
            Some(Some(3))
        );
        // Next episode lacks the exact title: fall back to the same language.
        assert_eq!(
            choose_subtitle(&tracks, &preference("vie", "Vietnamese - ASS - External")),
            Some(Some(2))
        );
        assert_eq!(choose_subtitle(&tracks, &preference("fre", "French")), None);
        assert_eq!(
            choose_subtitle(&tracks, &preference("", "Commentary")),
            None
        );
    }
    #[test]
    fn http_headers_are_crlf_terminated_without_embedded_line_breaks() {
        let headers = vec![
            "Authorization: MediaBrowser Client=\"ztriton\"".to_string(),
            "X-Test: one,two".to_string(),
        ];
        assert_eq!(
            format_http_headers(&headers).expect("valid headers"),
            "Authorization: MediaBrowser Client=\"ztriton\"\r\nX-Test: one,two\r\n"
        );
        assert_eq!(format_http_headers(&[]).expect("empty headers"), "");
        assert!(format_http_headers(&["X-Test: one\r\nInjected: two".into()]).is_err());
        assert!(format_http_headers(&["X-Test: one\nInjected: two".into()]).is_err());
        assert!(format_http_headers(&["X-Test: one\rInjected: two".into()]).is_err());
    }

    #[test]
    fn failed_load_keeps_play_thread_alive_for_retries() -> Result<()> {
        let player = Player::new(PlayerOptions {
            no_audio: true,
            ..Default::default()
        })?;
        player.load("file:///nonexistent/ztriton-load-failure.mp4", 0.0, &[])?;
        let wait_for_failures = |expected: usize| -> bool {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(10) {
                let failures = player
                    .events()
                    .iter()
                    .filter(|event| event.contains("load failed"))
                    .count();
                if failures >= expected {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        assert!(wait_for_failures(1), "first failed load was not reported: {:?}", player.events());
        assert!(player.status().error.is_some());
        // The thread must still answer commands and accept another load.
        assert!(!player.property_string("mpv-version").is_empty());
        player.load("file:///nonexistent/ztriton-load-failure-2.mp4", 0.0, &[])?;
        assert!(wait_for_failures(2), "retry failed load was not reported: {:?}", player.events());
        assert!(player.status().error.is_some());
        let drop_started = Instant::now();
        drop(player);
        assert!(drop_started.elapsed() < Duration::from_secs(2), "drop blocked on the play thread");
        Ok(())
    }
}

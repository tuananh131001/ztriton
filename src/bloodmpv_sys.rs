//! Raw C ABI bindings to `libbloodmpv`.

#![expect(unsafe_code, reason = "declares the libbloodmpv C ABI")]

/// Playback snapshot returned by [`bloodmpv_get_status`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct BloodMpvStatus {
    /// Playback position in seconds.
    pub position: f64,
    /// File duration in seconds.
    pub duration: f64,
    /// Volume in percent.
    pub volume: f64,
    /// Video width in pixels.
    pub width: i64,
    /// Video height in pixels.
    pub height: i64,
    /// Whether playback is paused.
    pub paused: u8,
    /// Whether the end of the file was reached.
    pub eof: u8,
    /// Whether playback is buffering.
    pub buffering: u8,
    /// Whether audio is muted.
    pub muted: u8,
    /// Padding to keep the struct 8-byte aligned.
    pub _pad: [u8; 4],
}

/// One track entry returned by [`bloodmpv_get_track`].
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BloodMpvTrack {
    /// Track id within the current file.
    pub id: i64,
    /// Track kind: `0` = video, `1` = audio, `2` = subtitle.
    pub kind: i32,
    /// Whether this track is currently selected.
    pub selected: u8,
    /// Padding to keep the struct aligned.
    pub _pad: [u8; 3],
    /// NUL-terminated UTF-8 language tag.
    pub lang: [u8; 32],
    /// NUL-terminated UTF-8 track title.
    pub title: [u8; 128],
    /// NUL-terminated UTF-8 codec name.
    pub codec: [u8; 32],
}

impl Default for BloodMpvTrack {
    fn default() -> Self {
        Self {
            id: 0,
            kind: 0,
            selected: 0,
            _pad: [0; 3],
            lang: [0; 32],
            title: [0; 128],
            codec: [0; 32],
        }
    }
}

/// Borrowed view of the latest decoded NV12 frame.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BloodMpvFrameView {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Row stride of the Y plane in bytes.
    pub y_stride: u32,
    /// Row stride of the interleaved UV plane in bytes.
    pub uv_stride: u32,
    /// Monotonic frame sequence number.
    pub seq: u64,
    /// Pointer to the Y plane; valid until [`bloodmpv_unlock_latest_frame`].
    pub y_ptr: *const u8,
    /// Pointer to the UV plane; valid until [`bloodmpv_unlock_latest_frame`].
    pub uv_ptr: *const u8,
}

impl Default for BloodMpvFrameView {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            y_stride: 0,
            uv_stride: 0,
            seq: 0,
            y_ptr: std::ptr::null(),
            uv_ptr: std::ptr::null(),
        }
    }
}

/// Attach the current thread to the Blood runtime.
///
/// Returns `0` when the thread was registered; a non-zero return or a non-zero
/// [`blood_last_trap_code`] means registration was refused and must not be
/// paired with [`blood_thread_leave`].
pub fn blood_thread_enter() -> i32 {
    // SAFETY: no arguments; the caller pairs a successful call with `blood_thread_leave`.
    unsafe { raw::blood_thread_enter() }
}

/// Detach the current thread from the Blood runtime.
pub fn blood_thread_leave() {
    // SAFETY: must be called on a thread that previously called `blood_thread_enter`.
    unsafe { raw::blood_thread_leave() }
}

/// Last trap code recorded by the Blood runtime, if any.
pub fn blood_last_trap_code() -> i32 {
    // SAFETY: reads global runtime state.
    unsafe { raw::blood_last_trap_code() }
}

/// Client API version of the loaded `libbloodmpv`.
pub fn bloodmpv_api_version() -> u64 {
    // SAFETY: reads a constant from the loaded library.
    unsafe { raw::bloodmpv_api_version() }
}

/// Write the version string into `buf` and return the number of bytes needed.
pub fn bloodmpv_version_string(buf: &mut [u8]) -> usize {
    // SAFETY: the slice pointer and length describe a valid writable buffer.
    unsafe { raw::bloodmpv_version_string(buf.as_mut_ptr(), buf.len()) }
}

/// Create a new player instance and return its handle (`0` on failure).
pub fn bloodmpv_create(no_audio: bool, muted: bool, volume: i64) -> u64 {
    // SAFETY: forwards the arguments to the C ABI.
    unsafe { raw::bloodmpv_create(no_audio, muted, volume) }
}

/// Destroy a player instance created by [`bloodmpv_create`].
pub fn bloodmpv_destroy(handle: u64) {
    // SAFETY: `handle` must be a live instance that will not be used afterwards.
    unsafe { raw::bloodmpv_destroy(handle) }
}

/// Load a media URL with optional start time and HTTP headers.
pub fn bloodmpv_load(handle: u64, url: &[u8], start_sec: f64, headers: &[u8]) -> i32 {
    // SAFETY: both slices describe valid readable buffers for the duration of the call.
    unsafe {
        raw::bloodmpv_load(
            handle,
            url.as_ptr(),
            url.len(),
            start_sec,
            headers.as_ptr(),
            headers.len(),
        )
    }
}

/// Stop playback and unload the current file.
pub fn bloodmpv_stop(handle: u64) -> i32 {
    // SAFETY: `handle` must be a live instance.
    unsafe { raw::bloodmpv_stop(handle) }
}

/// Pause or resume playback.
pub fn bloodmpv_set_paused(handle: u64, paused: bool) -> i32 {
    // SAFETY: `handle` must be a live instance.
    unsafe { raw::bloodmpv_set_paused(handle, paused) }
}

/// Seek relative (`0`), absolute (`1`) or percent (`2`).
pub fn bloodmpv_seek(handle: u64, value: f64, mode: i32) -> i32 {
    // SAFETY: `handle` must be a live instance.
    unsafe { raw::bloodmpv_seek(handle, value, mode) }
}

/// Set the volume in percent.
pub fn bloodmpv_set_volume(handle: u64, volume: f64) -> i32 {
    // SAFETY: `handle` must be a live instance.
    unsafe { raw::bloodmpv_set_volume(handle, volume) }
}

/// Set the mute state.
#[expect(dead_code, reason = "declared as part of the libbloodmpv C ABI")]
pub fn bloodmpv_set_mute(handle: u64, muted: bool) -> i32 {
    // SAFETY: `handle` must be a live instance.
    unsafe { raw::bloodmpv_set_mute(handle, muted) }
}

/// Cycle a property (for example `pause`, `mute`, `aid`, `sid`).
pub fn bloodmpv_cycle(handle: u64, prop: &[u8]) -> i32 {
    // SAFETY: `prop` describes a valid readable buffer for the duration of the call.
    unsafe { raw::bloodmpv_cycle(handle, prop.as_ptr(), prop.len()) }
}

/// Add subtitle data from memory and return its track id.
pub fn bloodmpv_add_subtitle_data(
    handle: u64,
    data: &[u8],
    fmt: &[u8],
    title: &[u8],
    lang: &[u8],
) -> i64 {
    // SAFETY: all slices describe valid readable buffers for the duration of the call.
    unsafe {
        raw::bloodmpv_add_subtitle_data(
            handle,
            data.as_ptr(),
            data.len(),
            fmt.as_ptr(),
            fmt.len(),
            title.as_ptr(),
            title.len(),
            lang.as_ptr(),
            lang.len(),
        )
    }
}

/// Select a track by kind (`0` = video, `1` = audio, `2` = subtitle) and id
/// (`< 0` turns the track type off).
pub fn bloodmpv_select_track(handle: u64, kind: i32, id: i64) -> i32 {
    // SAFETY: `handle` must be a live instance.
    unsafe { raw::bloodmpv_select_track(handle, kind, id) }
}

/// Fetch a playback snapshot.
pub fn bloodmpv_get_status(handle: u64, out: &mut BloodMpvStatus) -> i32 {
    // SAFETY: `out` is a valid, exclusively borrowed writable `BloodMpvStatus`.
    unsafe { raw::bloodmpv_get_status(handle, out) }
}

/// Read a property as a string into `buf`, returning the byte length.
pub fn bloodmpv_get_property_string(handle: u64, name: &[u8], buf: &mut [u8]) -> usize {
    // SAFETY: both slices describe valid buffers for the duration of the call.
    unsafe {
        raw::bloodmpv_get_property_string(
            handle,
            name.as_ptr(),
            name.len(),
            buf.as_mut_ptr(),
            buf.len(),
        )
    }
}

/// Number of tracks in the current file.
pub fn bloodmpv_track_count(handle: u64) -> u64 {
    // SAFETY: `handle` must be a live instance.
    unsafe { raw::bloodmpv_track_count(handle) }
}

/// Fetch track `index` into `out`.
pub fn bloodmpv_get_track(handle: u64, index: u64, out: &mut BloodMpvTrack) -> i32 {
    // SAFETY: `out` is a valid, exclusively borrowed writable `BloodMpvTrack`.
    unsafe { raw::bloodmpv_get_track(handle, index, out) }
}

/// Advance the player for up to `timeout_ms` milliseconds.
///
/// Returns `0` idle/ok, `1` frame ready, `2` file loaded, `3` EOF or `-1`
/// error/quit.
pub fn bloodmpv_step(handle: u64, timeout_ms: u32) -> i32 {
    // SAFETY: `handle` must be a live instance.
    unsafe { raw::bloodmpv_step(handle, timeout_ms) }
}

/// Lock the latest decoded frame view until [`bloodmpv_unlock_latest_frame`].
pub fn bloodmpv_lock_latest_frame(handle: u64, out: &mut BloodMpvFrameView) -> bool {
    // SAFETY: `out` is a valid, exclusively borrowed writable `BloodMpvFrameView`.
    unsafe { raw::bloodmpv_lock_latest_frame(handle, out) }
}

/// Release the frame view locked by [`bloodmpv_lock_latest_frame`].
pub fn bloodmpv_unlock_latest_frame(handle: u64) {
    // SAFETY: must balance a successful `bloodmpv_lock_latest_frame` call.
    unsafe { raw::bloodmpv_unlock_latest_frame(handle) }
}

mod raw {
    use super::{BloodMpvFrameView, BloodMpvStatus, BloodMpvTrack};

    #[link(name = "bloodmpv")]
    unsafe extern "C" {
        pub(super) fn blood_thread_enter() -> i32;
        pub(super) fn blood_thread_leave();
        pub(super) fn blood_last_trap_code() -> i32;
        pub(super) fn bloodmpv_api_version() -> u64;
        pub(super) fn bloodmpv_version_string(buf: *mut u8, len: usize) -> usize;
        pub(super) fn bloodmpv_create(no_audio: bool, muted: bool, volume: i64) -> u64;
        pub(super) fn bloodmpv_destroy(handle: u64);
        pub(super) fn bloodmpv_load(
            handle: u64,
            url_ptr: *const u8,
            url_len: usize,
            start_sec: f64,
            headers_ptr: *const u8,
            headers_len: usize,
        ) -> i32;
        pub(super) fn bloodmpv_stop(handle: u64) -> i32;
        pub(super) fn bloodmpv_set_paused(handle: u64, paused: bool) -> i32;
        pub(super) fn bloodmpv_seek(handle: u64, value: f64, mode: i32) -> i32;
        pub(super) fn bloodmpv_set_volume(handle: u64, volume: f64) -> i32;
        #[expect(dead_code, reason = "declared as part of the libbloodmpv C ABI")]
        pub(super) fn bloodmpv_set_mute(handle: u64, muted: bool) -> i32;
        pub(super) fn bloodmpv_cycle(handle: u64, prop_ptr: *const u8, prop_len: usize) -> i32;
        pub(super) fn bloodmpv_add_subtitle_data(
            handle: u64,
            data_ptr: *const u8,
            data_len: usize,
            fmt_ptr: *const u8,
            fmt_len: usize,
            title_ptr: *const u8,
            title_len: usize,
            lang_ptr: *const u8,
            lang_len: usize,
        ) -> i64;
        pub(super) fn bloodmpv_select_track(handle: u64, kind: i32, id: i64) -> i32;
        pub(super) fn bloodmpv_get_status(handle: u64, out: *mut BloodMpvStatus) -> i32;
        pub(super) fn bloodmpv_get_property_string(
            handle: u64,
            name_ptr: *const u8,
            name_len: usize,
            buf_ptr: *mut u8,
            buf_len: usize,
        ) -> usize;
        pub(super) fn bloodmpv_track_count(handle: u64) -> u64;
        pub(super) fn bloodmpv_get_track(handle: u64, index: u64, out: *mut BloodMpvTrack) -> i32;
        pub(super) fn bloodmpv_step(handle: u64, timeout_ms: u32) -> i32;
        pub(super) fn bloodmpv_lock_latest_frame(handle: u64, out: *mut BloodMpvFrameView) -> bool;
        pub(super) fn bloodmpv_unlock_latest_frame(handle: u64);
    }
}

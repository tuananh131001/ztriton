> [!IMPORTANT]
> Remove this line to confirm you've reviewed this PR before submitting.

# ztriton

![ztriton: Home, searching for "bunny", and the Big Buck Bunny page](docs/demo.gif)

A native macOS Jellyfin client built with GPUI, with playback through
libbloodmpv (an interactive playback core and C ABI implemented in Blood).

- Sign in once; the session is kept in the macOS Keychain.
- Home, detail and player screens.
- Search movies, shows and episodes across all libraries as you type
  (`⌘F`, the **Search** button, or ztriton › Search…), with results grouped
  and filterable by type.
- Hardware-decoded video via VideoToolbox (`hwdec=videotoolbox`); decoded NV12
  frames are copied into IOSurface-backed pixel buffers and drawn by GPUI with
  Metal. Codecs without a VideoToolbox decoder fall back to software decoding.
- Previous / next episode from the player.
- Subtitle picker, including sidecar files (e.g. `.srt`) stored next to the
  video on the server; the chosen subtitle is remembered.
- Playback resumes where it was left, even for watches too short for
  Jellyfin to save, and progress is reported back to the server.
- Playback settings (`⌘,`, the **Settings** button on Home, or
  ztriton › Settings…) tell the server what this Mac can handle, and the
  server sends the file as-is or converts it on the fly (transcodes):
  - **Resolution**: the largest picture to accept (Max, 4K … 360p); bigger
    videos are downscaled by the server.
  - **Bitrate**: the most data per second to accept. **Auto** (the default)
    runs a quick speed test before each play and uses the measured speed;
    **Maximum** is 360 Mbps, effectively no limit.
  - **Compatibility**: **Auto** claims what the player plays natively,
    **Compatible** only H.264 with AAC audio, **Direct Play** anything (the
    format is never converted), **Custom** your own container and codec
    lists.
  - **Force HDR/DV transcode** converts HDR and Dolby Vision video to
    regular video, for when colors look wrong.

  All four go to the server in one request when you press Play. The
  player's **Quality** menu changes resolution or bitrate for the current
  video only, restarting the stream at the same spot; saved settings stay
  as they are.

## Requirements

- The app and DMG run on macOS 14.4 Sonoma or later on Apple Silicon (arm64),
  with no mpv installed.
- To build: Rust 1.100 (`mise install`), the Xcode command line tools, and the
  Blood compiler (default `~/.blood/bin/blood`, or set `BLOOD`).
  For development, `make build`, `make test` and `cargo run` link
  `libbloodmpv.dylib` from `$(BLOODMPV_DIR)/target` (default
  `~/Projects/bloodmpv`; set `BLOODMPV_DIR` to point at a bloodmpv checkout).
  Build it once with `make bloodmpv-dev`.
  `make app`/`make dmg` build libbloodmpv and its dependencies from source for
  macOS 14.4 (`scripts/build-bloodmpv.sh`, a few minutes the first time) and
  copy them into the app bundle, since Homebrew's libraries only run on the
  macOS version they were built for. If `BLOODMPV_DIR` is not present locally,
  the script checks out the pinned bloodmpv repository revision
  (`BLOODMPV_REPO`/`BLOODMPV_REF` override it).

## Build & run

```sh
make install      # builds dist/ztriton.app, installs to ~/Applications
make app          # builds dist/ztriton.app only
make dmg          # builds dist/ztriton-<version>.dmg for releases
make vm-dmg       # builds the DMG inside a Tart macOS VM (VM=, BASE= to override)
make bloodmpv-dev # builds libbloodmpv into $(BLOODMPV_DIR)/target for development
make test         # unit + live-server tests
make bench        # CPU/memory/frame-rate benchmark while playing (needs a signed-in session)
make uninstall    # remove the app; keeps the Keychain login and device id
```

Builds are signed with your Apple Development identity when one exists
(free Apple ID, Xcode › Settings › Accounts), so the Keychain stops asking
for your password after every rebuild. Override with `SIGN_IDENTITY`.

Live-server tests read `JELLYFIN_URL`, `JELLYFIN_USER` and `JELLYFIN_PASSWORD`
from the environment or from `.env` (git-ignored). Set it up once with
`cp .env.example .env`. Live tests that write watch history require explicit
`.env`/environment credentials; do not rely on the app's saved Keychain session
for those runs. Without credentials, read-only live tests skip, except the
subtitle test, which falls back to the app's saved login.

Sign in from the app. The session is stored in the macOS Keychain, and
preferences and resume positions are stored in
`~/Library/Application Support/ztriton/`.

## Player keys

| Key | Action |
| --- | --- |
| `space` | Play / pause |
| `←` `→` (`⇧` for 60s) | Seek 10s |
| `↑` `↓` | Volume |
| `m` | Mute |
| `a` | Cycle audio track |
| `s` | Cycle subtitles (or click **CC** to pick one) |
| — | Click **Quality** to change resolution or bitrate for this video |
| `p` / `n` | Previous / next episode (or click ⏮ ⏭) |
| `f` | Fullscreen |
| `esc` | Close player |

`⌃⌘F` toggles full screen anywhere in the app, as does the button in the
top-right corner. `⌘,` opens Settings. Outside the player, `esc` or `⌫` goes back.

Verification screenshots, logs and benchmark results are written to `proof/`
(git-ignored).

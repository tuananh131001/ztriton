#!/usr/bin/env bash
# Build libbloodmpv and the libraries it needs from source for an older macOS,
# so the app bundle runs on every macOS from MACOS_MIN up. Homebrew bottles are
# built for the OS they were compiled on (macOS 26 bottles need macOS 26), so
# the bundled copies cannot come from Homebrew.
#
#   scripts/build-bloodmpv.sh [prefix]     # default prefix: target/bloodmpv
#   scripts/build-bloodmpv.sh --print-source
#
# Sources are pinned by version and SHA-256 (the versions Homebrew ships).
# bloodmpv itself comes from BLOODMPV_DIR when present, otherwise from
# BLOODMPV_REPO at the pinned BLOODMPV_REF.
# Only what ztriton uses is enabled: VideoToolbox decoding, SDL2 for bloodmpv's
# window/audio output, and libass subtitles with CoreText fonts and dav1d for
# software AV1.
set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd)
WORK="$REPO/target/bloodmpv-build"
BLOODMPV_DIR=${BLOODMPV_DIR:-$HOME/Projects/bloodmpv}
BLOODMPV_REPO=${BLOODMPV_REPO:-https://github.com/tuananh131001/bloodmpv.git}
BLOODMPV_REF=${BLOODMPV_REF:-e91714da0f88338e8193df8b321c4f7a5a397035}
BLOODMPV_CACHE=${BLOODMPV_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/ztriton/bloodmpv}
BLOOD=${BLOOD:-$(command -v blood 2>/dev/null || echo "$HOME/.blood/bin/blood")}
MACOS_MIN=${MACOS_MIN:-14.4}
JOBS=$(sysctl -n hw.ncpu)

resolve_bloodmpv_source() {
    if [ -d "$BLOODMPV_DIR" ]; then
        (cd "$BLOODMPV_DIR" && pwd)
        return 0
    fi
    if [ ! -d "$BLOODMPV_CACHE/.git" ]; then
        echo "==> bloodmpv source not found at $BLOODMPV_DIR; fetching $BLOODMPV_REPO" >&2
        mkdir -p "$(dirname "$BLOODMPV_CACHE")"
        if ! git clone --no-checkout "$BLOODMPV_REPO" "$BLOODMPV_CACHE" >&2; then
            echo "error: could not clone $BLOODMPV_REPO" >&2
            exit 1
        fi
    fi
    if ! git -C "$BLOODMPV_CACHE" fetch --force --tags origin >/dev/null 2>&1; then
        echo "warning: could not fetch updates from $BLOODMPV_REPO; using existing checkout" >&2
    fi
    if ! git -C "$BLOODMPV_CACHE" rev-parse --verify --quiet "${BLOODMPV_REF}^{commit}" >/dev/null 2>&1; then
        git -C "$BLOODMPV_CACHE" fetch --force --tags origin "$BLOODMPV_REF" >/dev/null 2>&1 || true
    fi
    if ! git -C "$BLOODMPV_CACHE" checkout --force --detach "$BLOODMPV_REF" >/dev/null 2>&1; then
        echo "error: could not check out bloodmpv $BLOODMPV_REF from $BLOODMPV_REPO" >&2
        exit 1
    fi
    (cd "$BLOODMPV_CACHE" && pwd)
}

if [ "${1:-}" = "--print-source" ]; then
    resolve_bloodmpv_source
    exit 0
fi

PREFIX=$(mkdir -p "${1:-$REPO/target/bloodmpv}" && cd "${1:-$REPO/target/bloodmpv}" && pwd)
export MACOSX_DEPLOYMENT_TARGET=$MACOS_MIN
export CFLAGS="-mmacosx-version-min=$MACOS_MIN -O2"
export CXXFLAGS=$CFLAGS
export OBJCFLAGS=$CFLAGS
export LDFLAGS="-mmacosx-version-min=$MACOS_MIN -Wl,-headerpad_max_install_names"
# Only the libraries built here may satisfy a dependency, never Homebrew's.
export PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig"
unset PKG_CONFIG_PATH

mkdir -p "$WORK/sources"

python3 -m venv "$WORK/venv"
"$WORK/venv/bin/pip" install --quiet --disable-pip-version-check \
    meson==1.9.1 ninja==1.13.0 pkgconf==2.4.3.post2 jinja2==3.1.6 glad2==2.0.8
export PATH="$WORK/venv/bin:$PATH"
export PKG_CONFIG="$WORK/venv/bin/pkgconf"

# fetch <name> <url> <sha256>: download and unpack into $WORK/<name>.
fetch() {
    local name=$1 url=$2 sha256=$3 archive
    archive="$WORK/sources/$(basename "$url")"
    if [ ! -e "$archive" ] || ! echo "$sha256  $archive" | shasum -a 256 -c --status; then
        curl --fail --location --silent --show-error --output "$archive" "$url"
    fi
    if ! echo "$sha256  $archive" | shasum -a 256 -c --status; then
        echo "error: checksum mismatch for $url" >&2
        exit 1
    fi
    rm -rf "${WORK:?}/$name"
    mkdir -p "$WORK/$name"
    tar -xf "$archive" -C "$WORK/$name" --strip-components 1
}

meson_build() {
    local name=$1
    shift
    meson setup "$WORK/$name/build" "$WORK/$name" --prefix "$PREFIX" --libdir lib \
        --buildtype release --default-library shared -Db_ndebug=true "$@"
    meson install -C "$WORK/$name/build"
}

stamp() { echo "$PREFIX/.built-$1"; }

step() {
    local name=$1
    shift
    if [ -e "$(stamp "$name")" ]; then
        return
    fi
    echo "==> $name"
    "$@"
    touch "$(stamp "$name")"
}

build_dav1d() {
    fetch dav1d https://code.videolan.org/videolan/dav1d/-/archive/1.5.4/dav1d-1.5.4.tar.bz2 \
        2abfb0c89212e6e4733a54e0ae509ec00a5b845a6360946f918806e14aedb011
    meson_build dav1d -Denable_tools=false -Denable_tests=false
}

build_freetype() {
    fetch freetype https://downloads.sourceforge.net/project/freetype/freetype2/2.15.0/freetype-2.15.0.tar.xz \
        93cd47eb719c325107f2d3cf087d06299e944c3b48a40b55537302304dea1dd5
    meson_build freetype -Dzlib=system -Dpng=disabled -Dbrotli=disabled -Dbzip2=disabled -Dharfbuzz=disabled
}

build_fribidi() {
    fetch fribidi https://github.com/fribidi/fribidi/releases/download/v1.0.18/fribidi-1.0.18.tar.xz \
        1de5e8073d035388b71d0b2d452b1da1f8caeea8a7702997b401fe1b6250727f
    meson_build fribidi -Ddocs=false -Dbin=false -Dtests=false
}

build_harfbuzz() {
    fetch harfbuzz https://github.com/harfbuzz/harfbuzz/releases/download/15.1.0/harfbuzz-15.1.0.tar.xz \
        0fc7c565443a5f4be7da65ac5ee5bd737d9b158dc908708b7689a0a5796b0c8d
    meson_build harfbuzz -Dfreetype=enabled -Dglib=disabled -Dgobject=disabled -Dcairo=disabled \
        -Dicu=disabled -Dchafa=disabled -Dtests=disabled -Ddocs=disabled -Dutilities=disabled -Dintrospection=disabled
}

build_libunibreak() {
    fetch libunibreak https://github.com/adah1972/libunibreak/releases/download/libunibreak_8_0_1/libunibreak-8.0.1.tar.gz \
        ac0dcc96c395bc86ff7f86f6b91d8b45bc8c39db775f3f1e73f947a11520737b
    (
        cd "$WORK/libunibreak"
        ./configure --prefix="$PREFIX" --disable-static --enable-shared
        make -j"$JOBS"
        make install
    )
}

build_libass() {
    fetch libass https://github.com/libass/libass/releases/download/0.17.5/libass-0.17.5.tar.xz \
        2dca25c0e0c837ddf00b52011b3f82cac1e4ddd3ad018227806b0c2288864acc
    meson_build libass -Dfontconfig=disabled -Dcoretext=enabled -Dlibunibreak=enabled \
        -Dtest=disabled -Dcompare=disabled -Dprofile=disabled -Dfuzz=disabled -Dcheckasm=disabled
}

build_ffmpeg() {
    fetch ffmpeg https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz \
        8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e
    (
        cd "$WORK/ffmpeg"
        ./configure --prefix="$PREFIX" --cc=clang --pkg-config="$PKG_CONFIG" \
            --extra-cflags="$CFLAGS" --extra-ldflags="$LDFLAGS" \
            --enable-shared --disable-static --disable-programs --disable-doc --disable-debug \
            --disable-indevs --disable-outdevs --disable-metal \
            --enable-videotoolbox --enable-audiotoolbox --enable-securetransport --enable-libdav1d
        make -j"$JOBS"
        make install
    )
}

build_sdl2() {
    fetch sdl2 https://github.com/libsdl-org/SDL/releases/download/release-2.32.10/SDL2-2.32.10.tar.gz \
        5f5993c530f084535c65a6879e9b26ad441169b3e25d789d83287040a9ca5165
    (
        cd "$WORK/sdl2"
        CC=clang ./configure --prefix="$PREFIX" --disable-static --enable-shared --disable-rpath
        make -j"$JOBS"
        make install
    )
}

build_bloodmpv() {
    local source src
    source=$(resolve_bloodmpv_source)
    if [ ! -x "$BLOOD" ]; then
        echo "error: blood compiler not found at $BLOOD" >&2
        exit 1
    fi
    src="$WORK/bloodmpv-src"
    rm -rf "$src"
    mkdir -p "$src"
    rsync -a --exclude=/target --exclude=/.git --exclude=/include --exclude=/bloodmpv \
        "$source/" "$src/"
    # bloodmpv's package.blood points the linker at Homebrew's libraries; strip
    # those flags in our copy so it links the libraries built here without
    # modifying the user's checkout. LIBRARY_PATH below finds them in $PREFIX.
    python3 - "$src/package.blood" <<'PY'
import re
import sys

path = sys.argv[1]
with open(path) as file:
    text = file.read()

def patch_ld_flags(match):
    flags = re.findall(r'"([^"]*)"', match.group(1))
    retargeted = False
    kept = []
    for flag in flags:
        if flag.startswith("-L/opt/homebrew") or flag.startswith("-L/usr/local"):
            retargeted = True
            continue
        if flag.startswith("-Wl,-rpath,/opt/homebrew") or flag.startswith("-Wl,-rpath,/usr/local"):
            retargeted = True
            flag = "-Wl,-rpath,@loader_path"
        kept.append(flag)
    if retargeted and "-Wl,-rpath,@loader_path" not in kept:
        kept.append("-Wl,-rpath,@loader_path")
    return "ld_flags: [" + ", ".join(f'"{flag}"' for flag in kept) + "]"

text = re.sub(r"ld_flags:\s*\[([^\]]*)\]", patch_ld_flags, text)
with open(path, "w") as file:
    file.write(text)
PY
    if grep -qE -- '-L(/opt/homebrew|/usr/local)' "$src/package.blood"; then
        echo "error: could not retarget bloodmpv linker flags in $src/package.blood" >&2
        exit 1
    fi
    mkdir -p "$PREFIX/include" "$PREFIX/lib"
    (
        cd "$src"
        LIBRARY_PATH="$PREFIX/lib${LIBRARY_PATH:+:$LIBRARY_PATH}" \
            "$BLOOD" build --target macos-arm64 --release --emit cdylib \
                --emit-header "$PREFIX/include/bloodmpv.h" \
                -o "$PREFIX/lib/libbloodmpv.dylib"
    )
    install_name_tool -id "@rpath/libbloodmpv.dylib" "$PREFIX/lib/libbloodmpv.dylib"
    # The patched package links the libraries built here; remap any dependency
    # or rpath that still points at Homebrew to the prefix/bundle copies as a
    # safety net. Use @rpath names (resolved via @loader_path) because the
    # absolute build prefix is longer than the Homebrew paths and would not fit
    # in the existing load commands without header padding.
    while read -r dependency; do
        case "$dependency" in
            /opt/homebrew/* | /usr/local/*) ;;
            *) continue ;;
        esac
        name=$(basename "$dependency")
        if [ ! -e "$PREFIX/lib/$name" ]; then
            echo "error: $dependency (needed by libbloodmpv) was not built in $PREFIX/lib" >&2
            exit 1
        fi
        install_name_tool -change "$dependency" "@rpath/$name" "$PREFIX/lib/libbloodmpv.dylib"
    done < <(otool -L "$PREFIX/lib/libbloodmpv.dylib" | awk 'NR > 1 { print $1 }')
    # The package adds /opt/homebrew/lib as an rpath; replace it with the
    # directory libbloodmpv lives in so the @rpath load commands resolve to
    # the libraries built here (and to siblings once bundled).
    while read -r rpath; do
        case "$rpath" in
            @*) ;;
            /opt/homebrew/* | /usr/local/*)
                install_name_tool -rpath "$rpath" "@loader_path" "$PREFIX/lib/libbloodmpv.dylib" ;;
            *)
                install_name_tool -delete_rpath "$rpath" "$PREFIX/lib/libbloodmpv.dylib" 2>/dev/null || true ;;
        esac
    done < <(otool -l "$PREFIX/lib/libbloodmpv.dylib" | awk '/cmd LC_RPATH/ { getline; getline; print $2 }')
}

step dav1d build_dav1d
step freetype build_freetype
step fribidi build_fribidi
step harfbuzz build_harfbuzz
step libunibreak build_libunibreak
step libass build_libass
step ffmpeg build_ffmpeg
step sdl2 build_sdl2
step bloodmpv build_bloodmpv

echo "libbloodmpv for macOS $MACOS_MIN+ in $PREFIX/lib"

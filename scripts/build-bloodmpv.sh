#!/usr/bin/env bash
# Build libbloodmpv and the libraries it needs from source for an older macOS,
# so the app bundle runs on every macOS from MACOS_MIN up. Homebrew bottles are
# built for the OS they were compiled on (macOS 26 bottles need macOS 26), so
# the bundled copies cannot come from Homebrew.
#
#   scripts/build-bloodmpv.sh [prefix]     # default prefix: target/bloodmpv
#
# Sources are pinned by version and SHA-256 (the versions Homebrew ships).
# Only what ztriton uses is enabled: VideoToolbox decoding, SDL2 for bloodmpv's
# window/audio output, and libass subtitles with CoreText fonts and dav1d for
# software AV1.
set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd)
PREFIX=$(mkdir -p "${1:-$REPO/target/bloodmpv}" && cd "${1:-$REPO/target/bloodmpv}" && pwd)
WORK="$REPO/target/bloodmpv-build"
BLOODMPV_DIR=${BLOODMPV_DIR:-/Users/anhnt/Projects/bloodmpv}
BLOOD=${BLOOD:-/Users/anhnt/.blood/bin/blood}
MACOS_MIN=${MACOS_MIN:-14.4}
JOBS=$(sysctl -n hw.ncpu)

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
    if [ ! -d "$BLOODMPV_DIR" ]; then
        echo "error: bloodmpv source not found at $BLOODMPV_DIR" >&2
        exit 1
    fi
    if [ ! -x "$BLOOD" ]; then
        echo "error: blood compiler not found at $BLOOD" >&2
        exit 1
    fi
    mkdir -p "$PREFIX/include" "$PREFIX/lib"
    (
        cd "$BLOODMPV_DIR"
        "$BLOOD" build --target macos-arm64 --release --emit cdylib \
            --emit-header "$PREFIX/include/bloodmpv.h" \
            -o "$PREFIX/lib/libbloodmpv.dylib"
    )
    install_name_tool -id "@rpath/libbloodmpv.dylib" "$PREFIX/lib/libbloodmpv.dylib"
    # bloodmpv's package links Homebrew's libraries; point those load commands
    # at the libraries built here so the bundle stays self-contained. Use
    # @rpath names (resolved via @loader_path) because the absolute build
    # prefix is longer than the Homebrew paths and would not fit in the
    # existing load commands without header padding.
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

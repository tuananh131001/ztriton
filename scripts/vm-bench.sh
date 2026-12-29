#!/usr/bin/env bash
# Build and measure ztriton 1080p playback inside the headless Tart VM.
#
# Runs against the current working trees by default. Set ZTRITON_REF or
# BLOODMPV_REF to a git revision to benchmark that revision instead.
#
#   scripts/vm-bench.sh [label]
#   ZTRITON_REF=acf8b91 BLOODMPV_REF=bddfc34 scripts/vm-bench.sh baseline
#   STOP_VM=0 scripts/vm-bench.sh keep-alive
#
# Results, logs, top samples and `sample` stacks land in proof/vm-bench/.
inside_vm() {
    set -euo pipefail
    export PATH="$HOME/.cargo/bin:$PATH"
    local toolchain
    toolchain=$(rustup toolchain list | awk '/default/ { print $1; exit }')
    if [ -n "$toolchain" ]; then
        export RUSTUP_TOOLCHAIN="$toolchain"
    fi

    local SHARED="/Volumes/My Shared Files"
    local BENCH="$HOME/bench"
    local SRC_DIR="$BENCH/ztriton-build"
    local BPV_DIR="$BENCH/bloodmpv-build"
    local PREFIX_BASE="$BENCH/prefix-base"
    local PREFIX="$BENCH/prefix-$LABEL"
    local VIDEO="$BENCH/bench-1080p.mp4"
    local RESULTS="$BENCH/results"
    local OUT="$SHARED/out"
    local BLOOD="$SHARED/blood/bin/blood"
    local PORT="${BENCH_PORT:-18096}"
    local LABEL="${LABEL:?}"
    local SECONDS_MEASURED="${SECONDS_MEASURED:-30}"
    local WARMUP="${WARMUP:-5}"
    local SAMPLE_SECONDS="${SAMPLE_SECONDS:-3}"
    APP_PID=""
    MOCK_PID=""

    mkdir -p "$BENCH" "$RESULTS" "$OUT" "$SRC_DIR" "$BPV_DIR"

    sync_tree() {
        local from=$1 to=$2
        shift 2
        rsync -a --delete --exclude /target --exclude /.git "$@" "$from/" "$to/"
    }

    local tmp
    tmp=$(mktemp -d)
    tar -xf "$OUT/$ZTRITON_ARCHIVE" -C "$tmp"
    sync_tree "$tmp" "$SRC_DIR"
    rm -rf "$tmp"
    tmp=$(mktemp -d)
    tar -xf "$OUT/$BLOODMPV_ARCHIVE" -C "$tmp"
    sync_tree "$tmp" "$BPV_DIR"
    rm -rf "$tmp"

    if [ ! -f "$PREFIX_BASE/lib/libbloodmpv.dylib" ]; then
        echo "==> building libbloodmpv dependencies in VM"
        (
            cd "$SRC_DIR"
            BLOODMPV_DIR="$BPV_DIR" BLOOD="$BLOOD" MACOS_MIN=14.4 \
                scripts/build-bloodmpv.sh "$PREFIX_BASE"
        )
    fi

    build_bloodmpv_lib() {
        local prefix=$1
        mkdir -p "$prefix/include" "$prefix/lib"
        (
            cd "$BPV_DIR"
            "$BLOOD" build --target macos-arm64 --release --emit cdylib \
                --emit-header "$prefix/include/bloodmpv.h" \
                -o "$prefix/lib/libbloodmpv.dylib"
        )
        install_name_tool -id @rpath/libbloodmpv.dylib "$prefix/lib/libbloodmpv.dylib"
        while read -r dependency; do
            case "$dependency" in
                /opt/homebrew/* | /usr/local/*) ;;
                *) continue ;;
            esac
            local name
            name=$(basename "$dependency")
            if [ ! -e "$prefix/lib/$name" ]; then
                echo "error: $dependency (needed by libbloodmpv) is missing in $prefix/lib" >&2
                return 1
            fi
            install_name_tool -change "$dependency" "@rpath/$name" "$prefix/lib/libbloodmpv.dylib"
        done < <(otool -L "$prefix/lib/libbloodmpv.dylib" | awk 'NR > 1 { print $1 }')
        while read -r rpath; do
            case "$rpath" in
                @*) ;;
                /opt/homebrew/* | /usr/local/*)
                    install_name_tool -rpath "$rpath" "@loader_path" "$prefix/lib/libbloodmpv.dylib" ;;
                *)
                    install_name_tool -delete_rpath "$rpath" "$prefix/lib/libbloodmpv.dylib" 2>/dev/null || true ;;
            esac
        done < <(otool -l "$prefix/lib/libbloodmpv.dylib" | awk '/cmd LC_RPATH/ { getline; getline; print $2 }')
    }

    echo "==> building libbloodmpv label=$LABEL ztriton=$ZTRITON_REF bloodmpv=$BLOODMPV_REF"
    rm -rf "$PREFIX"
    ditto "$PREFIX_BASE" "$PREFIX"
    build_bloodmpv_lib "$PREFIX"

    echo "==> building ztriton"
    (
        cd "$SRC_DIR"
        BLOODMPV_LIB_DIR="$PREFIX/lib" CARGO_TARGET_DIR="$BENCH/cargo-target" \
            cargo build --release
    )
    mkdir -p "$BENCH/bin-$LABEL"
    cp "$BENCH/cargo-target/release/ztriton" "$BENCH/bin-$LABEL/ztriton"
    local BIN="$BENCH/bin-$LABEL/ztriton"

    if [ ! -s "$VIDEO" ]; then
        echo "==> generating 1080p benchmark video"
        ffmpeg -y -hide_banner -loglevel error \
            -f lavfi -i "testsrc2=size=1920x1080:rate=30:duration=120" \
            -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=120" \
            -c:v libx264 -preset veryfast -b:v 8M -maxrate 8M -bufsize 16M \
            -pix_fmt yuv420p -g 60 -c:a aac -b:a 128k -shortest "$VIDEO"
    fi

    cleanup_vm() {
        if [ -n "${APP_PID:-}" ]; then
            kill "$APP_PID" 2>/dev/null || true
            sleep 0.3
            kill -9 "$APP_PID" 2>/dev/null || true
        fi
        if [ -n "${MOCK_PID:-}" ]; then
            kill "$MOCK_PID" 2>/dev/null || true
        fi
    }
    trap cleanup_vm EXIT

    python3 "$SHARED/src/scripts/bench-mock-jellyfin.py" \
        --port "$PORT" --media "$VIDEO" --duration 120 >"$RESULTS/mock-$LABEL.log" 2>&1 &
    MOCK_PID=$!
    for _ in $(seq 1 100); do
        curl -fsS "http://127.0.0.1:$PORT/Users/Me" >/dev/null 2>&1 && break
        sleep 0.1
    done
    curl -fsS "http://127.0.0.1:$PORT/Users/Me" >/dev/null

    local login KC
    login='{"server":"http://127.0.0.1:'"$PORT"'","username":"bench","session":{"user_id":"u1","token":"bench"}}'
    KC="$BENCH/bench.keychain-db"
    if [ ! -f "$KC" ]; then
        security create-keychain -p bench "$KC"
    fi
    security unlock-keychain -p bench "$KC"
    security set-keychain-settings -lut 21600 "$KC"
    security list-keychains -d user -s "$HOME/Library/Keychains/login.keychain-db" "$KC"
    security default-keychain -d user -s "$KC"
    security delete-generic-password -s dev.ztriton.player -a session \
        "$HOME/Library/Keychains/login.keychain-db" >/dev/null 2>&1 || true
    security delete-generic-password -s dev.ztriton.player -a session "$KC" >/dev/null 2>&1 || true
    security add-generic-password -U -A -s dev.ztriton.player -a session -w "$login" "$KC"
    security set-generic-password-partition-list -S apple-tool:,apple:,teamid: \
        -s dev.ztriton.player -a session -k bench "$KC" >/dev/null

    local CVDLINK_FIX="$BENCH/libcvdlink_fix.dylib"
    if [ ! -f "$CVDLINK_FIX" ]; then
        cat > "$BENCH/cvdlink_fix.c" <<'CSRC'
#include <CoreGraphics/CoreGraphics.h>
#include <CoreVideo/CoreVideo.h>
static int fixed_CVDisplayLinkCreateWithActiveCGDisplays(CVDisplayLinkRef *out) {
    return CVDisplayLinkCreateWithCGDisplay(CGMainDisplayID(), out);
}
#define DYLD_INTERPOSE(_replacement, _replacee)                                  \
    __attribute__((used)) static struct {                                       \
        const void *replacement;                                                \
        const void *replacee;                                                   \
    } _interpose_##_replacee __attribute__((section("__DATA,__interpose"))) = { \
        (const void *)(unsigned long)&_replacement,                             \
        (const void *)(unsigned long)&_replacee,                                \
    };
DYLD_INTERPOSE(fixed_CVDisplayLinkCreateWithActiveCGDisplays,
               CVDisplayLinkCreateWithActiveCGDisplays)
CSRC
        clang -dynamiclib -o "$CVDLINK_FIX" "$BENCH/cvdlink_fix.c" \
            -framework CoreVideo -framework CoreGraphics
    fi

    rm -f "$HOME/Library/Application Support/ztriton/resume.json"
    local LOG="$RESULTS/$LABEL-play.log"
    local TOP="$RESULTS/$LABEL-play.top"
    local SAMPLE="$RESULTS/$LABEL-sample.txt"
    rm -f "$LOG" "$TOP" "$SAMPLE"

    echo "==> playing 1080p in VM"
    DYLD_INSERT_LIBRARIES="$CVDLINK_FIX" SDL_AUDIODRIVER=invalid ZTRITON_MUTE=1 RUST_LOG="info,ztriton::stats=debug" \
        "$BIN" --autoplay first >"$LOG" 2>&1 &
    APP_PID=$!
    for _ in $(seq 1 240); do
        if grep -Eq "playback-restart|file-loaded" "$LOG"; then
            break
        fi
        if ! kill -0 "$APP_PID" 2>/dev/null; then
            echo "error: ztriton exited before playback started" >&2
            tail -40 "$LOG" >&2 || true
            exit 1
        fi
        sleep 0.25
    done
    grep -Eq "playback-restart|file-loaded" "$LOG" || {
        echo "error: playback never loaded" >&2
        tail -40 "$LOG" >&2 || true
        exit 1
    }
    for _ in $(seq 1 160); do
        grep -Eq "presented=[1-9]" "$LOG" && break
        kill -0 "$APP_PID" 2>/dev/null || break
        sleep 0.25
    done

    swift -e 'import AppKit
let pid = pid_t(CommandLine.arguments[1])!
_ = NSRunningApplication(processIdentifier: pid)?.activate(options: [.activateAllWindows, .activateIgnoringOtherApps])
' "$APP_PID" >/dev/null 2>&1 || true
    sleep "$WARMUP"

    cpu_seconds() {
        ps -o time= -p "$1" | awk -F: '{ s = 0; for (i = 1; i <= NF; i++) s = s * 60 + $i; print s }'
    }
    footprint_mb() {
        vmmap -summary "$1" 2>/dev/null | awk -v key="$2" 'index($0, key) == 1 {
            v = $NF; unit = substr(v, length(v)); n = substr(v, 1, length(v) - 1)
            if (unit == "G") n *= 1024; else if (unit == "K") n /= 1024; else if (unit == "B") n /= 1048576
            printf "%.1f", n }'
    }

    top -l $((SECONDS_MEASURED + 1)) -s 1 -pid "$APP_PID" -stats pid,cpu,mem,power >"$TOP" &
    local TOP_PID=$!
    local start_cpu start_wall start_line
    start_cpu=$(cpu_seconds "$APP_PID")
    start_wall=$(python3 -c 'import time; print(time.time())')
    start_line=$(wc -l <"$LOG")
    sleep "$SECONDS_MEASURED"
    local end_cpu end_wall end_line
    end_cpu=$(cpu_seconds "$APP_PID")
    end_wall=$(python3 -c 'import time; print(time.time())')
    end_line=$(wc -l <"$LOG")
    local footprint peak rss_mb
    footprint=$(footprint_mb "$APP_PID" "Physical footprint:")
    peak=$(footprint_mb "$APP_PID" "Physical footprint (peak):")
    rss_mb=$(ps -o rss= -p "$APP_PID" | awk '{ printf "%.1f", $1 / 1024 }')
    wait "$TOP_PID" || true

    echo "==> sampling steady-state stacks"
    sample "$APP_PID" "$SAMPLE_SECONDS" -file "$SAMPLE" >/dev/null 2>&1 || true

    local power
    power=$(awk -v pid="$APP_PID" '$1 == pid { n++; if (n > 1) { s += $4; c++ } } END { if (c) printf "%.1f", s / c; else print "n/a" }' "$TOP")
    local stats fps drops
    stats=$(sed -n "$((start_line + 1)),${end_line}p" "$LOG" | grep "ztriton::stats" || true)
    fps="n/a"; drops="n/a"
    if [ -n "$stats" ]; then
        read -r fps drops < <(printf '%s\n' "$stats" | awk '
            { for (i = 1; i <= NF; i++) { split($i, kv, "="); v[kv[1]] = kv[2] } }
            NR == 1 { t0 = v["time-pos"]; p0 = v["presented"]; d0 = v["vo_drops"] + v["decoder_drops"] }
            { t1 = v["time-pos"]; p1 = v["presented"]; d1 = v["vo_drops"] + v["decoder_drops"] }
            END { dt = t1 - t0; if (dt > 0) printf "%.2f %d\n", (p1 - p0) / dt, d1 - d0; else print "n/a n/a" }')
    fi
    local cpu
    cpu=$(awk -v a="$start_cpu" -v b="$end_cpu" -v s="$start_wall" -v e="$end_wall" 'BEGIN { printf "%.1f", (b - a) / (e - s) * 100 }')
    local line
    line="label=$LABEL ztriton_ref=$ZTRITON_REF bloodmpv_ref=$BLOODMPV_REF mode=play cpu_pct=$cpu footprint_mb=$footprint footprint_peak_mb=$peak rss_mb=$rss_mb energy_impact=$power presented_fps_per_video_sec=$fps dropped_frames=$drops window_s=$SECONDS_MEASURED"
    echo "$line" | tee -a "$OUT/results.txt"

    cp "$LOG" "$OUT/$LABEL-play.log"
    cp "$TOP" "$OUT/$LABEL-play.top"
    if [ -s "$SAMPLE" ]; then
        cp "$SAMPLE" "$OUT/$LABEL-sample.txt"
    fi
    kill "$APP_PID" 2>/dev/null || true
    sleep 0.3
    kill -9 "$APP_PID" 2>/dev/null || true
    wait "$APP_PID" 2>/dev/null || true
    APP_PID=""
    kill "$MOCK_PID" 2>/dev/null || true
    wait "$MOCK_PID" 2>/dev/null || true
    MOCK_PID=""
}

if [ "${1:-}" = "--inside" ]; then
    shift
    inside_vm
    exit 0
fi

set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd)
BLOODMPV_HOST=${BLOODMPV_DIR:-/Users/anhnt/Projects/bloodmpv}
LABEL=${1:-run}
VM=${VM:-ztriton-bench}
BASE=${BASE:-tahoe-xcode}
OUT=${OUT:-$REPO/proof/vm-bench}
ZTRITON_REF=${ZTRITON_REF:-worktree}
BLOODMPV_REF=${BLOODMPV_REF:-worktree}
SECONDS_MEASURED=${SECONDS_MEASURED:-30}
WARMUP=${WARMUP:-5}
SAMPLE_SECONDS=${SAMPLE_SECONDS:-3}
STOP_VM=${STOP_VM:-1}
mkdir -p "$OUT"

if ! tart get "$VM" >/dev/null 2>&1; then
    echo "creating VM $VM from $BASE"
    TART_NO_AUTO_PRUNE=${TART_NO_AUTO_PRUNE:-1} tart clone "$BASE" "$VM"
fi

vm_state() {
    tart list --format json | python3 -c 'import json, sys; print(next((vm["State"] for vm in json.load(sys.stdin) if vm["Name"] == sys.argv[1]), ""))' "$VM"
}

STOP_ON_EXIT=$STOP_VM
if [ "$(vm_state)" != "running" ]; then
    echo "starting VM $VM (headless)"
    nohup tart run "$VM" --no-graphics --no-clipboard \
        --dir "src:$REPO:ro" \
        --dir "bloodmpv:$BLOODMPV_HOST:ro" \
        --dir "blood:$HOME/.blood:ro" \
        --dir "out:$OUT" >"$OUT/tart-run.log" 2>&1 &
    STOP_ON_EXIT=1
fi
cleanup() {
    if [ "$STOP_ON_EXIT" = 1 ]; then
        tart stop "$VM" >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT

tart ip "$VM" --wait 120 >/dev/null
for _ in $(seq 1 90); do
    tart exec "$VM" true >/dev/null 2>&1 && break
    sleep 2
done

if ! tart exec "$VM" test -f "/Volumes/My Shared Files/src/scripts/vm-bench.sh"; then
    echo "error: VM $VM is missing the src share; stop it and rerun" >&2
    exit 1
fi

zt_archive=".ztriton-src-$LABEL.tar"
bpv_archive=".bloodmpv-src-$LABEL.tar"
if [ "$ZTRITON_REF" = worktree ]; then
    tar -cf "$OUT/$zt_archive" -C "$REPO" \
        --exclude target --exclude dist --exclude proof --exclude .git \
        --exclude .env --exclude '.env.*' --exclude .claude .
else
    git -C "$REPO" archive "$ZTRITON_REF" -o "$OUT/$zt_archive"
fi
if [ "$BLOODMPV_REF" = worktree ]; then
    tar -cf "$OUT/$bpv_archive" -C "$BLOODMPV_HOST" --exclude target --exclude .git .
else
    git -C "$BLOODMPV_HOST" archive "$BLOODMPV_REF" -o "$OUT/$bpv_archive"
fi

tart exec "$VM" zsh -lc \
    "ZTRITON_REF='$ZTRITON_REF' BLOODMPV_REF='$BLOODMPV_REF' ZTRITON_ARCHIVE='$zt_archive' BLOODMPV_ARCHIVE='$bpv_archive' LABEL='$LABEL' SECONDS_MEASURED='$SECONDS_MEASURED' WARMUP='$WARMUP' SAMPLE_SECONDS='$SAMPLE_SECONDS' bash '/Volumes/My Shared Files/src/scripts/vm-bench.sh' --inside"


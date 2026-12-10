#!/bin/bash
# Test-only measurement runner for the Android isolated image decoder.
set -euo pipefail

ADB=${ADB:-$HOME/Library/Android/sdk/platform-tools/adb}
PKG=app.termchat
IMAGES=${1:-/tmp/t2-images}
OUT=${2:-/tmp/t2-results}
DEVICE_STAGE=/data/local/tmp/t2-images
ROUNDS=${ROUNDS:-4}
mkdir -p "$OUT"

if [ ! -d "$IMAGES" ]; then
    echo "no image directory: $IMAGES" >&2
    exit 1
fi

"$ADB" shell mkdir -p "$DEVICE_STAGE"
for image in "$IMAGES"/*; do
    case "$image" in
        *.png|*.jpg|*.jpeg|*.gif) ;;
        *) continue ;;
    esac
    "$ADB" push "$image" "$DEVICE_STAGE/" >/dev/null
    "$ADB" shell chmod 0644 "$DEVICE_STAGE/$(basename "$image")"
done

wait_for_result() {
    result=""
    for _ in $(seq 1 120); do
        result=$("$ADB" logcat -d 2>/dev/null | grep 'DecoderBench' | grep -E 'bench (mode|crash)=' | tail -1 | sed 's/^.*DecoderBench[^:]*: //' || true)
        if [ -n "$result" ]; then
            return 0
        fi
        sleep 0.5
    done
    return 1
}

run_mode() {
    image=$1
    mode=$2
    shift 2
    base=$(basename "$image")
    name=${base%.*}
    "$ADB" logcat -c 2>/dev/null || true
    "$ADB" shell am force-stop "$PKG"
    sleep 0.5
    "$ADB" shell am start -W -n "$PKG/.DecoderBenchActivity" \
        --es path "$DEVICE_STAGE/$base" \
        --es mode "$mode" --ei rounds "$ROUNDS" "$@" >/dev/null
    if wait_for_result; then
        echo "$result" | tee "$OUT/$name.$mode.result"
    else
        echo "bench file=$base mode=$mode error=timeout" | tee "$OUT/$name.$mode.result"
    fi
    "$ADB" logcat -d 2>/dev/null | grep 'DecoderBench' | grep 'bench ' > "$OUT/$name.$mode.logcat" || true
}

for image in "$IMAGES"/*; do
    case "$image" in
        *.png|*.jpg|*.jpeg|*.gif) ;;
        *) continue ;;
    esac
    run_mode "$image" direct
    run_mode "$image" sandbox
done

first=$(find "$IMAGES" -name 'png-alpha*.png' | sort | head -1)
if [ -z "$first" ]; then
    first=$(find "$IMAGES" -name '*.png' | sort | head -1)
fi
if [ -n "$first" ]; then
    run_mode "$first" both
    run_mode "$first" crash --ez crash true
fi

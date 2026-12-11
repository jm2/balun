#!/usr/bin/env bash
# Meson custom_target helper: build a cdylib crate for the Android target and
# copy it to the output path Pixiewood packages (lib<target-name>.so).
#   cargo-cdylib.sh <arch> <crate-dir> <lib-stem> <output> [cargo args...]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
arch=$1 crate=$2 stem=$3 output=$(realpath -m "$4"); shift 4
cd "$crate"
"$here/cargo-android.sh" "$arch" build --release "$@" >&2
cp "${CARGO_TARGET_DIR:-$here/../target}/$arch-linux-android/release/lib$stem.so" "$output"

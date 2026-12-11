#!/usr/bin/env bash
# Run cargo for an Android target against the GTK (and later GStreamer) that
# Pixiewood's meson build produced, using the NDK's clang as linker.
#   scripts/cargo-android.sh <arch: x86_64|aarch64> <cargo args...>
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
arch=$1; shift
: "${BALUN_ANDROID_SDK:=/var/tmp/balun-android-work/sdk}"
ndk=$(ls -d "$BALUN_ANDROID_SDK"/ndk/* | sort -V | tail -1)
api=31
triple=$arch-linux-android
bin="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
env_triple=${triple//-/_}
export "CARGO_TARGET_${env_triple^^}_LINKER=$bin/$triple$api-clang"
export "CC_$env_triple=$bin/$triple$api-clang"
export "CXX_$env_triple=$bin/$triple$api-clang++"
export "AR_$env_triple=$bin/llvm-ar"
export PKG_CONFIG_ALLOW_CROSS=1
# GTK comes from Pixiewood's meson build, GStreamer from scripts/build-gstreamer.sh.
export PKG_CONFIG_LIBDIR="$here/.pixiewood/bin-$arch/meson-uninstalled:${BALUN_ANDROID_WORK:-/var/tmp/balun-android-work}/gst-build-$arch/meson-uninstalled"
export PKG_CONFIG_PATH=
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$here/target}"
exec cargo "$@" --target "$triple"

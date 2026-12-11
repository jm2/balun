#!/usr/bin/env bash
# Do what `pixiewood prepare` does, without its Perl dependencies: write the
# dependency wraps (with patches), generate the NDK toolchain cross file, run
# `meson setup` for each architecture, and write .pixiewood/pixiewood.ini so
# `pixiewood generate` and `pixiewood build` can take over.
#
# Usage: manual-prepare.sh <manifest> <arch>... (deps: "glib:hack fontconfig gtk")
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
: "${PIXIEWOOD:=/var/tmp/balun-android-work/pixiewood}"
: "${ANDROID_HOME:=/var/tmp/balun-android-work/sdk}"
: "${DEPS:=glib:hack fontconfig gtk}"
# Android Studio jars for svg icons; sp1ritCS/mini-studio provides just those.
: "${ANDROID_STUDIO_DIR:=/var/tmp/balun-android-work/mini-studio}"
manifest=$(realpath "$1"); shift
ndk=$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)
# GTK needs glslc for its Vulkan shaders; the NDK ships one.
export PATH="$ndk/shader-tools/linux-x86_64:$PATH"
cd "$here"
mkdir -p .pixiewood subprojects
for spec in $DEPS; do
  dep=${spec%%:*}; patches=${spec#"$dep"}; patches=${patches#:}
  cp "$PIXIEWOOD/prepare/wraps/$dep/$dep.wrap" "subprojects/$dep.wrap"
  if [ -n "$patches" ]; then
    mkdir -p "subprojects/packagefiles/$dep"
    files=()
    for p in ${patches//,/ }; do
      cp "$PIXIEWOOD/prepare/wraps/$dep/$p.patch" "subprojects/packagefiles/$dep/"
      files+=("$dep/$p.patch")
    done
    # diff_files belongs in the [wrap-*] section, which comes first.
    list=$(IFS=,; echo "${files[*]}")
    sed -i "0,/^\[provide\]/s||diff_files = $list\n\n[provide]|" "subprojects/$dep.wrap"
  fi
done
# Local workarounds on top of the wraps (see patches/*.patch headers). The
# subprojects are fetched by `meson setup` below, so a first run applies them
# on the next invocation; `git apply --check` keeps this idempotent.
apply_local_patches() {
  for patch in "$here"/patches/gtk-*.patch; do
    [ -d subprojects/gtk/.git ] || return 0
    # Skip a patch that is already in: git apply would otherwise find the same
    # context a second time elsewhere in the file and apply it there.
    if git -C subprojects/gtk apply --reverse --check "$patch" 2>/dev/null; then
      continue
    fi
    git -C subprojects/gtk apply --check "$patch" 2>/dev/null &&
      git -C subprojects/gtk apply "$patch" && echo "applied $(basename "$patch")"
  done
  return 0
}
apply_local_patches
cat > .pixiewood/toolchain.cross <<CROSS
[constants]
toolchain='$ndk/toolchains/llvm/prebuilt/linux-x86_64/'

[binaries]
cmake='cmake'

[properties]
cmake_toolchain_file='$ndk/build/cmake/android.toolchain.cmake'
CROSS
for arch in "$@"; do
  [ -f ".pixiewood/bin-$arch/build.ninja" ] && { echo "bin-$arch already configured"; continue; }
  wipe=(); [ -d ".pixiewood/bin-$arch/meson-private" ] && wipe=(--wipe)
  meson setup "${wipe[@]}" --cross-file .pixiewood/toolchain.cross \
    --cross-file "$PIXIEWOOD/prepare/arch/$arch.cross" \
    --cross-file "$PIXIEWOOD/prepare/android.cross" \
    --buildtype debugoptimized ${MESON_OPTIONS:-} ".pixiewood/bin-$arch" .
done
cat > .pixiewood/pixiewood.ini <<INI
[pixiewood]
manifest=$manifest
android-studio-dir=$ANDROID_STUDIO_DIR
android-sdk=$ANDROID_HOME
android-ndk=$ndk
meson-bin=meson
release=false
INI

#!/usr/bin/env bash
# Build Balun's Android package. See android/README.md.
#   android/build.sh [arm64-v8a] [x86_64]
#   android/build.sh arm64-v8a|x86_64 inputs|libraries|check
# The first writes dist/balun-android-debug.apk for the ABIs named, both by
# default, signed with a throwaway key. Of the second, `inputs` prints one
# ABI's native-library cache key, `libraries` builds only those libraries, and
# `check` runs Clippy against them instead of building Balun.
set -euo pipefail
shopt -s globstar nullglob

ndk_version=30.0.16248370
build_tools=37.0.0
platform=android-36
min_sdk=31
# Raise this when a change below alters the native libraries.
libraries_revision=2

# GStreamer plugins: the elements in docs/playback.md. Libraries they and Balun
# link come along; nothing else does.
plugins=(app audioconvert audioparsers audioresample autodetect coreelements deinterlace libav
  mpegtsdemux opensles playback typefindfunctions videoconvertscale videoparsersbad volume)
# Android's own libraries (NDK stable APIs) that the package may link.
system_libraries=(libandroid.so libc.so libdl.so libEGL.so libGLESv2.so libGLESv3.so liblog.so
  libm.so libOpenSLES.so libvulkan.so libz.so)
# Every permission the package asks for, as AndroidManifest.xml explains.
permissions=(android.permission.FOREGROUND_SERVICE
  android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK android.permission.INTERNET
  android.permission.REORDER_TASKS android.permission.WAKE_LOCK)

usage() {
  echo "usage: $0 [arm64-v8a] [x86_64]" >&2
  echo "       $0 arm64-v8a|x86_64 inputs|libraries|check" >&2
  exit 2
}
mode=apk
case ${2:-} in
  inputs | libraries | check) [ $# = 2 ] || usage; mode=$2; set -- "$1" ;;
esac
[ $# -gt 0 ] || set -- arm64-v8a x86_64
abis=("$@")
here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")

# Name everything that belongs to one ABI.
select_abi() {
  abi=$1
  case $abi in
    arm64-v8a) arch=aarch64 simd=(-Dpixman:a64-neon=enabled) ;;
    x86_64)
      arch=x86_64
      simd=(-Dpixman:sse2=enabled -Dpixman:ssse3=enabled -DFFmpeg:x86asm=enabled)
      ;;
    *) usage ;;
  esac
  triple=$arch-linux-android
  inputs=$(cd "$here" && {
    echo "$libraries_revision $ndk_version $min_sdk ${simd[*]} $(meson --version)"
    cat meson.build android.cross subprojects/**/*.*
  } | sha256sum | cut -c 1-64)
  out=${BALUN_ANDROID_OUT:-$repo/target/android}/$abi
  root=$out/root
}
for abi in "${abis[@]}"; do select_abi "$abi"; done
[ "$mode" != inputs ] || { echo "$inputs"; exit 0; }
: "${ANDROID_HOME:?set ANDROID_HOME to the Android SDK}"
ndk=$ANDROID_HOME/ndk/$ndk_version
toolchain=$ndk/toolchains/llvm/prebuilt/linux-x86_64
tools=$ANDROID_HOME/build-tools/$build_tools
jar=$ANDROID_HOME/platforms/$platform/android.jar
for path in "$toolchain" "$tools" "$jar"; do
  [ -e "$path" ] || { echo "missing $path; install it with sdkmanager" >&2; exit 1; }
done

# 1. Native libraries. An installed tree is reused until its inputs change.
native_libraries() {
  if [ "$(cat "$root/inputs" 2>/dev/null)" != "$inputs" ]; then
    rm -rf "$out"/{src,meson,root}
    mkdir -p "$out/src" "$out/../downloads"
    # Meson unpacks sources beside the project file, so give it a copy.
    cp -r "$here"/{meson.build,subprojects} "$out/src/"
    printf "[constants]\ntoolchain = '%s'\narch = '%s'\nabi = '%s'\nmin_sdk = '%s'\n" \
      "$toolchain" "$arch" "$abi" "$min_sdk" > "$out/constants.cross"
    (
      # GTK compiles its Vulkan shaders with glslc, which the NDK ships.
      export PATH="$ndk/shader-tools/linux-x86_64:$PATH"
      export MESON_PACKAGE_CACHE_DIR="$out/../downloads"
      meson setup --cross-file "$out/constants.cross" --cross-file "$here/android.cross" \
        "${simd[@]}" "$out/meson" "$out/src"
      meson compile -C "$out/meson"
      meson install -C "$out/meson" --destdir "$root" --no-rebuild --strip --quiet
    )
    cp -r "$out"/src/subprojects/gtk-4*/gdk/android/glue/java "$root/java"
    # Each library's licence, by source directory. FreeType's and libjpeg's
    # point to the texts named last; gl-headers is only headers.
    for source in "$out"/src/subprojects/*/; do
      name=$(basename "$source")
      [ "$name" != packagefiles ] && [ "$name" != gl-headers ] || continue
      notices=("$source"{COPYING,LICENSE,LICENCE,docs/FTL.TXT,README.ijg}*)
      [ ${#notices[@]} != 0 ] || { echo "$name has no licence file" >&2; exit 1; }
      mkdir -p "$root/licenses/$name"
      cp -rL "${notices[@]}" "$root/licenses/$name/"
    done
    echo "$inputs" > "$root/inputs"
  fi
}

# 2. Balun: GTK's Android runtime opens libbalun.so and calls its `main`.
# A subshell, so its exports don't reach the next ABI's Meson.
balun_library() (
  env_triple=${triple//-/_}
  export "CARGO_TARGET_${env_triple^^}_LINKER=$toolchain/bin/$triple$min_sdk-clang"
  export "CC_$env_triple=$toolchain/bin/$triple$min_sdk-clang"
  export "AR_$env_triple=$toolchain/bin/llvm-ar"
  export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_PATH='' PKG_CONFIG_SYSROOT_DIR="$root"
  export PKG_CONFIG_LIBDIR="$root/lib/$abi/pkgconfig"
  if [ "$mode" = check ]; then
    (cd "$repo" && cargo clippy --locked --release --lib --features desktop --target "$triple" \
      --target-dir "$out/cargo" -- -D warnings)
  else
    (cd "$repo" && cargo rustc --locked --release --lib --crate-type cdylib --features desktop \
      --target "$triple" --target-dir "$out/cargo")
  fi
)

# 3. Balun and the libraries it needs, for the package's lib/$abi.
stage_libraries() {
  mkdir -p "$apk/lib/$abi"
  # GStreamer's plugins sit beside the other libraries: an APK has no subdirectories there.
  cp "$out/cargo/$triple/release/libbalun.so" "$apk/lib/$abi/"
  for name in "${plugins[@]}"; do
    cp "$root/lib/$abi/gstreamer-1.0/libgst$name.so" "$apk/lib/$abi/"
  done
  # Then every library those link, and fail on anything neither built nor Android's.
  added=1
  while [ "$added" = 1 ]; do
    added=0
    needs=$("$readelf" --needed-libs "$apk/lib/$abi"/*.so | grep -o '^ *lib[^ ]*\.so' | sort -u)
    for needed in $needs; do
      if [ -e "$apk/lib/$abi/$needed" ] || [[ " ${system_libraries[*]} " == *" $needed "* ]]; then
        continue
      fi
      [ -f "$root/lib/$abi/$needed" ] || { echo "nothing provides $needed" >&2; exit 1; }
      cp "$root/lib/$abi/$needed" "$apk/lib/$abi/" && added=1
    done
  done
}

apk=${BALUN_ANDROID_OUT:-$repo/target/android}/apk
readelf=$toolchain/bin/llvm-readelf
[ "$mode" = apk ] || { native_libraries; [ "$mode" = libraries ] || balun_library; exit 0; }
rm -rf "$apk"
for abi in "${abis[@]}"; do
  select_abi "$abi"
  native_libraries
  balun_library
  stage_libraries
done

# 4. The rest of the package: assets, resources, and Java, the same for every ABI.
mkdir -p "$apk"/{assets/share/glib-2.0/schemas,res/mipmap-xxxhdpi,classes}
# GTK has some icons built in; take the others that Balun names from Adwaita.
icons=share/icons/Adwaita
mkdir -p "$apk/assets/$icons"
cp "$root/$icons/index.theme" "$apk/assets/$icons/"
for name in $(grep -rhoE '[a-z0-9-]+-symbolic' "$repo"/src/{app.rs,ui} | sort -u); do
  (cd "$root" && cp --parents "$icons"/symbolic/*/"$name.svg" "$apk/assets/") ||
    { echo "Adwaita has no icon named $name" >&2; exit 1; }
done
cp -r "$repo/data/icons/hicolor" "$apk/assets/share/icons/"
cp "$repo/LICENSE" "$apk/assets/"
# The licences of everything else inside: the native libraries (the same
# sources for every ABI), then the Rust crates linked into Balun.
cp -rL "$root/licenses" "$apk/assets/"
for abi in "${abis[@]}"; do
  select_abi "$abi"
  (cd "$repo" && cargo tree --locked -e normal,no-proc-macro --features desktop --target "$triple" \
    --prefix none --format '{p}|{l}')
done | sed 's/ (\*)$//' | sort -u | while IFS='|' read -r package licence; do
  read -r name version _ <<< "$package"
  [ "$name" != balun ] || continue
  crate=$name-${version#v}
  echo "$crate: $licence" >> "$apk/assets/licenses/rust-crates.txt"
  sources=("${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$crate")
  [ ${#sources[@]} != 0 ] || { echo "no source for $crate" >&2; exit 1; }
  notices=("${sources[0]}"/{COPYING,LICENSE,LICENCE,NOTICE,UNLICENSE}*)
  [ ${#notices[@]} = 0 ] || { mkdir -p "$apk/assets/licenses/rust/$crate" &&
    cp -rL "${notices[@]}" "$apk/assets/licenses/rust/$crate/"; }
done
glib-compile-schemas --targetdir "$apk/assets/share/glib-2.0/schemas" "$root/share/glib-2.0/schemas"
cp -r "$here"/res/* "$apk/res/"
cp "$repo/data/icons/hicolor/512x512/apps/io.github.jm2.Balun.png" \
  "$apk/res/mipmap-xxxhdpi/ic_launcher_foreground.png"
# GTK unpacks the assets again whenever this 128-byte fingerprint changes.
find "$apk/assets" -type f -print0 | sort -z | xargs -0 sha512sum | sha512sum | head -c 128 \
  > "$apk/afpr" && mv "$apk/afpr" "$apk/assets/afpr"

version=$(sed -n '0,/^version = /s/^version = "\(.*\)"/\1/p' "$repo/Cargo.toml")
# A prerelease shares its release's code, which Android accepts as an update.
IFS=.-+ read -r major minor patch _ <<< "$version"
"$tools/aapt2" compile --dir "$apk/res" -o "$apk/res.zip"
"$tools/aapt2" link -o "$apk/balun.apk" -I "$jar" --manifest "$here/AndroidManifest.xml" \
  --min-sdk-version "$min_sdk" --target-sdk-version "${platform#android-}" \
  --version-name "$version" --version-code $((major * 10000 + minor * 100 + patch)) \
  -A "$apk/assets" --java "$apk/java" "$apk/res.zip"
# GTK's Java marks itself up with these androidx annotations, which do nothing at run time.
mkdir -p "$apk/annotations"
for name in Keep NonNull Nullable UiThread; do
  echo "package androidx.annotation; public @interface $name {}" > "$apk/annotations/$name.java"
done
javac -encoding UTF-8 -nowarn -Xlint:none --release 17 -cp "$jar" -d "$apk/classes" \
  "$apk"/annotations/*.java "$apk"/java/**/*.java "$root"/java/**/*.java "$here"/java/**/*.java
"$tools/d8" --release --min-api "$min_sdk" --lib "$jar" --output "$apk" "$apk"/classes/**/*.class
(cd "$apk" && zip -q -X -r balun.apk classes.dex lib)

keystore=${BALUN_ANDROID_OUT:-$repo/target/android}/debug.keystore
[ -f "$keystore" ] || keytool -genkeypair -keystore "$keystore" -storepass android -alias debug \
  -keyalg RSA -validity 10000 -dname CN=debug
mkdir -p "$repo/dist"
result=$repo/dist/balun-android-debug.apk
# apksigner also aligns the package.
"$tools/apksigner" sign --ks "$keystore" --ks-pass pass:android --v1-signing-enabled false \
  --v4-signing-enabled false --out "$result" "$apk/balun.apk"
# Exercise the same certificate parsing release.yml uses, so an apksigner format
# change fails CI before a tagged release.
certs=$("$tools/apksigner" verify --print-certs "$result")
found=$(sed -n 's/^.* certificate SHA-256 digest: //p' <<< "$certs" | sort -u)
[[ "$found" =~ ^[0-9a-f]{64}$ ]] || {
  echo "could not read one certificate digest from $tools/apksigner; got: '${found:-<none>}'" >&2
  exit 1
}

# 5. Reopen the package: exactly what was staged, the reviewed permissions, and
# nothing the release component policy denies.
check=$apk.check
rm -rf "$check" && mkdir -p "$check"
(cd "$check" && unzip -q "$result")
diff <(cd "$check" && find assets lib -type f | sort) <(cd "$apk" && find assets lib -type f | sort)
diff <("$tools/aapt2" dump permissions "$result" |
  sed -n "s/^uses-permission: name='\(.*\)'$/\1/p" | sort) \
  <(printf '%s\n' "${permissions[@]}" | sort)
"$repo/build-aux/linux/validate-package-compliance.sh" --tree "$check"
rm -rf "$check"
ls -l "$result"

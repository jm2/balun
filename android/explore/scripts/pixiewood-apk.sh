#!/usr/bin/env bash
# Package one target as an APK: point .pixiewood/pixiewood.ini at its manifest,
# then run `pixiewood generate` and `pixiewood build` in the build container.
# Copies the APK to apks/<target>-<arch>-debug.apk.
#   scripts/pixiewood-apk.sh <target-dir> [arch]
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
target=$1 arch=${2:-x86_64}
cd "$here"
sed -i "s|^manifest=.*|manifest=$here/$target/pixiewood.xml|" .pixiewood/pixiewood.ini
rm -rf .pixiewood/android .pixiewood/root
ndk=$(sed -n 's/^android-ndk=//p' .pixiewood/pixiewood.ini)
pw=/var/tmp/balun-android-work/pixiewood/pixiewood
[ -x "$target/prepare.sh" ] && "$target/prepare.sh"
"$here/scripts/in-container.sh" sh -c "export PATH=$ndk/shader-tools/linux-x86_64:\$PATH; $pw generate"
# Pixiewood derives permissions from the metainfo alone (INTERNET only for
# internet "always"/"first-run"); EXTRA_PERMISSIONS adds android.permission.*
# names to the generated manifest.
for perm in ${EXTRA_PERMISSIONS:-}; do
  sed -i "0,/<uses-permission /s||<uses-permission android:name=\"android.permission.$perm\"/>\n\t\t\t<uses-permission |" \
    .pixiewood/android/app/src/main/AndroidManifest.xml
done
# GStreamer finds plugins by scanning a directory, which needs the native
# libraries extracted at install time (AGP otherwise leaves them in the APK).
if [ "${EXTRACT_NATIVE_LIBS:-0}" = 1 ]; then
  sed -i 's|^    lint {|    packaging {\n        jniLibs {\n            useLegacyPackaging = true\n        }\n    }\n\n    lint {|' \
    .pixiewood/android/app/build.gradle
  grep -q useLegacyPackaging .pixiewood/android/app/build.gradle
fi
# The default 2 GB heap runs out packaging optimised libraries with debug info.
sed -i 's/-Xmx2048m/-Xmx6g/' .pixiewood/android/gradle.properties
"$here/scripts/in-container.sh" sh -c "export PATH=$ndk/shader-tools/linux-x86_64:\$PATH; $pw build"
mkdir -p apks
abi=$arch; [ "$arch" = aarch64 ] && abi=arm64-v8a  # Gradle names splits by Android ABI
cp ".pixiewood/android/app/build/outputs/apk/debug/app-$abi-debug.apk" "apks/$target-$arch-debug.apk"
ls -l "apks/$target-$arch-debug.apk"

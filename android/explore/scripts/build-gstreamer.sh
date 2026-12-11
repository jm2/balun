#!/usr/bin/env bash
# Cross-build GStreamer (monorepo, with FFmpeg via its meson port) for Android
# against the glib that Pixiewood's meson build produced, so the app has one
# shared glib. Installs into $work/gst-root-<arch> with the same lib/<abi>
# layout Pixiewood uses.
#   scripts/build-gstreamer.sh <arch> [extra meson -D options...]
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
arch=$1; shift
work=${BALUN_ANDROID_WORK:-/var/tmp/balun-android-work}
src=${GST_SRC:-$work/gstreamer}           # git clone --branch 1.28.10
pw=${PIXIEWOOD_DIR:-$work/pixiewood}
build=$work/gst-build-$arch
root=$work/gst-root-$arch
# The -uninstalled.pc files glib generates as a subproject point its tool
# variables at <builddir>/gobject/... instead of <builddir>/subprojects/glib/...,
# and those tools (glib-compile-resources) are Android binaries anyway. Use an
# overlay with the build machine's glib tools.
pcdir=$work/pc-$arch
rm -rf "$pcdir"; mkdir -p "$pcdir"
cp "$here/.pixiewood/bin-$arch/meson-uninstalled/"*.pc "$pcdir/"
for tool in gdbus glib_compile_resources glib_compile_schemas glib_genmarshal glib_mkenums; do
  bin=$(command -v "${tool//_/-}")
  sed -i "s|^$tool=.*|$tool=$bin|" "$pcdir/"*-uninstalled.pc
done
sed -i "s|^gdbus_codegen=.*|gdbus_codegen=$(command -v gdbus-codegen)|" "$pcdir/"*-uninstalled.pc
# The uninstalled gio .pc also lacks giomoduledir, which gst-plugins-base reads.
grep -q '^giomoduledir=' "$pcdir/gio-2.0-uninstalled.pc" ||
  sed -i '1i giomoduledir=${libdir}/gio/modules' "$pcdir/gio-2.0-uninstalled.pc"
export PKG_CONFIG_LIBDIR=$pcdir
export PKG_CONFIG_PATH=
# Cross builds only use pkg-config when the cross file names one; Pixiewood's
# GTK build never needed it because everything there is a subproject.
printf "[binaries]\npkg-config = 'pkg-config'\n" > "$work/pkgconfig.cross"
# auto_features=disabled also turns off every FFmpeg codec and its threading,
# so name what Balun's streams need: MPEG-2/H.264/HEVC video, AC-3/E-AC-3/AAC/
# MPEG audio, and the matching parsers.
ffmpeg=(-DFFmpeg:pthreads=enabled -DFFmpeg:asm=enabled)
for c in mpeg1video mpeg2video mpegvideo h264 hevc ac3 ac3_fixed eac3 aac aac_latm mp2 mp2float mp3; do
  ffmpeg+=("-DFFmpeg:${c}_decoder=enabled")
done
for c in mpegvideo mpegaudio h264 hevc ac3 aac aac_latm; do
  ffmpeg+=("-DFFmpeg:${c}_parser=enabled")
done
case $arch in x86_64) ffmpeg+=(-DFFmpeg:x86asm=enabled) ;; esac
if [ ! -f "$build/build.ninja" ]; then
  rm -rf "$build"
  meson setup "$build" "$src" \
    --cross-file "$work/pkgconfig.cross" \
    --cross-file "$here/.pixiewood/toolchain.cross" \
    --cross-file "$pw/prepare/arch/$arch.cross" \
    --cross-file "$pw/prepare/android.cross" \
    --buildtype debugoptimized \
    -Dauto_features=disabled \
    -Dbase=enabled -Dgood=enabled -Dbad=enabled -Dlibav=enabled \
    -Dugly=disabled -Ddevtools=disabled -Dges=disabled -Drtsp_server=disabled \
    -Dgst-examples=disabled -Dpython=disabled -Dtls=disabled -Dlibnice=disabled \
    -Dgst-full=disabled -Dtools=enabled -Dorc=enabled -Dintrospection=disabled \
    -Dtests=disabled -Dexamples=disabled -Ddoc=disabled -Dnls=disabled \
    -Dgstreamer:ptp-helper=disabled -Dgstreamer:coretracers=enabled \
    -Dgst-plugins-base:app=enabled -Dgst-plugins-base:playback=enabled \
    -Dgst-plugins-base:typefind=enabled -Dgst-plugins-base:videoconvertscale=enabled \
    -Dgst-plugins-base:audioconvert=enabled -Dgst-plugins-base:audioresample=enabled \
    -Dgst-plugins-base:volume=enabled -Dgst-plugins-base:videotestsrc=enabled \
    -Dgst-plugins-base:audiotestsrc=enabled \
    -Dgst-plugins-base:gl=enabled -Dgst-plugins-base:gl_api=gles2 \
    -Dgst-plugins-base:gl_platform=egl -Dgst-plugins-base:gl_winsys=android \
    -Dgst-plugins-good:deinterlace=enabled -Dgst-plugins-good:autodetect=enabled \
    -Dgst-plugins-good:audioparsers=enabled \
    -Dgst-plugins-bad:gl=enabled -Dgst-plugins-bad:mpegtsdemux=enabled -Dgst-plugins-bad:videoparsers=enabled \
    -Dgst-plugins-bad:androidmedia=enabled -Dgst-plugins-bad:opensles=enabled \
    -Dgst-plugins-bad:debugutils=enabled \
    "${ffmpeg[@]}" "$@"
fi
ninja -C "$build"
rm -rf "$root"
meson install -C "$build" --destdir "$root" --no-rebuild >/dev/null
echo "installed into $root"

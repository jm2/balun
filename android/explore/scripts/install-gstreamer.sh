#!/usr/bin/env bash
# meson install script: copy GStreamer's shared libraries and plugins (built by
# scripts/build-gstreamer.sh) flat into the app's libdir.
#   install-gstreamer.sh <gst-root> <libdir>
set -euo pipefail
gst_root=$1 libdir=$2
dest="${MESON_INSTALL_DESTDIR_PREFIX:?}/$libdir"
mkdir -p "$dest"
n=0
for f in "$gst_root/$libdir"/*.so "$gst_root/$libdir"/gstreamer-1.0/*.so; do
  [ -e "$f" ] || continue
  # Never overwrite what the app's own build installed (glib, gtk, ...).
  [ -e "$dest/$(basename "$f")" ] && continue
  install -m 755 "$f" "$dest/"
  n=$((n + 1))
done
echo "install-gstreamer: copied $n libraries into $dest"

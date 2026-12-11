#!/usr/bin/env bash
# Run by scripts/pixiewood-apk.sh before `pixiewood generate`.
# Pixiewood finds the app id with an XPath in the AppStream namespace
# (https://specifications.freedesktop.org/metainfo/1.0); Balun's metainfo, like
# most, has no namespace. Write a namespaced copy with the content unchanged.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
sed '0,/<component /s|<component |<component xmlns="https://specifications.freedesktop.org/metainfo/1.0" |' \
  "$here/../../../data/io.github.jm2.Balun.metainfo.xml" > "$here/metainfo.xml"

# Android has no icon theme, so GTK shows only the icons it has built in and a
# placeholder for the rest. Bundle those Balun names that GTK lacks, from the
# host's adwaita-icon-theme (CC-BY-SA 3.0 or LGPL 3, GNOME Project). GTK finds
# them by itself under the application's resource path.
gtk_icons="$here/../subprojects/gtk/gtk/icons"
theme=${ADWAITA_ICONS:-/usr/share/icons/Adwaita/symbolic}
icons="$here/icons"
[ -d "$gtk_icons" ] || { echo "no GTK source at $gtk_icons" >&2; exit 1; }
rm -rf "$icons" && mkdir -p "$icons"
{
  echo '<?xml version="1.0" encoding="UTF-8"?>'
  echo '<gresources><gresource prefix="/io/github/jm2/Balun/icons">'
  grep -rhoE '"[a-z0-9-]+-symbolic"' "$here/../../../src/ui" "$here/../../../src/app.rs" \
    | tr -d '"' | sort -u | while read -r name; do
      [ -e "$gtk_icons/$name.svg" ] && continue
      source=$(find "$theme" -name "$name.svg" -print -quit)
      [ -n "$source" ] || { echo "no icon named $name in GTK or $theme" >&2; exit 1; }
      cp "$source" "$icons/"
      echo "  <file>$name.svg</file>"
    done
  echo '</gresource></gresources>'
} > "$icons/icons.gresource.xml"
echo "bundled icons: $(find "$icons" -name '*.svg' | wc -l)"

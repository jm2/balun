#!/usr/bin/env bash
# Run by scripts/pixiewood-apk.sh before `pixiewood generate`.
# Pixiewood finds the app id with an XPath in the AppStream namespace
# (https://specifications.freedesktop.org/metainfo/1.0); Balun's metainfo, like
# most, has no namespace. Write a namespaced copy with the content unchanged.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
sed '0,/<component /s|<component |<component xmlns="https://specifications.freedesktop.org/metainfo/1.0" |' \
  "$here/../../../data/io.github.jm2.Balun.metainfo.xml" > "$here/metainfo.xml"

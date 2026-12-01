#!/usr/bin/env python3
"""Track the native libraries in Balun's macOS and Windows packages that a stream reaches.

The DMG bundles Homebrew's GStreamer, FFmpeg, GLib, and GTK, and the Windows ZIP and
installer bundle MSYS2's. Neither gets a distribution's security updates: a fix reaches
users only when Balun is rebuilt and released. This script compares what Homebrew and
MSYS2 offer now with ``build-aux/packaging/bundled-versions.txt``, the versions recorded
at the last release:

  scripts/bundled_versions.py --check   # print the changes (Markdown); exit 3 if any
  scripts/bundled_versions.py --write   # record the current versions (at a release)

Exit status 2: a source could not be queried or did not list every package (no report is
better than a wrong one, and the baseline is left as it was). Homebrew's versions come
from formulae.brew.sh and MSYS2's from packages.msys2.org. The Flatpak and the native
Linux packages use their runtime's or distribution's libraries and are not tracked.

This is a version-drift alert, not H1.4's advisory response: it does not decide whether
a change fixes anything Balun reaches.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "build-aux/packaging/bundled-versions.txt"

# Code a tuner's stream or a device's replies reach: GStreamer's demuxers, parsers, and
# plugins, FFmpeg and the decoders it and the bundled plugins load, and the text stack
# that renders device-supplied channel names. Encoders, compression, image loaders (only
# the package's own icons reach them), and TLS (Balun's device HTTP is plain, and
# GStreamer's and FFmpeg's network sources are never used) are bundled but not tracked.
HOMEBREW = [  # Homebrew's gstreamer formula carries every plugin set, gst-libav included
    "gstreamer", "ffmpeg", "dav1d", "libvpx", "opus", "faad2", "mpg123",
    "glib", "gtk4", "pango", "harfbuzz", "freetype",
]
MSYS2 = [  # base names; CLANG64 and CLANGARM64 must both carry them, at one version
    "gstreamer", "gst-plugins-base", "gst-plugins-good", "gst-plugins-bad",
    "gst-plugins-rs", "gst-libav", "ffmpeg", "dav1d", "libvpx", "opus", "faad2",
    "mpg123", "libde265", "openh264", "fdk-aac",
    "glib2", "gtk4", "pango", "harfbuzz", "freetype",
]
SOURCES = {"homebrew": HOMEBREW, "msys2": MSYS2}
SOURCE_NAMES = {"homebrew": "Homebrew (macOS)", "msys2": "MSYS2 (Windows)"}
MSYS2_REPOSITORIES = ("clang64", "clangarm64")


class QueryError(Exception):
    """A source could not be queried."""


def fetch_json(url: str):
    headers = {"User-Agent": "balun-bundled-versions", "Accept": "application/json"}
    try:
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as r:
            return json.load(r)
    except (OSError, ValueError) as e:
        raise QueryError(f"{url}: {e}") from e


def homebrew_versions(fetch=fetch_json) -> dict[str, str]:
    versions = {}
    for name in HOMEBREW:
        d = fetch(f"https://formulae.brew.sh/api/formula/{urllib.parse.quote(name)}.json")
        try:
            v = d["versions"]["stable"]
        except (KeyError, TypeError) as e:
            raise QueryError(f"Homebrew: no stable version for {name}") from e
        versions[name] = f"{v}_{d['revision']}" if d.get("revision") else v
    return versions


def msys2_versions(fetch=fetch_json) -> dict[str, str]:
    versions = {}
    for name in MSYS2:
        # By the mingw-w64- base name: a plain name can match an MSYS package first.
        q = urllib.parse.urlencode({"query": f"mingw-w64-{name}", "qtype": "pkg"})
        exact = ((fetch(f"https://packages.msys2.org/api/search?{q}") or {})
                 .get("results") or {}).get("exact")
        if (exact and exact.get("name") == f"mingw-w64-{name}"
                and all(r in exact.get("repos", []) for r in MSYS2_REPOSITORIES)):
            versions[name] = exact["version"]
    return versions


def current(fetch=fetch_json) -> dict[tuple[str, str], str]:
    """{(source, package): version} for every source."""
    found = {}
    for source, query in (("homebrew", homebrew_versions), ("msys2", msys2_versions)):
        for package, version in query(fetch).items():
            found[(source, package)] = version
    return found


def missing(found: dict[tuple[str, str], str]) -> list[tuple[str, str]]:
    expected = {(s, p) for s, packages in SOURCES.items() for p in packages}
    return sorted(expected - found.keys())


def read_baseline(text: str) -> dict[tuple[str, str], str]:
    rows = {}
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) != 3 or fields[0] not in SOURCES or (fields[0], fields[1]) in rows:
            raise ValueError(f"bundled-versions.txt line {number} is not a unique "
                             "source<TAB>package<TAB>version row")
        rows[(fields[0], fields[1])] = fields[2]
    return rows


def render_baseline(found: dict[tuple[str, str], str]) -> str:
    lines = [
        "# The native libraries a stream reaches in Balun's macOS and Windows packages,",
        "# as their sources offered them at the last release: scripts/bundled_versions.py",
        "# --write records them, and the daily Bundled libraries workflow (--check) opens",
        "# an issue when they move. Source<TAB>package<TAB>version.",
    ]
    lines += [f"{s}\t{p}\t{v}" for (s, p), v in sorted(found.items())]
    return "\n".join(lines) + "\n"


def report(base: dict[tuple[str, str], str], found: dict[tuple[str, str], str]) -> str:
    """The Markdown table of what moved, or an empty string."""
    changes = [(s, p, base.get((s, p), "(not recorded)"), v)
               for (s, p), v in sorted(found.items()) if base.get((s, p)) != v]
    if not changes:
        return ""
    lines = ["| Package | Source | At the last release | Now |", "|---|---|---|---|"]
    lines += [f"| `{p}` | {SOURCE_NAMES[s]} | {was} | {now} |" for s, p, was, now in changes]
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None, fetch=fetch_json) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args(argv)
    try:
        found = current(fetch)
    except QueryError as e:
        print(f"bundled-versions: {e}", file=sys.stderr)
        return 2
    if absent := missing(found):
        # A package a source did not list cannot be compared, and writing the baseline
        # without it would stop tracking it: neither mode goes on.
        print("bundled-versions: not found (renamed or removed? update the lists in "
              "scripts/bundled_versions.py): "
              + ", ".join(f"{p} ({SOURCE_NAMES[s]})" for s, p in absent), file=sys.stderr)
        return 2
    if args.write:
        BASELINE.write_text(render_baseline(found))
        print(f"wrote {BASELINE.relative_to(ROOT)} ({len(found)} packages)")
        return 0
    try:
        base = read_baseline(BASELINE.read_text())
    except (OSError, ValueError) as e:
        print(f"bundled-versions: {e}", file=sys.stderr)
        return 2
    table = report(base, found)
    if not table:
        print("No changes since the last release.")
        return 0
    print(table, end="")
    # Not 1: that is what Python exits with when the script itself fails.
    return 3


if __name__ == "__main__":
    sys.exit(main())

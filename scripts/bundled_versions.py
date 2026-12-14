#!/usr/bin/env python3
"""Track the native libraries in Balun's macOS, Windows, and Android packages that a stream reaches.

The DMG bundles Homebrew's GStreamer, FFmpeg, GLib, and GTK, the Windows ZIP and
installer bundle MSYS2's, and the APK builds them from the sources pinned in
``android/subprojects``. None gets a distribution's security updates: a fix reaches
users only when Balun is rebuilt and released. This script compares what Homebrew and
MSYS2 offer now, and the newest upstream releases as Repology reports them, with
``build-aux/packaging/bundled-versions.txt``, the versions recorded at the last release:

  scripts/bundled_versions.py --check   # print the changes (Markdown); exit 3 if any
  scripts/bundled_versions.py --write   # record the current versions (at a release)

Exit status 2: a source could not be queried or did not list every package (no report is
better than a wrong one, and the baseline is left as it was). Homebrew's versions come
from formulae.brew.sh, MSYS2's from the CLANG64 and CLANGARM64 repository databases on
repo.msys2.org (zstd: Python 3.14's, or the zstd command), and upstream's from
repology.org, one request a second as it asks. The Flatpak and the native Linux packages
use their runtime's or distribution's libraries and are not tracked.

This is a version-drift alert, not H1.4's advisory response: it does not decide whether
a change fixes anything Balun reaches.
"""

from __future__ import annotations

import argparse
import io
import json
import shutil
import subprocess
import sys
import tarfile
import time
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
MSYS2 = [  # base names; CLANG64 and CLANGARM64 must both carry them
    "gstreamer", "gst-plugins-base", "gst-plugins-good", "gst-plugins-bad",
    "gst-plugins-rs", "gst-libav", "ffmpeg", "dav1d", "libvpx", "opus", "faad2",
    "mpg123", "libde265", "openh264", "fdk-aac",
    "glib2", "gtk4", "pango", "harfbuzz", "freetype",
]
ANDROID = [  # Repology project names; GStreamer's plugin sets and gst-libav release with it
    "gstreamer", "ffmpeg", "glib", "gtk", "pango", "harfbuzz", "freetype",
]
SOURCES = {"android": ANDROID, "homebrew": HOMEBREW, "msys2": MSYS2}
SOURCE_NAMES = {"android": "Upstream (Android)", "homebrew": "Homebrew (macOS)",
                "msys2": "MSYS2 (Windows)"}
# The two Windows builds' repositories and their package-name prefixes. Each is read on
# its own: packages.msys2.org's search reports the newest version in any repository.
MSYS2_REPOSITORIES = {"clang64": "mingw-w64-clang-x86_64-", "clangarm64": "mingw-w64-clang-aarch64-"}
MAX_DATABASE = 64 * 1024**2
ZSTD_MAGIC = b"\x28\xb5\x2f\xfd"


class QueryError(Exception):
    """A source could not be queried."""


def fetch_bytes(url: str, limit: int = MAX_DATABASE) -> bytes:
    headers = {"User-Agent": "balun-bundled-versions"}
    try:
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as r:
            data = r.read(limit + 1)
    except OSError as e:
        raise QueryError(f"{url}: {e}") from e
    if len(data) > limit:
        raise QueryError(f"{url}: larger than {limit} bytes")
    return data


def fetch_json(url: str):
    try:
        return json.loads(fetch_bytes(url))
    except ValueError as e:
        raise QueryError(f"{url}: {e}") from e


def decompress(data: bytes) -> bytes:
    """Undo a pacman database's zstd compression; tarfile reads gzip and xz itself."""
    if not data.startswith(ZSTD_MAGIC):
        return data
    try:
        from compression import zstd  # Python 3.14+
    except ImportError:
        command = shutil.which("zstd")
        if command is None:
            raise QueryError("MSYS2: the repository database is zstd-compressed; "
                             "install zstd or use Python 3.14+") from None
        out = subprocess.run([command, "-dc"], input=data, capture_output=True, check=False)
        if out.returncode:
            raise QueryError(f"MSYS2: zstd failed: {out.stderr.decode(errors='replace')[:200]}")
        return out.stdout
    try:
        return zstd.decompress(data)
    except zstd.ZstdError as e:
        raise QueryError(f"MSYS2: {e}") from e


def database_versions(names, prefix: str) -> dict[str, str]:
    """{package: pkgver-pkgrel} from a pacman database's member names."""
    versions = {}
    for member in names:
        entry = member.split("/", 1)[0]
        if entry.startswith(prefix):
            parts = entry[len(prefix):].rsplit("-", 2)
            if len(parts) == 3 and all(parts):
                versions[parts[0]] = f"{parts[1]}-{parts[2]}"
    return versions


def repository_versions(repository: str, fetch=fetch_bytes) -> dict[str, str]:
    raw = decompress(fetch(f"https://repo.msys2.org/mingw/{repository}/{repository}.db"))
    try:
        with tarfile.open(fileobj=io.BytesIO(raw), mode="r:*") as database:
            names = database.getnames()
    except (tarfile.TarError, EOFError) as e:
        raise QueryError(f"MSYS2: unreadable {repository} database: {e}") from e
    return database_versions(names, MSYS2_REPOSITORIES[repository])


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


def msys2_versions(read=repository_versions) -> dict[str, str]:
    """One version per package, or both when the two architectures differ."""
    offered = {repository: read(repository) for repository in MSYS2_REPOSITORIES}
    versions = {}
    for name in MSYS2:
        found = [offered[repository].get(name) for repository in MSYS2_REPOSITORIES]
        if None in found:
            continue
        versions[name] = found[0] if len(set(found)) == 1 else ", ".join(
            f"{version} ({repository.upper()})" for repository, version in zip(MSYS2_REPOSITORIES, found))
    return versions


def release_key(version: str) -> tuple[int, ...]:
    return tuple(int(part) if part.isdigit() else -1 for part in version.split("."))


def upstream_versions(fetch=fetch_json, pause=time.sleep) -> dict[str, str]:
    """The newest release of each Android library, from Repology's "newest" packages.

    Packagers spell one release differently (9.1 and 9.1.0), so trailing zero parts go.
    """
    versions = {}
    for number, name in enumerate(ANDROID):
        if number:
            pause(1)
        packages = fetch(f"https://repology.org/api/v1/project/{urllib.parse.quote(name)}")
        if not isinstance(packages, list):
            raise QueryError(f"Repology: unexpected answer for {name}")
        newest = {p["version"] for p in packages if isinstance(p, dict)
                  and p.get("status") == "newest" and isinstance(p.get("version"), str)}
        if newest:
            version = max(newest, key=release_key).split(".")
            while len(version) > 1 and version[-1] == "0":
                version.pop()
            versions[name] = ".".join(version)
    return versions


def current(fetch=fetch_json, read=repository_versions,
            pause=time.sleep) -> dict[tuple[str, str], str]:
    """{(source, package): version} for every source."""
    found = {("android", p): v for p, v in upstream_versions(fetch, pause).items()}
    found.update({("homebrew", p): v for p, v in homebrew_versions(fetch).items()})
    found.update({("msys2", p): v for p, v in msys2_versions(read).items()})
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
        "# The native libraries a stream reaches in Balun's macOS, Windows, and Android",
        "# packages, as their sources offered them at the last release (for Android, the",
        "# newest upstream release): scripts/bundled_versions.py --write records them, and",
        "# the daily Bundled libraries workflow (--check) opens an issue when they move.",
        "# Source<TAB>package<TAB>version.",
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


def main(argv: list[str] | None = None, fetch=fetch_json, read=repository_versions,
         pause=time.sleep) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args(argv)
    try:
        found = current(fetch, read, pause)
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

#!/usr/bin/env python3
"""Deterministic tests for the bundled native library version check."""

from __future__ import annotations

import io
import sys
import unittest
import urllib.parse
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import mock

SCRIPT_DIRECTORY = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPT_DIRECTORY))

import bundled_versions  # noqa: E402

BASELINE_TEXT = bundled_versions.BASELINE.read_text()


class FakeSources:
    """formulae.brew.sh and packages.msys2.org answers built from a version table."""

    def __init__(self, versions, *, revisions=None, repos=("clang64", "clangarm64"),
                 unlisted=()):
        self.versions = dict(versions)
        self.revisions = revisions or {}
        self.repos = list(repos)
        self.unlisted = set(unlisted)

    def __call__(self, url):
        if url.startswith("https://formulae.brew.sh/api/formula/"):
            name = urllib.parse.unquote(url.rsplit("/", 1)[1].removesuffix(".json"))
            return {"name": name,
                    "versions": {"stable": self.versions[("homebrew", name)]},
                    "revision": self.revisions.get(name, 0)}
        query = urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)["query"][0]
        name = query.removeprefix("mingw-w64-")
        if ("msys2", name) in self.unlisted:
            return {"results": {"exact": None, "other": []}}
        return {"results": {"exact": {"name": query, "repos": self.repos,
                                      "version": self.versions[("msys2", name)]}}}


def recorded():
    return bundled_versions.read_baseline(BASELINE_TEXT)


def run(argv, fetch):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        status = bundled_versions.main(argv, fetch)
    return status, out.getvalue(), err.getvalue()


class BaselineTest(unittest.TestCase):
    def test_checked_in_baseline_lists_exactly_the_tracked_packages(self):
        expected = {(s, p) for s, packages in bundled_versions.SOURCES.items() for p in packages}
        self.assertEqual(set(recorded()), expected)

    def test_checked_in_baseline_is_in_write_format(self):
        self.assertEqual(bundled_versions.render_baseline(recorded()), BASELINE_TEXT)

    def test_malformed_and_duplicate_rows_are_rejected(self):
        for text in ("homebrew\tglib\n", "debian\tglib\t1\n",
                     "homebrew\tglib\t1\nhomebrew\tglib\t2\n"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                bundled_versions.read_baseline(text)


class CheckTest(unittest.TestCase):
    def test_unchanged_versions_report_nothing(self):
        versions = recorded()
        revisions = {}
        for (source, package), version in list(versions.items()):
            if source == "homebrew" and "_" in version:
                versions[(source, package)], revision = version.rsplit("_", 1)
                revisions[package] = int(revision)
        status, out, _ = run(["--check"], FakeSources(versions, revisions=revisions))
        self.assertEqual((status, out), (0, "No changes since the last release.\n"))

    def test_a_moved_library_is_one_table_row(self):
        found = dict(recorded())
        found[("msys2", "ffmpeg")] = "99.0-1"
        table = bundled_versions.report(recorded(), found)
        rows = [line for line in table.splitlines() if line.startswith("| `")]
        self.assertEqual(rows, ["| `ffmpeg` | MSYS2 (Windows) | "
                                f"{recorded()[('msys2', 'ffmpeg')]} | 99.0-1 |"])

    def test_a_homebrew_revision_is_part_of_the_version(self):
        versions = {("homebrew", p): "1.0" for p in bundled_versions.HOMEBREW}
        found = bundled_versions.homebrew_versions(FakeSources(versions, revisions={"ffmpeg": 2}))
        self.assertEqual(found["ffmpeg"], "1.0_2")
        self.assertEqual(found["glib"], "1.0")

    def test_an_msys2_package_missing_from_one_architecture_is_not_found(self):
        versions = {("msys2", p): "1.0-1" for p in bundled_versions.MSYS2}
        self.assertEqual(bundled_versions.msys2_versions(FakeSources(versions, repos=["clang64"])), {})

    def test_an_unlisted_package_stops_both_modes_without_writing(self):
        fetch = FakeSources(recorded(), unlisted={("msys2", "gst-libav")})
        with TemporaryDirectory() as directory:
            baseline = Path(directory) / "bundled-versions.txt"
            with mock.patch.object(bundled_versions, "BASELINE", baseline):
                for mode in ("--check", "--write"):
                    with self.subTest(mode=mode):
                        status, out, err = run([mode], fetch)
                        self.assertEqual((status, out), (2, ""))
                        self.assertIn("gst-libav (MSYS2 (Windows))", err)
            self.assertFalse(baseline.exists())

    def test_an_unreachable_source_exits_2(self):
        def fail(url):
            raise bundled_versions.QueryError(f"{url}: timed out")

        status, out, err = run(["--check"], fail)
        self.assertEqual((status, out), (2, ""))
        self.assertIn("timed out", err)


if __name__ == "__main__":
    unittest.main()

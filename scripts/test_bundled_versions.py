#!/usr/bin/env python3
"""Deterministic tests for the bundled native library version check."""

from __future__ import annotations

import io
import subprocess
import sys
import tarfile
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
REPOSITORIES = tuple(bundled_versions.MSYS2_REPOSITORIES)


class FakeSources:
    """formulae.brew.sh and Repology answers and MSYS2 repository contents from a version table."""

    def __init__(self, versions, *, revisions=None, repositories=None):
        self.versions = dict(versions)
        self.revisions = revisions or {}
        # {repository: {package: version}} overrides; every repository mirrors the table.
        self.repositories = repositories or {}

    def fetch(self, url):
        name = urllib.parse.unquote(url.rsplit("/", 1)[1].removesuffix(".json"))
        if url.startswith("https://repology.org/"):
            if ("android", name) not in self.versions:
                return []
            return [{"repo": "one", "version": self.versions[("android", name)], "status": "newest"},
                    {"repo": "two", "version": "0.1", "status": "outdated"}]
        return {"name": name,
                "versions": {"stable": self.versions[("homebrew", name)]},
                "revision": self.revisions.get(name, 0)}

    def read(self, repository):
        if repository in self.repositories:
            return dict(self.repositories[repository])
        return {p: v for (s, p), v in self.versions.items() if s == "msys2"}


def recorded():
    return bundled_versions.read_baseline(BASELINE_TEXT)


def unchanged_sources():
    versions, revisions = recorded(), {}
    for (source, package), version in list(versions.items()):
        if source == "homebrew" and "_" in version:
            versions[(source, package)], revision = version.rsplit("_", 1)
            revisions[package] = int(revision)
    return FakeSources(versions, revisions=revisions)


def run(argv, sources):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        status = bundled_versions.main(argv, sources.fetch, sources.read, lambda seconds: None)
    return status, out.getvalue(), err.getvalue()


def database(names):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        for name in names:
            info = tarfile.TarInfo(f"{name}/desc")
            info.size = 0
            archive.addfile(info, io.BytesIO())
    return buffer.getvalue()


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


class SourceTest(unittest.TestCase):
    def test_upstream_is_the_newest_release_without_trailing_zero_parts(self):
        answers = {"ffmpeg": [{"version": "9.1.0", "status": "newest"},
                              {"version": "9.1", "status": "newest"},
                              {"version": "9.0.3", "status": "legacy"},
                              {"version": "9.2-dev", "status": "devel"}],
                   "gstreamer": [{"version": "1.28.10", "status": "newest"},
                                 {"version": "1.28.9", "status": "newest"}],
                   "glib": [{"version": "2.90.2", "status": "outdated"}]}
        pauses = []
        found = bundled_versions.upstream_versions(
            lambda url: answers.get(url.rsplit("/", 1)[1], []), pauses.append)
        self.assertEqual(found, {"ffmpeg": "9.1", "gstreamer": "1.28.10"})
        # Repology asks for one request a second.
        self.assertEqual(pauses, [1] * (len(bundled_versions.ANDROID) - 1))

    def test_an_unexpected_repology_answer_is_a_query_error(self):
        with self.assertRaises(bundled_versions.QueryError):
            bundled_versions.upstream_versions(lambda url: {"error": "busy"}, lambda seconds: None)

    def test_a_homebrew_revision_is_part_of_the_version(self):
        versions = {("homebrew", p): "1.0" for p in bundled_versions.HOMEBREW}
        found = bundled_versions.homebrew_versions(FakeSources(versions, revisions={"ffmpeg": 2}).fetch)
        self.assertEqual(found["ffmpeg"], "1.0_2")
        self.assertEqual(found["glib"], "1.0")

    def test_database_names_split_at_the_last_two_hyphens(self):
        prefix = bundled_versions.MSYS2_REPOSITORIES["clang64"]
        names = [f"{prefix}gst-plugins-bad-1.28.9-2/desc", f"{prefix}gst-plugins-bad-libs-1.28.9-2/desc",
                 f"{prefix}pkgconf-1~3.0.11-2/files", "mingw-w64-clang-aarch64-ffmpeg-9.1-1/desc",
                 f"{prefix}broken/desc"]
        self.assertEqual(bundled_versions.database_versions(names, prefix),
                         {"gst-plugins-bad": "1.28.9-2", "gst-plugins-bad-libs": "1.28.9-2",
                          "pkgconf": "1~3.0.11-2"})

    def test_a_repository_database_is_read_by_member_name(self):
        prefix = bundled_versions.MSYS2_REPOSITORIES["clangarm64"]
        data = database([f"{prefix}ffmpeg-9.1-1", f"{prefix}glib2-2.90.2-1"])
        found = bundled_versions.repository_versions("clangarm64", fetch=lambda url: data)
        self.assertEqual(found, {"ffmpeg": "9.1-1", "glib2": "2.90.2-1"})

    def test_a_zstd_database_without_a_decoder_is_a_query_error(self):
        with mock.patch.dict(sys.modules, {"compression": None}), \
                mock.patch.object(bundled_versions.shutil, "which", return_value=None), \
                self.assertRaises(bundled_versions.QueryError):
            bundled_versions.decompress(bundled_versions.ZSTD_MAGIC + b"\0")

    @unittest.skipUnless(bundled_versions.shutil.which("zstd"), "needs the zstd command")
    def test_a_zstd_database_decodes_with_the_zstd_command(self):
        data = database(["mingw-w64-clang-x86_64-ffmpeg-9.1-1"])
        compressed = subprocess.run(["zstd", "-q", "-c"], input=data, capture_output=True, check=True).stdout
        with mock.patch.dict(sys.modules, {"compression": None}):
            self.assertEqual(bundled_versions.decompress(compressed), data)

    def test_architectures_at_different_versions_record_both(self):
        sources = FakeSources(recorded(), repositories={
            "clangarm64": {**FakeSources(recorded()).read("clangarm64"), "ffmpeg": "9.0-1"}})
        found = bundled_versions.msys2_versions(sources.read)
        self.assertEqual(found["ffmpeg"], f"{recorded()[('msys2', 'ffmpeg')]} (CLANG64), 9.0-1 (CLANGARM64)")

    def test_a_package_missing_from_one_architecture_is_not_found(self):
        everything = FakeSources(recorded()).read("clang64")
        sources = FakeSources(recorded(), repositories={
            REPOSITORIES[1]: {p: v for p, v in everything.items() if p != "gst-libav"}})
        self.assertNotIn("gst-libav", bundled_versions.msys2_versions(sources.read))


class CheckTest(unittest.TestCase):
    def test_unchanged_versions_report_nothing(self):
        status, out, _ = run(["--check"], unchanged_sources())
        self.assertEqual((status, out), (0, "No changes since the last release.\n"))

    def test_a_change_in_one_architecture_is_reported(self):
        sources = unchanged_sources()
        sources.repositories = {"clangarm64": {**sources.read("clangarm64"), "ffmpeg": "99.0-1"}}
        status, out, _ = run(["--check"], sources)
        rows = [line for line in out.splitlines() if line.startswith("| `")]
        self.assertEqual(status, 3)
        self.assertEqual(rows, [f"| `ffmpeg` | MSYS2 (Windows) | {recorded()[('msys2', 'ffmpeg')]} | "
                                f"{recorded()[('msys2', 'ffmpeg')]} (CLANG64), 99.0-1 (CLANGARM64) |"])

    def test_a_new_upstream_release_is_reported_for_android(self):
        sources = unchanged_sources()
        sources.versions[("android", "pango")] = "99.1"
        status, out, _ = run(["--check"], sources)
        rows = [line for line in out.splitlines() if line.startswith("| `")]
        self.assertEqual(status, 3)
        recorded_pango = recorded()[("android", "pango")]
        self.assertEqual(rows, [f"| `pango` | Upstream (Android) | {recorded_pango} | 99.1 |"])

    def test_an_android_library_without_a_newest_release_stops_the_check(self):
        sources = unchanged_sources()
        del sources.versions[("android", "gtk")]
        status, out, err = run(["--check"], sources)
        self.assertEqual((status, out), (2, ""))
        self.assertIn("gtk (Upstream (Android))", err)

    def test_an_unlisted_package_stops_both_modes_without_writing(self):
        sources = unchanged_sources()
        sources.repositories = {"clang64": {p: v for p, v in sources.read("clang64").items()
                                            if p != "gst-libav"}}
        with TemporaryDirectory() as directory:
            baseline = Path(directory) / "bundled-versions.txt"
            with mock.patch.object(bundled_versions, "BASELINE", baseline):
                for mode in ("--check", "--write"):
                    with self.subTest(mode=mode):
                        status, out, err = run([mode], sources)
                        self.assertEqual((status, out), (2, ""))
                        self.assertIn("gst-libav (MSYS2 (Windows))", err)
            self.assertFalse(baseline.exists())

    def test_an_unreachable_source_exits_2(self):
        sources = unchanged_sources()

        def fail(repository):
            raise bundled_versions.QueryError(f"{repository}: timed out")

        sources.read = fail
        status, out, err = run(["--check"], sources)
        self.assertEqual((status, out), (2, ""))
        self.assertIn("timed out", err)


if __name__ == "__main__":
    unittest.main()

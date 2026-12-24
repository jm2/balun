#!/usr/bin/env python3
"""Rejection paths of check_workflow_pins.py, the repository's workflows, and Android signing."""

import os
from pathlib import Path
import re
import subprocess
import tempfile
import textwrap
import unittest

import yaml

import check_workflow_pins as policy

ROOT = Path(__file__).resolve().parent.parent
SHA = "3d3c42e5aac5ba805825da76410c181273ba90b1"


def workflow(*steps, job=None):
    """A one-job workflow running STEPS, or calling JOB's reusable workflow instead."""
    body = {"uses": job} if job else {"runs-on": "ubuntu-24.04", "steps": list(steps)}
    return {"on": "push", "jobs": {"build": body}}


def checkout(**settings):
    return {"uses": f"actions/checkout@{SHA}", "with": settings}


def run_script(text, name):
    """The shell script of the step called NAME, without its indentation."""
    lines = text.splitlines()
    start = next(i for i, line in enumerate(lines) if line.strip() == f"- name: {name}")
    run = next(i for i in range(start, len(lines)) if lines[i].strip() == "run: |")
    indent = len(lines[run]) - len(lines[run].lstrip())
    script = []
    for line in lines[run + 1:]:
        if line.strip() and len(line) - len(line.lstrip()) <= indent:
            break
        script.append(line)
    return textwrap.dedent("\n".join(script))


class WorkflowPinsTests(unittest.TestCase):
    def assert_refused(self, parsed, reason):
        found = policy.problems("w.yml", parsed)
        self.assertTrue(any(reason in line for line in found), found)

    def test_pinned_actions_and_checkouts_without_tokens_pass(self):
        parsed = workflow(checkout(**{"persist-credentials": False}),
                          {"uses": f"actions/upload-artifact@{SHA}"},
                          {"uses": "./.github/actions/local"},
                          {"run": "true"})
        self.assertEqual(policy.problems("w.yml", parsed), [])
        self.assertEqual(policy.problems("w.yml", workflow(job="./.github/workflows/a.yml")), [])
        self.assertEqual(policy.problems("w.yml", workflow(job=f"o/r/.github/workflows/a.yml@{SHA}")),
                         [])

    def test_unpinned_actions_are_refused(self):
        for uses in ("actions/upload-artifact@v7", f"actions/upload-artifact@{SHA[:12]}",
                     f"actions/upload-artifact@{SHA.upper()}", "actions/upload-artifact",
                     f"docker://alpine@sha256:{'1' * 64}"):
            with self.subTest(uses=uses):
                self.assert_refused(workflow({"uses": uses}), "not pinned to a full commit")
        self.assert_refused(workflow(job="o/r/.github/workflows/a.yml@main"),
                            "not pinned to a full commit")

    def test_a_checkout_must_drop_its_token(self):
        for settings in ({}, {"persist-credentials": True}, {"persist-credentials": "false"},
                         {"fetch-depth": 0}):
            with self.subTest(settings=settings):
                self.assert_refused(workflow(checkout(**settings)), "persist-credentials: false")
        self.assert_refused(workflow({"uses": f"actions/checkout@{SHA}"}),
                            "persist-credentials: false")

    def test_checkout_is_recognised_in_any_case(self):
        for action in ("Actions/Checkout", "ACTIONS/CHECKOUT", "actions/Checkout"):
            with self.subTest(action=action):
                self.assert_refused(workflow({"uses": f"{action}@{SHA}"}),
                                    "persist-credentials: false")
                self.assertEqual(policy.problems("w.yml", workflow(
                    {"uses": f"{action}@{SHA}", "with": {"persist-credentials": False}})), [])

    def test_malformed_workflows_are_refused(self):
        for parsed in (None, [], {"on": "push"}, {"jobs": {}}):
            with self.subTest(parsed=parsed):
                self.assert_refused(parsed, "no jobs")
        self.assert_refused({"jobs": {"build": "x"}}, "not a mapping")
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            found, count = policy.check(directory)
            self.assertEqual((count, len(found)), (0, 1))
            (directory / "a.yml").write_text("jobs: [\n", encoding="utf-8")
            found, count = policy.check(directory)
            self.assertEqual(count, 1)
            self.assertIn("not YAML", found[0])

    def test_the_repository_workflows_pass(self):
        found, count = policy.check()
        self.assertEqual(found, [])
        self.assertGreater(count, 0)


class AndroidSigningTest(unittest.TestCase):
    """release.yml's "Replace the throwaway signature", with a stand-in for apksigner."""

    OURS, OTHER = "4f" * 32, "c6" * 32
    # What `apksigner verify --print-certs` writes, from build-tools 36 and 37.
    OLD = (
        "Signer #1 certificate DN: CN=Balun\n"
        "Signer #1 certificate SHA-256 digest: {}\n"
        "Signer #1 certificate SHA-1 digest: 00\n"
    )
    NEW = (
        "V3.0 Signer: certificate DN: CN=Balun\n"
        "V3.0 Signer: certificate SHA-256 digest: {}\n"
        "V3.0 Signer: certificate SHA-1 digest: 00\n"
    )

    def build_tools_version(self):
        parsed = yaml.safe_load((ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8"))
        return str(parsed["jobs"]["android-sign"]["env"]["BUILD_TOOLS"])

    def sign(self, certs, pin=OURS, verifies=True, keystore="a2V5", password="stand-in"):
        """Run the release signing step with a stub apksigner printing CERTS."""
        version = self.build_tools_version()
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            tools = tmp / f"sdk/build-tools/{version}"
            tools.mkdir(parents=True)
            (tmp / "balun-android-debug.apk").write_text("", encoding="utf-8")
            (tmp / "certs").write_text(certs, encoding="utf-8")
            (tools / "apksigner").write_text(
                '#!/bin/sh\n'
                'if [ "$1" = sign ]; then\n'
                '  : > "$RUNNER_TEMP/signed"\n'
                '  : > balun-android.apk\n'
                '  exit 0\n'
                'fi\n'
                f'cat "$RUNNER_TEMP/certs"; exit {0 if verifies else 1}\n',
                encoding="utf-8",
            )
            (tools / "apksigner").chmod(0o755)
            summary = tmp / "summary"
            env = {
                "PATH": os.environ["PATH"],
                "ANDROID_HOME": str(tmp / "sdk"),
                "BUILD_TOOLS": version,
                "RUNNER_TEMP": str(tmp),
                "GITHUB_STEP_SUMMARY": str(summary),
                "CERTIFICATE_SHA256": pin,
                "ANDROID_KEYSTORE": keystore,
                "ANDROID_KEYSTORE_PASSWORD": password,
            }
            text = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
            done = subprocess.run(
                ["bash", "-e", "-c", run_script(text, "Replace the throwaway signature")],
                cwd=tmp,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertFalse((tmp / "android.keystore").exists(), "the keystore was left behind")
            summary_text = summary.read_text(encoding="utf-8") if summary.exists() else ""
            return done, (tmp / "signed").exists(), summary_text

    def test_build_tools_version_matches_android_build_script(self):
        script = (ROOT / "android/build.sh").read_text(encoding="utf-8")
        match = re.search(r"^build_tools=([0-9]+\.[0-9]+\.[0-9]+)$", script, re.M)
        self.assertIsNotNone(match, "android/build.sh must declare build_tools")
        self.assertEqual(self.build_tools_version(), match.group(1))

    def test_a_release_accepts_build_tools_36_and_37_with_pinned_certificate(self):
        colons = ":".join(["4F"] * 32)  # as keytool prints it
        for form in (self.OLD, self.NEW):
            for pin in (self.OURS, colons):
                with self.subTest(form=form.splitlines()[0], pin=pin[:5]):
                    done, signed, summary = self.sign(form.format(self.OURS), pin=pin)
                    self.assertEqual((done.returncode, signed), (0, True), done.stderr)
                    self.assertIn(self.OURS, summary)

    def test_a_release_refuses_a_wrong_certificate(self):
        for form in (self.OLD, self.NEW):
            with self.subTest(form=form.splitlines()[0]):
                done, _, _ = self.sign(form.format(self.OTHER))
                self.assertEqual(done.returncode, 1)
                self.assertIn("isn't signed with only CERTIFICATE_SHA256", done.stderr)

    def test_a_release_refuses_multiple_unparseable_or_failing_verify(self):
        for certs in (
            self.NEW.format(self.OURS) + self.OLD.format(self.OTHER),
            self.NEW.format(self.OURS) + f"New kind: certificate SHA-256 digest: {self.OTHER}\n",
            "nothing it can read\n",
            "",
        ):
            with self.subTest(certs=certs[:40]):
                done, _, _ = self.sign(certs)
                self.assertEqual(done.returncode, 1, certs)
        done, _, _ = self.sign(self.NEW.format(self.OURS), verifies=False)
        self.assertNotEqual(done.returncode, 0)

    def test_a_release_refuses_missing_secrets(self):
        for keystore, password in (("", "stand-in"), ("a2V5", "")):
            with self.subTest(keystore=bool(keystore), password=bool(password)):
                done, signed, _ = self.sign(
                    self.NEW.format(self.OURS), keystore=keystore, password=password
                )
                self.assertEqual((done.returncode, signed), (1, False))


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
"""Rejection paths of check_workflow_pins.py, the repository's own workflows and local actions,
and release.yml's Android signing step with a stand-in for apksigner."""

import os
from pathlib import Path
import subprocess  # nosec B404 -- checked-in workflow step run on local fixtures
import tempfile
import textwrap
import unittest

import check_workflow_pins as policy

ROOT = Path(__file__).resolve().parent.parent
SHA = "3d3c42e5aac5ba805825da76410c181273ba90b1"


def workflow(*steps, job=None):
    """A one-job workflow running STEPS, or calling JOB's reusable workflow instead."""
    body = {"uses": job} if job else {"runs-on": "ubuntu-24.04", "steps": list(steps)}
    return {"on": "push", "jobs": {"build": body}}


def checkout(**settings):
    return {"uses": f"actions/checkout@{SHA}", "with": settings}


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

    def test_the_repository_local_actions_pass(self):
        found, count = policy.check_actions()
        self.assertEqual(found, [])
        self.assertGreater(count, 0)


def composite(*steps):
    """A local composite action running STEPS."""
    return {"name": "a", "runs": {"using": "composite", "steps": list(steps)}}


class LocalActionPinsTests(unittest.TestCase):
    def assert_refused(self, parsed, reason):
        found = policy.action_problems("a/action.yml", parsed)
        self.assertTrue(any(reason in line for line in found), found)

    def test_pinned_composite_steps_pass(self):
        parsed = composite(checkout(**{"persist-credentials": False}),
                           {"uses": f"msys2/setup-msys2@{SHA}", "with": {"update": True}},
                           {"uses": "./.github/actions/other"},
                           {"run": "true", "shell": "bash"})
        self.assertEqual(policy.action_problems("a/action.yml", parsed), [])

    def test_a_composite_step_must_be_pinned_and_drop_its_token(self):
        for uses in ("msys2/setup-msys2@v2", f"msys2/setup-msys2@{SHA[:12]}",
                     f"docker://alpine@sha256:{'1' * 64}"):
            with self.subTest(uses=uses):
                self.assert_refused(composite({"uses": uses}), "not pinned to a full commit")
        self.assert_refused(composite(checkout()), "persist-credentials: false")

    def test_only_composite_actions_are_allowed(self):
        for runs in ({"using": "node24", "main": "index.js"},
                     {"using": "docker", "image": "docker://alpine:latest"}, None):
            with self.subTest(runs=runs):
                self.assert_refused({"name": "a", "runs": runs}, "not a composite action")
        for parsed in (None, [], {"name": "a"}):
            with self.subTest(parsed=parsed):
                self.assert_refused(parsed, "not a composite action")
        for steps in (None, [], "run: true"):
            with self.subTest(steps=steps):
                self.assert_refused({"runs": {"using": "composite", "steps": steps}}, "no steps")

    def test_every_local_action_file_is_read(self):
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            self.assertEqual(policy.check_actions(directory), ([], 0))
            for name, text in (("good/action.yml", f"runs:\n  using: composite\n  steps:\n"
                                                   f"    - uses: o/r@{SHA}\n"),
                               ("bad/action.yaml", "runs:\n  using: composite\n  steps:\n"
                                                   "    - uses: o/r@main\n"),
                               ("broken/action.yml", "runs: [\n")):
                (directory / name).parent.mkdir(parents=True)
                (directory / name).write_text(text, encoding="utf-8")
            found, count = policy.check_actions(directory)
            self.assertEqual(count, 3)
            self.assertEqual(len(found), 2, found)
            for start in ("bad/action.yaml: step 1: o/r@main", "broken/action.yml: not YAML"):
                self.assertTrue(any(line.startswith(start) for line in found), found)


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


class AndroidSigningTest(unittest.TestCase):
    """release.yml's 'Replace the throwaway signature', with a stand-in for apksigner."""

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

    def sign(self, certs, pin=OURS, verifies=True):
        """Run the step with an apksigner that prints CERTS: the step's result and
        whether the package was signed."""
        with tempfile.TemporaryDirectory() as scratch:
            tmp = Path(scratch)
            tools = tmp / "sdk/build-tools/37.0.0"
            tools.mkdir(parents=True)
            (tmp / "balun-android-debug.apk").write_bytes(b"apk")
            (tmp / "certs").write_text(certs, encoding="utf-8")
            apksigner = tools / "apksigner"
            apksigner.write_text(
                '#!/bin/sh\n'
                'if [ "$1" = sign ]; then\n'
                '  : > "$RUNNER_TEMP/signed"\n'
                '  : > balun-android.apk\n'
                '  exit 0\n'
                'fi\n'
                f'cat "$RUNNER_TEMP/certs"; exit {0 if verifies else 1}\n',
                encoding="utf-8",
            )
            apksigner.chmod(0o755)
            summary = tmp / "summary"
            env = {
                "PATH": os.environ["PATH"],
                "ANDROID_HOME": str(tmp / "sdk"),
                "RUNNER_TEMP": str(tmp),
                "GITHUB_STEP_SUMMARY": str(summary),
                "CERTIFICATE_SHA256": pin,
                "ANDROID_KEYSTORE": "a2V5",
                "ANDROID_KEYSTORE_PASSWORD": "stand-in",
            }
            text = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
            done = subprocess.run(  # nosec B603 -- checked-in workflow step on local fixtures
                ["bash", "-e", "-c", run_script(text, "Replace the throwaway signature")],
                cwd=tmp,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertFalse((tmp / "android.keystore").exists(), "the key was left behind")
            return done, (tmp / "signed").exists()

    def test_a_release_needs_the_pinned_certificate(self):
        colons = ":".join(["4F"] * 32)  # as keytool writes it
        for form in (self.OLD, self.NEW):
            for pin in (self.OURS, colons):
                done, signed = self.sign(form.format(self.OURS), pin=pin)
                self.assertEqual((done.returncode, signed), (0, True), done.stderr)
            done, _ = self.sign(form.format(self.OTHER))
            self.assertEqual(done.returncode, 1)
            self.assertIn("isn't signed with only CERTIFICATE_SHA256", done.stderr)

    def test_a_release_refuses_a_second_or_unreadable_certificate(self):
        for certs in (
            self.NEW.format(self.OURS) + self.OLD.format(self.OTHER),
            self.NEW.format(self.OURS) + f"New kind: certificate SHA-256 digest: {self.OTHER}\n",
            "nothing it can read\n",
            "",
        ):
            self.assertEqual(self.sign(certs)[0].returncode, 1, certs)
        self.assertNotEqual(self.sign(self.NEW.format(self.OURS), verifies=False)[0].returncode, 0)


if __name__ == "__main__":
    unittest.main()

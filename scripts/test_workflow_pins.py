#!/usr/bin/env python3
"""Rejection paths of check_workflow_pins.py, and the repository's own workflows."""

from pathlib import Path
import tempfile
import unittest

import check_workflow_pins as policy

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


if __name__ == "__main__":
    unittest.main()

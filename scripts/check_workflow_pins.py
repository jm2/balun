#!/usr/bin/env python3
"""Every action a workflow or a local action runs is pinned to a full commit, and every
checkout drops its token."""

import re
import sys
from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parent.parent / ".github" / "workflows"
# Local actions (uses: ./.github/actions/NAME) are reviewed with the workflows that call them;
# only composite ones, whose steps this checks like a job's, are allowed.
ACTIONS = WORKFLOWS.parent / "actions"
PINNED = re.compile(r"^[\w.-]+/[\w./-]+@[0-9a-f]{40}$")
# GitHub matches owner and repository names in any case.
CHECKOUT = "actions/checkout@"


def problems(name, workflow):
    """The rule breaks in one parsed workflow, one line each."""
    jobs = workflow.get("jobs") if isinstance(workflow, dict) else None
    if not isinstance(jobs, dict) or not jobs:
        return [f"{name}: no jobs"]
    found = []
    for job_id, job in jobs.items():
        where = f"{name}: {job_id}"
        if not isinstance(job, dict):
            found.append(f"{where}: not a mapping")
            continue
        # A reusable workflow: this repository's own is reviewed with it.
        uses = job.get("uses")
        if uses is not None and not str(uses).startswith("./") and not PINNED.match(str(uses)):
            found.append(f"{where}: {uses} is not pinned to a full commit")
        found.extend(step_problems(where, job.get("steps") or []))
    return found


def step_problems(where, steps):
    """The rule breaks in the steps of one job or composite action."""
    found = []
    for number, step in enumerate(steps, 1):
        uses = step.get("uses") if isinstance(step, dict) else None
        if uses is None:
            continue
        uses = str(uses)
        if not uses.startswith("./") and not PINNED.match(uses):
            found.append(f"{where}: step {number}: {uses} is not pinned to a full commit")
        # Only YAML's false: a quoted "false" or a missing key keeps the token in .git/config.
        settings = step.get("with") or {}
        checkout = uses.lower().startswith(CHECKOUT)
        if checkout and settings.get("persist-credentials") is not False:
            found.append(f"{where}: step {number}: checkout without persist-credentials: false")
    return found


def action_problems(name, action):
    """The rule breaks in one parsed local action, one line each."""
    runs = action.get("runs") if isinstance(action, dict) else None
    if not isinstance(runs, dict) or runs.get("using") != "composite":
        return [f"{name}: not a composite action"]
    steps = runs.get("steps")
    if not isinstance(steps, list) or not steps:
        return [f"{name}: no steps"]
    return step_problems(name, steps)


def check(directory=WORKFLOWS):
    """The rule breaks in every workflow file of DIRECTORY, and how many files were read."""
    paths = sorted([*directory.glob("*.yml"), *directory.glob("*.yaml")])
    found = []
    for path in paths:
        try:
            workflow = yaml.safe_load(path.read_text(encoding="utf-8"))
        except yaml.YAMLError as error:
            found.append(f"{path.name}: not YAML: {error}")
            continue
        found.extend(problems(path.name, workflow))
    if not paths:
        found.append(f"{directory}: no workflows")
    return found, len(paths)


def check_actions(directory=ACTIONS):
    """The rule breaks in every local action of DIRECTORY, and how many were read."""
    paths = sorted([*directory.glob("**/action.yml"), *directory.glob("**/action.yaml")])
    found = []
    for path in paths:
        name = path.relative_to(directory).as_posix()
        try:
            action = yaml.safe_load(path.read_text(encoding="utf-8"))
        except yaml.YAMLError as error:
            found.append(f"{name}: not YAML: {error}")
            continue
        found.extend(action_problems(name, action))
    return found, len(paths)


def main():
    found, count = check()
    action_found, action_count = check_actions()
    found.extend(action_found)
    for line in found:
        print(line, file=sys.stderr)
    if found:
        return 1
    print(f"{count} workflows and {action_count} local actions: every action pinned to a commit, "
          "every checkout without its token")
    return 0


if __name__ == "__main__":
    sys.exit(main())

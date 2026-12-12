#!/usr/bin/env bash
# Rejection paths of scripts/release-source.sh, in a scratch repository.

set -euo pipefail

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
checker="$script_dir/release-source.sh"

fail()
{
    printf 'release-source test failed: %s\n' "$*" >&2
    exit 1
}

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
repo="$scratch/repo"

# No user or system git configuration (signing, hooks, default branch) reaches the fixture.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=Test GIT_COMMITTER_EMAIL=test@example.invalid

g()
{
    git -C "$repo" "$@"
}

git init -q -b main "$repo"
g commit -q --allow-empty -m one
first=$(g rev-parse HEAD)
g commit -q --allow-empty -m two
main=$(g rev-parse HEAD)
g update-ref refs/remotes/origin/main "$main"
g switch -q -c side "$first"
g commit -q --allow-empty -m unreviewed
side=$(g rev-parse HEAD)

g tag -a v1.0.0 -m 'Balun 1.0.0' "$main"
g tag -a v1.0.1 -m 'tag v9.9.9 is named only in this message' "$first"
g tag v1.0.2 "$main"
g tag -a v1.0.3 -m 'Balun 1.0.3' "$main"
g update-ref refs/tags/v1.0.4 "$(g rev-parse refs/tags/v1.0.3)"
g tag -a v1.0.5 -m 'Balun 1.0.5' "$side"

# check TAG REF SHA [HEAD]: run the checker with that run identity and checkout.
check()
{
    g checkout -q --detach "${4:-$3}"
    (cd "$repo" && GITHUB_REF=$2 GITHUB_SHA=$3 "$checker" "$1") 2>&1
}

accepts()
{
    local name=$1 out
    shift
    out=$(check "$@") || fail "$name: refused: $out"
}

refuses()
{
    local name=$1 reason=$2 out
    shift 2
    if out=$(check "$@"); then
        fail "$name: accepted: $out"
    fi
    case $out in
        *"$reason"*) ;;
        *) fail "$name: refused for another reason: $out" ;;
    esac
}

accepts 'tag on main' v1.0.0 refs/tags/v1.0.0 "$main"
accepts 'older commit of main, "tag" in the message' v1.0.1 refs/tags/v1.0.1 "$first"
refuses 'run from a branch' 'a release runs on its tag' v1.0.0 refs/heads/main "$main"
refuses 'run from another tag' 'a release runs on its tag' v1.0.0 refs/tags/v1.0.3 "$main"
refuses 'lightweight tag' 'must be an annotated tag' v1.0.2 refs/tags/v1.0.2 "$main"
refuses 'missing tag' 'must be an annotated tag' v2.0.0 refs/tags/v2.0.0 "$main"
refuses 'tag object of another name' 'names another tag' v1.0.4 refs/tags/v1.0.4 "$main"
refuses 'tag moved since the run began' 'does not point at' v1.0.0 refs/tags/v1.0.0 "$first"
refuses 'another commit checked out' 'the checkout is' v1.0.0 refs/tags/v1.0.0 "$main" "$first"
refuses 'commit off main' 'is not on main' v1.0.5 refs/tags/v1.0.5 "$side"
BALUN_RELEASE_MAIN_REF=refs/remotes/origin/gone \
    refuses 'no main to check against' 'fetch-depth: 0' v1.0.0 refs/tags/v1.0.0 "$main"
if (cd "$repo" && env -u GITHUB_REF -u GITHUB_SHA "$checker" v1.0.0) > /dev/null 2>&1; then
    fail 'accepted without GITHUB_REF and GITHUB_SHA'
fi

echo 'release-source tests passed'

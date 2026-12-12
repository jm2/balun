#!/usr/bin/env bash
# Release source identity (H2.1): the run is the annotated tag's own, the tag names itself and
# points at the run's commit, that commit is checked out, and it is on main. Build provenance
# records the run's ref and commit, so they must be the tag and what is built. Run it in a
# checkout with the whole history (fetch-depth: 0) and GITHUB_REF and GITHUB_SHA set:
#   scripts/release-source.sh vX.Y.Z
# BALUN_RELEASE_MAIN_REF overrides refs/remotes/origin/main for the tests.

set -euo pipefail

fail()
{
    printf 'release source: %s\n' "$*" >&2
    exit 1
}

[ $# = 1 ] || fail "usage: $0 vX.Y.Z"
tag=$1
main_ref=${BALUN_RELEASE_MAIN_REF:-refs/remotes/origin/main}
[ -n "${GITHUB_REF:-}" ] && [ -n "${GITHUB_SHA:-}" ] || fail 'GITHUB_REF and GITHUB_SHA must be set'

[ "$GITHUB_REF" = "refs/tags/$tag" ] ||
    fail "a release runs on its tag (gh workflow run release.yml --ref $tag -f tag=$tag); this run's ref is $GITHUB_REF"
[ "$(git cat-file -t "refs/tags/$tag" 2> /dev/null)" = tag ] ||
    fail "$tag must be an annotated tag"
# Only the header names the tag; it ends at the first blank line, and the message may say
# "tag ..." too.
[ "$(git cat-file tag "refs/tags/$tag" | sed -n '/^$/q; s/^tag //p')" = "$tag" ] ||
    fail "the tag object at refs/tags/$tag names another tag"
[ "$(git rev-parse "refs/tags/$tag^{commit}")" = "$GITHUB_SHA" ] ||
    fail "$tag does not point at this run's commit $GITHUB_SHA"
[ "$(git rev-parse HEAD)" = "$GITHUB_SHA" ] ||
    fail "the checkout is $(git rev-parse HEAD), not this run's commit $GITHUB_SHA"
git rev-parse --verify --quiet "$main_ref^{commit}" > /dev/null ||
    fail "$main_ref is missing; check out the whole history (fetch-depth: 0)"
git merge-base --is-ancestor "$GITHUB_SHA" "$main_ref" ||
    fail "$tag ($GITHUB_SHA) is not on main; tag a commit of main"

printf 'release source: %s is annotated, on main, and this run builds it (%s)\n' "$tag" "$GITHUB_SHA"

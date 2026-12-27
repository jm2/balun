#!/usr/bin/env bash
# scripts/verify-release-provenance.sh against v0.3.0's published attestation: the real file
# verifies, and a mismatched source commit, tag, repository, or payload is refused.
#
# The attestation and Sigstore's trusted root are committed under tests/fixtures/provenance, so
# the verification itself fetches nothing. The 1.5 MB payload is not committed: set
# BALUN_PROVENANCE_PAYLOAD to a local copy of v0.3.0's balun-arm64.deb, or the test downloads it
# from the release with the GitHub CLI. Either way its SHA-256 must match the pinned digest.

set -euo pipefail
export LC_ALL=C

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
verifier="$script_dir/verify-release-provenance.sh"
fixtures="$script_dir/../tests/fixtures/provenance"

repo=jm2/balun
tag=v0.3.0
source_sha=31ba0fb2a2b94a04a3c9ebe32380115b1b2d9096
payload_name=balun-arm64.deb
payload_sha256=5ad7c0dcd05765431b4b7c1ddcd881861b6bd0b1d245e416a9f6394562a02c91

fail()
{
    printf 'release provenance test failed: %s\n' "$*" >&2
    exit 1
}

command -v gh > /dev/null || fail "the GitHub CLI (gh) is required"

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir "$scratch/genuine" "$scratch/tampered" "$scratch/unattested"
payload="$scratch/genuine/$payload_name"

if [[ -n "${BALUN_PROVENANCE_PAYLOAD:-}" ]]; then
    cp -- "$BALUN_PROVENANCE_PAYLOAD" "$payload"
else
    asset_id=$(gh api "repos/$repo/releases/tags/$tag" \
        --jq ".assets[] | select(.name == \"$payload_name\") | .id")
    [[ "$asset_id" =~ ^[0-9]+$ ]] || fail "$tag has no $payload_name asset"
    gh api "repos/$repo/releases/assets/$asset_id" -H 'Accept: application/octet-stream' \
        > "$payload"
fi
actual=$(sha256sum "$payload" | cut -d' ' -f1)
[[ "$actual" == "$payload_sha256" ]] \
    || fail "$payload_name has SHA-256 $actual, not the pinned $payload_sha256"

verify()
{
    "$verifier" --bundle-dir "$fixtures" --trusted-root "$fixtures/trusted_root.jsonl" "$@"
}

# expect_refused DESCRIPTION ARGS...: the verifier must exit non-zero and name the file.
expect_refused()
{
    local description="$1"
    shift
    if verify "$@" > "$scratch/out" 2> "$scratch/err"; then
        fail "$description: verified, but must be refused"
    fi
    grep -q "release provenance: " "$scratch/err" \
        || fail "$description: refused without the verifier's message: $(cat "$scratch/err")"
    if grep -q 'provenance verified' "$scratch/out"; then
        fail "$description: printed a verified line"
    fi
    printf 'refused as expected: %s\n' "$description"
}

verify --repo "$repo" --tag "$tag" --source-sha "$source_sha" "$payload" > "$scratch/out" \
    || fail "the published $payload_name does not verify"
grep -qx "$payload_name: provenance verified (refs/tags/$tag at $source_sha)" "$scratch/out" \
    || fail "unexpected verified line: $(cat "$scratch/out")"
printf 'verified as expected: the published %s\n' "$payload_name"

wrong_sha=${source_sha%?}0
expect_refused "another source commit" \
    --repo "$repo" --tag "$tag" --source-sha "$wrong_sha" "$payload"
expect_refused "another release tag" \
    --repo "$repo" --tag v0.2.3 --source-sha "$source_sha" "$payload"
expect_refused "another repository" \
    --repo "$repo-fork" --tag "$tag" --source-sha "$source_sha" "$payload"

cp -- "$payload" "$scratch/tampered/$payload_name"
printf '\0' >> "$scratch/tampered/$payload_name"
expect_refused "a payload with one byte appended" \
    --repo "$repo" --tag "$tag" --source-sha "$source_sha" "$scratch/tampered/$payload_name"

# A file the attestation does not name, even next to one it does.
printf 'not a release file\n' > "$scratch/unattested/SHA256SUMS.txt"
cp -- "$fixtures/$payload_name.jsonl" "$scratch/unattested/$payload_name.jsonl"
cp -- "$fixtures/$payload_name.jsonl" "$scratch/unattested/SHA256SUMS.txt.jsonl"
if "$verifier" --bundle-dir "$scratch/unattested" --trusted-root "$fixtures/trusted_root.jsonl" \
        --repo "$repo" --tag "$tag" --source-sha "$source_sha" \
        "$payload" "$scratch/unattested/SHA256SUMS.txt" > "$scratch/out" 2> "$scratch/err"; then
    fail "a set with an unattested file verified"
fi
grep -q "SHA256SUMS.txt: provenance does not verify" "$scratch/err" \
    || fail "the unattested file was not the one named: $(cat "$scratch/err")"
printf 'refused as expected: a set with an unattested file\n'

# Inputs the verifier refuses before it asks gh anything.
expect_refused "a short source commit" \
    --repo "$repo" --tag "$tag" --source-sha "${source_sha:0:12}" "$payload"
expect_refused "a branch name as the tag" \
    --repo "$repo" --tag main --source-sha "$source_sha" "$payload"
expect_refused "a tag with a leading zero" \
    --repo "$repo" --tag v0.03.0 --source-sha "$source_sha" "$payload"
expect_refused "no file" --repo "$repo" --tag "$tag" --source-sha "$source_sha"

# A pre-release tag is a valid input: it reaches gh, which refuses it because v0.3.0's
# attestation names another tag.
expect_refused "a pre-release tag v0.3.0 does not carry" \
    --repo "$repo" --tag v0.3.0-rc.1+build.7 --source-sha "$source_sha" "$payload"
grep -q "provenance does not verify for refs/tags/v0.3.0-rc.1+build.7" "$scratch/err" \
    || fail "the pre-release tag was refused as an input: $(cat "$scratch/err")"
expect_refused "a missing file" \
    --repo "$repo" --tag "$tag" --source-sha "$source_sha" "$scratch/genuine/absent.deb"

printf 'release provenance tests passed\n'

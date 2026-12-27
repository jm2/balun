#!/usr/bin/env bash
# Verify that every named release file has GitHub build provenance from this repository's release
# workflow, run on the release tag at the tagged commit, as a user's `gh attestation verify` would.
#
# release.yml runs this before it drafts a release; scripts/test-verify-release-provenance.sh runs
# it against a published release's attestation to prove that a mismatched source or payload is
# refused.

set -euo pipefail
export LC_ALL=C

usage()
{
    cat <<'EOF'
Usage:
  scripts/verify-release-provenance.sh --repo OWNER/NAME --tag TAG --source-sha SHA
      [--attempts N] [--bundle-dir DIR --trusted-root FILE] FILE...

Every FILE must verify against an attestation signed by OWNER/NAME's
.github/workflows/release.yml, run on a GitHub-hosted runner from refs/tags/TAG at
the 40-character commit SHA. TAG is a SemVer release tag such as v1.2.3 or v1.2.3-rc.1.
The first file that does not verify stops the run.

  --attempts N         Tries per file, 10*n seconds apart: a new attestation can take a
                       moment to be served (default 6)
  --bundle-dir DIR     Read each FILE's attestation from DIR/<basename>.jsonl instead of
                       the GitHub API, and make one attempt
  --trusted-root FILE  Sigstore trusted root for --bundle-dir, so nothing is fetched
EOF
}

fail()
{
    printf 'release provenance: %s\n' "$*" >&2
    exit 1
}

repo=""
tag=""
source_sha=""
attempts=6
bundle_dir=""
trusted_root=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --repo|--tag|--source-sha|--attempts|--bundle-dir|--trusted-root)
            [[ $# -ge 2 ]] || fail "$1 needs a value"
            case "$1" in
                --repo) repo="$2" ;;
                --tag) tag="$2" ;;
                --source-sha) source_sha="$2" ;;
                --attempts) attempts="$2" ;;
                --bundle-dir) bundle_dir="$2" ;;
                --trusted-root) trusted_root="$2" ;;
            esac
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        --)
            shift
            break
            ;;
        -*)
            usage >&2
            fail "unknown option $1"
            ;;
        *)
            break
            ;;
    esac
done

[[ "$repo" =~ ^[A-Za-z0-9-]+/[A-Za-z0-9._-]+$ ]] || fail "--repo must be OWNER/NAME"
# The tag pattern release.yml accepts: SemVer with a v, pre-release and build parts included.
semver_tag='^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z]+([.-][0-9A-Za-z]+)*)?(\+[0-9A-Za-z]+([.-][0-9A-Za-z]+)*)?$'
[[ "$tag" =~ $semver_tag ]] || fail "--tag must be a SemVer release tag such as v1.2.3"
[[ "$source_sha" =~ ^[0-9a-f]{40}$ ]] || fail "--source-sha must be a full lowercase commit SHA"
[[ "$attempts" =~ ^[1-9][0-9]?$ ]] || fail "--attempts must be 1 to 99"
[[ -z "$bundle_dir" && -z "$trusted_root" ]] || [[ -n "$bundle_dir" && -n "$trusted_root" ]] \
    || fail "--bundle-dir and --trusted-root go together"
[[ $# -gt 0 ]] || fail "name at least one release file"
[[ -z "$trusted_root" || -f "$trusted_root" ]] || fail "trusted root $trusted_root is not a file"
[[ -z "$bundle_dir" ]] || attempts=1

for file in "$@"; do
    name=$(basename -- "$file")
    [[ -f "$file" ]] || fail "$name: not a file"
    offline=()
    if [[ -n "$bundle_dir" ]]; then
        offline=(--bundle "$bundle_dir/$name.jsonl" --custom-trusted-root "$trusted_root")
    fi
    for (( attempt = 1; ; attempt++ )); do
        if gh attestation verify "$file" --repo "$repo" \
                --signer-workflow "$repo/.github/workflows/release.yml" \
                --source-ref "refs/tags/$tag" --source-digest "$source_sha" \
                --deny-self-hosted-runners "${offline[@]}" > /dev/null; then
            printf '%s: provenance verified (refs/tags/%s at %s)\n' "$name" "$tag" "$source_sha"
            break
        fi
        if (( attempt >= attempts )); then
            fail "$name: provenance does not verify for refs/tags/$tag at $source_sha"
        fi
        sleep $(( attempt * 10 ))
    done
done

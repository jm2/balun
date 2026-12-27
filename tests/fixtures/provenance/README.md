# Release provenance fixtures

[`scripts/test-verify-release-provenance.sh`](../../../scripts/test-verify-release-provenance.sh)
checks [`scripts/verify-release-provenance.sh`](../../../scripts/verify-release-provenance.sh),
the check `release.yml`'s verify-provenance job makes before it drafts a release, against
v0.3.0's published attestation. These two files let it verify without a network or Sigstore's
TUF service.

| File | What it is | SHA-256 |
| --- | --- | --- |
| `balun-arm64.deb.jsonl` | The Sigstore bundle (v0.3) that `GET /repos/jm2/balun/attestations/sha256:5ad7c0dc…c91` returned on 2026-12-27, on one line | `dfa2abeb22f9f689a61e4cf6384a6416dea6389691fabe3bb6ad787184c3efc8` |
| `trusted_root.jsonl` | Sigstore's public-good trusted root, `targets/trusted_root.json` of the `sigstore/root-signing` repository's `main` branch on 2026-12-27, on one line | `3c2cc7f357dc064ec527fdcd78da6e9245c21a381e1abaa0f2b62b186bcac1a1` |

The bundle is one SLSA v1 provenance statement for all 13 v0.3.0 packages, signed for
`jm2/balun/.github/workflows/release.yml` at `refs/tags/v0.3.0`, commit
`31ba0fb2a2b94a04a3c9ebe32380115b1b2d9096`. GitHub signs a public repository's attestations
with the public-good Sigstore instance, so its trusted root verifies them.

The trusted root was read from GitHub's raw file host, not through TUF, because this
environment cannot reach `tuf-repo-cdn.sigstore.dev`. It is a test input only: releases
and users still verify with the root `gh` obtains through TUF.

The payload, v0.3.0's `balun-arm64.deb` (SHA-256
`5ad7c0dcd05765431b4b7c1ddcd881861b6bd0b1d245e416a9f6394562a02c91`), is not committed. The
test downloads it from the release, or reads `BALUN_PROVENANCE_PAYLOAD`, and refuses a copy
with any other digest.

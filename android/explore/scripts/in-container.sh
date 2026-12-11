#!/usr/bin/env bash
# Run a command in the Pixiewood build container with the work directory and the
# worktree mounted at their host paths.
#   scripts/in-container.sh <cmd...>
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
work=${BALUN_ANDROID_WORK:-/var/tmp/balun-android-work}
# Mount the whole checkout: balun-android/ builds Balun's own sources and
# metainfo from two levels up.
top=$(git -C "$here" rev-parse --show-toplevel 2>/dev/null || echo "$here")
image=balun-android-build
podman image exists "$image" || podman build -t "$image" -f "$here/Containerfile" "$here"
exec podman run --rm -i --userns=keep-id \
  -v "$work:$work:z" -v "$top:$top:z" \
  -v "$HOME/.cargo:$HOME/.cargo:z" -v "$HOME/.rustup:$HOME/.rustup:z" \
  -e CARGO_HOME="$HOME/.cargo" -e RUSTUP_HOME="$HOME/.rustup" -e PATH="$(dirname "$(rustup which cargo)"):/usr/local/bin:/usr/bin" \
  -e HOME="$work/home" -e ANDROID_HOME="$work/sdk" -e GRADLE_USER_HOME="$work/gradle" \
  -w "$here" "$image" "$@"

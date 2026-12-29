#!/usr/bin/env bash
# Deterministic coverage for validate-bundle-runtime.sh. A fake flatpak records
# each call with the installation it would use, so nothing is installed or
# downloaded and no sandbox starts; the package jobs run the probe for real.

set -euo pipefail
set -f
export LC_ALL=C

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
repository_root=$(CDPATH='' cd -- "$script_dir/../.." && pwd -P)
validator="$script_dir/validate-bundle-runtime.sh"
temp_dir=$(mktemp -d)
trap 'rm -rf "$temp_dir"' EXIT HUP INT TERM

fake_bin="$temp_dir/bin"
log="$temp_dir/commands.log"
output="$temp_dir/output"
bundle="$temp_dir/balun test.flatpak"
mkdir -p "$fake_bin"
printf 'synthetic bundle\n' > "$bundle"
export BALUN_TEST_LOG="$log"

# Logs each call and the installations it sees; the factories in
# BALUN_FAKE_MISSING are absent, and the sandboxed decoder probe exits with
# BALUN_FAKE_PROBE_STATUS.
cat > "$fake_bin/flatpak" <<'EOF'
#!/usr/bin/env bash
{
    printf 'flatpak'
    printf ' <%s>' "$@"
    printf ' system=%s user=%s home=%s\n' "${FLATPAK_SYSTEM_DIR:-default}" \
        "${FLATPAK_USER_DIR:+temporary}" "${HOME:+set}"
} >> "$BALUN_TEST_LOG"
if [ -n "${FLATPAK_SYSTEM_DIR:-}" ] && [ -n "$(ls -A "$FLATPAK_SYSTEM_DIR")" ]; then
    echo 'the system installation is not empty' >&2
    exit 90
fi
case "$*" in
    *--command=gst-inspect-1.0*)
        for missing in ${BALUN_FAKE_MISSING:-}; do
            [ "${*: -1}" = "$missing" ] && exit 1
        done
        ;;
    *--command=bash*)
        exit "${BALUN_FAKE_PROBE_STATUS:-0}"
        ;;
esac
exit 0
EOF
chmod +x "$fake_bin/flatpak"

fail()
{
    echo "test-bundle-runtime: $*" >&2
    sed 's/^/  | /' "$output" >&2
    exit 1
}

expect_status()
{
    local expected=$1 actual=0
    shift
    : > "$log"
    PATH="$fake_bin:$PATH" "$@" > "$output" 2>&1 || actual=$?
    [ "$actual" -eq "$expected" ] || fail "expected status $expected, got $actual: $*"
}

require_log()
{
    grep -Fxq -- "$1" "$log" || fail "no such call: $1"
}

calls()
{
    grep -c '^flatpak ' "$log" || true
}

# Structural mode (CI): the bundle alone, without related refs, from the default
# system installation, then one query per factory and no decoder probe.
expect_status 0 sh "$validator" "$bundle"
require_log "flatpak <--user> <install> <--noninteractive> <--no-related> <$bundle> system=default user=temporary home=set"
require_log 'flatpak <--user> <run> <--command=gst-inspect-1.0> <io.github.jm2.Balun> <--exists> <gtk4paintablesink> system=default user=temporary home=set'
[ "$(calls)" -eq 8 ] || fail "expected 8 flatpak calls, got $(calls)"
grep -Fq -- '--command=bash' "$log" && fail 'structural mode ran the decoder probe'

# Decoder mode (packages): a fresh installation with related refs, the factories,
# then the decoder probe in the sandbox with the repository read-only.
expect_status 0 sh "$validator" --decoders "$bundle"
head -n 1 "$log" | grep -q "^flatpak <--user> <install> <--noninteractive> <[^>]*> system=/" \
    || fail 'decoder mode did not first install the bundle alone, with its related refs'
grep -Fq -- '--no-related' "$log" && fail 'decoder mode skipped the related refs'
grep -q 'system=default' "$log" && fail 'decoder mode used the default system installation'
grep -Fq -- "<--filesystem=$repository_root:ro> <--command=bash> <io.github.jm2.Balun> <$repository_root/build-aux/linux/probe-playback-decoders.sh>" "$log" \
    || fail 'the decoder probe did not run in the sandbox with the repository read-only'
[ "$(tail -n 1 "$log" | grep -c -- '--command=bash')" -eq 1 ] || fail 'the decoder probe was not last'
[ "$(calls)" -eq 10 ] || fail "expected 10 flatpak calls, got $(calls)"
grep -Fq 'Packaged runtime supplies every structural playback factory and broadcast decoder' "$output" \
    || fail 'no success message'

# Failures in either mode fail the validator.
export BALUN_FAKE_MISSING=tsdemux
expect_status 1 sh "$validator" "$bundle"
grep -Fq 'packaged runtime lacks GStreamer factory tsdemux' "$output" || fail 'missing factory not named'
expect_status 1 sh "$validator" --decoders "$bundle"
grep -Fq -- '--command=bash' "$log" && fail 'the decoder probe ran after a missing factory'
unset BALUN_FAKE_MISSING
export BALUN_FAKE_PROBE_STATUS=1
expect_status 1 sh "$validator" --decoders "$bundle"
grep -Fq 'lacks a working broadcast decoder' "$output" || fail 'probe failure not reported'
unset BALUN_FAKE_PROBE_STATUS

# Refused arguments run nothing.
ln -s "$bundle" "$temp_dir/link.flatpak"
for arguments in '' '--decoders' "$temp_dir/missing.flatpak" "$temp_dir/link.flatpak" \
    "--decoders $temp_dir/missing.flatpak" "--other $temp_dir/link.flatpak"; do
    # shellcheck disable=SC2086 # each case is split into its arguments on purpose
    expect_status 2 sh "$validator" $arguments
    [ ! -s "$log" ] || fail "flatpak ran for refused arguments: $arguments"
done

echo 'Flatpak bundle runtime probe tests passed.'

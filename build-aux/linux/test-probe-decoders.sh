#!/usr/bin/env bash
# Deterministic coverage for probe-playback-decoders.sh and
# probe-package-decoders.sh. Fake GStreamer tools and package managers stand in
# for the real ones, so no package is installed, no network is used, and nothing
# is decoded; the package jobs run the probes for real in clean containers.

set -euo pipefail
set -f
export LC_ALL=C

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
probe="$script_dir/probe-playback-decoders.sh"
package_probe="$script_dir/probe-package-decoders.sh"
temp_dir=$(mktemp -d)
trap 'rm -rf "$temp_dir"' EXIT HUP INT TERM

fake_bin="$temp_dir/bin"
log="$temp_dir/commands.log"
output="$temp_dir/output"
mkdir -p "$fake_bin"
export BALUN_TEST_LOG="$log"

# Every factory and decoder the probe asks for, unless a test removes some.
all_factories="playbin3 uridecodebin3 decodebin3 appsrc tsdemux deinterlace gtk4paintablesink
avdec_mpeg2video mpeg2dec avdec_h264 openh264dec avdec_aac avdec_aac_fixed faad fdkaacdec
avdec_ac3 avdec_ac3_fixed a52dec"

cat > "$fake_bin/gst-inspect-1.0" <<'EOF'
#!/usr/bin/env bash
[ "$1" = --exists ] && [ "$#" -eq 2 ] || exit 64
for factory in $BALUN_FAKE_FACTORIES; do
    [ "$factory" = "$2" ] && exit 0
done
exit 1
EOF

# Prints BALUN_FAKE_FRAMES chain messages, or BALUN_FAKE_FRAMES_<decoder>, and
# fails for each decoder BALUN_FAKE_LAUNCH_FAIL names.
cat > "$fake_bin/gst-launch-1.0" <<'EOF'
#!/usr/bin/env bash
if [ "$1" = --version ]; then
    printf 'gst-launch-1.0 version 1.28.0\nGStreamer 1.28.0\n'
    exit 0
fi
printf 'gst-launch-1.0' >> "$BALUN_TEST_LOG"
printf ' <%s>' "$@" >> "$BALUN_TEST_LOG"
printf '\n' >> "$BALUN_TEST_LOG"
decoder=
previous=
for argument in "$@"; do
    [ "$previous" = parsebin ] && [ "$argument" != '!' ] && decoder=$argument
    [ "$argument" = '!' ] || previous=$argument
done
for failing in ${BALUN_FAKE_LAUNCH_FAIL:-}; do
    if [ "$failing" = "$decoder" ]; then
        echo "ERROR: from element /GstPipeline:pipeline0/$decoder: synthetic failure"
        exit 1
    fi
done
frames_variable="BALUN_FAKE_FRAMES_$decoder"
frames=${!frames_variable:-$BALUN_FAKE_FRAMES}
echo '/GstPipeline:pipeline0/GstFakeSink:probe_sink: last-message = event   ******* (probe_sink:sink) E (type: stream-start)'
for ((frame = 0; frame < frames; frame++)); do
    echo "/GstPipeline:pipeline0/GstFakeSink:probe_sink: last-message = chain   ******* (probe_sink:sink) (23040 bytes, pts: $frame)"
done
EOF

# The package managers log what they were asked and succeed.
for manager in apt-get dnf pacman; do
    cat > "$fake_bin/$manager" <<'EOF'
#!/usr/bin/env bash
printf '%s' "$(basename -- "$0")" >> "$BALUN_TEST_LOG"
printf ' <%s>' "$@" >> "$BALUN_TEST_LOG"
printf '\n' >> "$BALUN_TEST_LOG"
exit "${BALUN_FAKE_MANAGER_STATUS:-0}"
EOF
done
for listing in dpkg-query rpm; do
    printf '#!/bin/sh\necho "%s listing"\n' "$listing" > "$fake_bin/$listing"
done
for tool in gst-inspect-1.0 gst-launch-1.0 apt-get dnf pacman dpkg-query rpm; do
    chmod +x "$fake_bin/$tool"
done

fail()
{
    echo "test-probe-decoders: $*" >&2
    if [ -f "$output" ]; then
        sed 's/^/  | /' "$output" >&2
    fi
    exit 1
}

# Run COMMAND with the fake tools first on PATH, expecting STATUS.
expect_status()
{
    local expected=$1 actual=0
    shift
    : > "$log"
    PATH="$fake_bin:$PATH" "$@" > "$output" 2>&1 || actual=$?
    [ "$actual" -eq "$expected" ] || fail "expected status $expected, got $actual: $*"
}

require_output()
{
    grep -Fq -- "$1" "$output" || fail "output lacks: $1"
}

require_log()
{
    grep -Fxq -- "$1" "$log" || fail "no such command: $1"
}

reset_fakes()
{
    export BALUN_FAKE_FACTORIES="$all_factories" BALUN_FAKE_FRAMES=25
    unset BALUN_FAKE_LAUNCH_FAIL BALUN_FAKE_FRAMES_mpeg2dec BALUN_FAKE_MANAGER_STATUS
}

without()
{
    local factory kept=
    for factory in $all_factories; do
        case " $* " in
            *" $factory "*) ;;
            *) kept="$kept $factory" ;;
        esac
    done
    echo "$kept"
}

fixture="$(CDPATH='' cd -- "$script_dir/../../tests/fixtures" && pwd -P)/synthetic-mpeg2.ts"

# Every factory and decoder present: each MPEG-2 decoder decodes the fixture.
reset_fakes
expect_status 0 bash "$probe"
require_output 'MPEG-2 video decoders: avdec_mpeg2video mpeg2dec'
require_output 'H.264 video decoders: avdec_h264 openh264dec'
require_output 'AAC audio decoders: avdec_aac avdec_aac_fixed faad fdkaacdec'
require_output 'AC-3 audio decoders: avdec_ac3 avdec_ac3_fixed a52dec'
require_output 'avdec_mpeg2video decoded 25 frames of the MPEG-2 video fixture'
require_output 'mpeg2dec decoded 25 frames of the MPEG-2 video fixture'
require_output 'H.264 video: no fixture in the repository yet; decoder presence only'
! grep -Fq 'not interlaced' "$output" || fail 'avdec_h264 decodes interlaced H.264'
for decoder in avdec_mpeg2video mpeg2dec; do
    grep -q -- "^gst-launch-1.0 <-v> <filesrc> <location=[^>]*/tests/fixtures/synthetic-mpeg2.ts> <!> <parsebin> <!> <$decoder> <!> <fakesink> <name=probe_sink> <silent=false>$" "$log" \
        || fail "the fixture was not decoded through $decoder"
done
[ "$(grep -c '^gst-launch-1.0 ' "$log")" -eq 2 ] || fail 'expected exactly two decodes'

# One software decoder of a format is enough.
reset_fakes
export BALUN_FAKE_FACTORIES
BALUN_FAKE_FACTORIES=$(without mpeg2dec avdec_h264 avdec_aac avdec_aac_fixed faad avdec_ac3 avdec_ac3_fixed)
expect_status 0 bash "$probe"
require_output 'MPEG-2 video decoders: avdec_mpeg2video'
require_output 'H.264 video decoders: openh264dec'
# openh264dec alone passes, but the log says it cannot decode interlaced H.264.
require_output 'H.264 video: openh264dec is the only decoder; it decodes progressive H.264, not interlaced (1080i)'
require_output 'AAC audio decoders: fdkaacdec'
require_output 'AC-3 audio decoders: a52dec'
[ "$(grep -c '^gst-launch-1.0 ' "$log")" -eq 1 ] || fail 'expected exactly one decode'

# A format without any software decoder fails, naming the format.
for format in 'H.264 video|avdec_h264 openh264dec' \
    'AAC audio|avdec_aac avdec_aac_fixed faad fdkaacdec' \
    'AC-3 audio|avdec_ac3 avdec_ac3_fixed a52dec' \
    'MPEG-2 video|avdec_mpeg2video mpeg2dec'; do
    reset_fakes
    # shellcheck disable=SC2086 # the decoder list is split on purpose
    BALUN_FAKE_FACTORIES=$(without ${format#*|})
    expect_status 1 bash "$probe"
    require_output "No software ${format%%|*} decoder: none of ${format#*|} is installed"
    require_output 'The playback runtime failed 1 check(s)'
done

# A missing structural factory fails.
reset_fakes
BALUN_FAKE_FACTORIES=$(without gtk4paintablesink)
expect_status 1 bash "$probe"
require_output 'The playback runtime lacks GStreamer factory gtk4paintablesink'

# A decoder that fails, or decodes too few frames, fails the probe.
reset_fakes
export BALUN_FAKE_LAUNCH_FAIL=mpeg2dec
expect_status 1 bash "$probe"
require_output 'mpeg2dec could not decode the MPEG-2 video fixture synthetic-mpeg2.ts'
require_output 'synthetic failure'
require_output 'avdec_mpeg2video decoded 25 frames'
reset_fakes
export BALUN_FAKE_FRAMES_mpeg2dec=1
expect_status 1 bash "$probe"
require_output 'mpeg2dec decoded only 1 frames of the MPEG-2 video fixture synthetic-mpeg2.ts'
reset_fakes
BALUN_FAKE_FRAMES=0
expect_status 1 bash "$probe"
require_output 'The playback runtime failed 2 check(s)'

# The probe cannot run without its fixture, its tools, or with other arguments.
reset_fakes
mkdir "$temp_dir/no-fixtures"
expect_status 2 bash "$probe" --fixtures "$temp_dir/no-fixtures"
require_output 'The MPEG-2 video fixture is missing or is not a regular file'
ln -s "$fixture" "$temp_dir/no-fixtures/synthetic-mpeg2.ts"
expect_status 2 bash "$probe" --fixtures "$temp_dir/no-fixtures"
expect_status 2 bash "$probe" --fixtures
expect_status 2 bash "$probe" --other
mkdir "$temp_dir/no-launch"
cp "$fake_bin/gst-inspect-1.0" "$temp_dir/no-launch/"
actual=0
PATH="$temp_dir/no-launch:/usr/bin:/bin" bash "$probe" > "$output" 2>&1 || actual=$?
if command -v gst-launch-1.0 >/dev/null 2>&1; then
    : # This host has GStreamer; the missing-tool case needs a host without it.
else
    [ "$actual" -eq 2 ] || fail "expected status 2 without gst-launch-1.0, got $actual"
    require_output "The playback probe requires 'gst-launch-1.0'"
fi

# Packages install as a user's would, then the probe's tools, then the probe.
package="$temp_dir/package dir/balun-test.pkg"
mkdir -p "$(dirname -- "$package")" "$temp_dir/repos"
printf 'synthetic package\n' > "$package"
reset_fakes
(cd "$temp_dir" && expect_status 0 bash "$package_probe" deb 'package dir/balun-test.pkg')
require_log 'apt-get <update>'
require_log "apt-get <install> <-y> <-o> <APT::Install-Recommends=true> <$package>"
require_log 'apt-get <install> <-y> <--no-install-recommends> <gstreamer1.0-tools>'
[ "$(grep -n '^apt-get' "$log" | cut -d: -f1 | tr '\n' ' ')" = '1 2 3 ' ] || fail 'apt-get ran out of order'
require_output 'The playback runtime has every structural factory and a working decoder'

touch "$temp_dir/repos/fedora-cisco-openh264.repo"
export BALUN_PROBE_YUM_REPOS_DIR="$temp_dir/repos"
expect_status 0 bash "$package_probe" rpm "$package"
require_log "dnf <install> <-y> <--setopt=install_weak_deps=True> <--setopt=fedora-cisco-openh264.enabled=1> <$package>"
require_log 'dnf <install> <-y> <--setopt=install_weak_deps=False> </usr/bin/gst-inspect-1.0> </usr/bin/gst-launch-1.0>'
[ "$(grep -c '^dnf ' "$log")" -eq 2 ] || fail 'expected two dnf transactions'
require_output 'The playback runtime has every structural factory and a working decoder'
rm "$temp_dir/repos/fedora-cisco-openh264.repo"
expect_status 2 bash "$package_probe" rpm "$package"
require_output 'This Fedora image has no fedora-cisco-openh264 repository'
[ ! -s "$log" ] || fail 'dnf ran without the Cisco repository'
unset BALUN_PROBE_YUM_REPOS_DIR

expect_status 0 bash "$package_probe" arch "$package"
require_log 'pacman <-Syu> <--noconfirm>'
require_log "pacman <-U> <--noconfirm> <$package>"
require_log 'pacman <-S> <--noconfirm> <--needed> <gstreamer>'
[ "$(grep -n '^pacman' "$log" | cut -d: -f1 | head -2 | tr '\n' ' ')" = '1 2 ' ] || fail 'pacman ran out of order'

# A failed installation or probe fails the job; bad arguments are refused.
export BALUN_FAKE_MANAGER_STATUS=100
expect_status 100 bash "$package_probe" deb "$package"
[ "$(grep -c '^gst-launch-1.0 ' "$log")" -eq 0 ] || fail 'the probe ran after a failed install'
reset_fakes
BALUN_FAKE_FACTORIES=$(without avdec_h264 openh264dec)
expect_status 1 bash "$package_probe" deb "$package"
require_output 'No software H.264 video decoder'
reset_fakes
expect_status 2 bash "$package_probe" snap "$package"
expect_status 2 bash "$package_probe" deb "$temp_dir/missing.deb"
ln -s "$package" "$temp_dir/link.deb"
expect_status 2 bash "$package_probe" deb "$temp_dir/link.deb"
expect_status 2 bash "$package_probe" deb
[ ! -s "$log" ] || fail 'a package manager ran for refused arguments'

echo 'Decoder probe tests passed.'

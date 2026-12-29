#!/usr/bin/env bash
# Probe the GStreamer runtime this script runs in, as an installed Balun package
# sees it: the structural playback factories Balun checks at startup, at least
# one software decoder for each broadcast format a channel commonly carries
# (MPEG-2 and H.264 video, AC-3 and AAC audio), and, for each format the
# repository has a fixture for, a decode of that fixture through every such
# decoder. The package jobs run it in a clean container after installing a
# package there (probe-package-decoders.sh), and inside the installed Flatpak
# (validate-bundle-runtime.sh --decoders).
#
# Only software decoders count: they work without a GPU, and hosted runners have
# none. Balun prefers a hardware decoder when one opens, but cannot rely on it.
#
# Exit status: 0 when every check passes, 1 when the runtime fails one, and 2
# when the probe cannot run (usage, a missing GStreamer tool, or a missing
# fixture).

set -euo pipefail
set -f
export LC_ALL=C

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
fixtures="$script_dir/../../tests/fixtures"

usage()
{
    echo "Usage: probe-playback-decoders.sh [--fixtures DIR]" >&2
    exit 2
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --fixtures)
            [ "$#" -ge 2 ] || usage
            fixtures=$2
            shift 2
            ;;
        *)
            usage
            ;;
    esac
done

# The factories Balun checks at startup, as validate-bundle-runtime.sh and the
# Flatpak manifest list them.
factories="playbin3 uridecodebin3 decodebin3 appsrc tsdemux deinterlace gtk4paintablesink"
# The fewest decoded frames that prove a decode, as the Windows and macOS
# packaged probe asks.
min_frames=2
# openh264dec decodes progressive H.264 only: GStreamer 1.28's refuses a
# field-coded (interlaced) stream, such as 1080i, with "frame_mbs_only_flag (0)
# not supported" and decodes no frame. Where it is the only H.264 decoder, as in
# Fedora, which ships no avdec_h264, the probe passes but says so in its log, so
# a pass does not read as 1080i H.264 playing.
progressive_only_h264=openh264dec
# Each format: its label, the software decoders GStreamer and the supported
# distributions ship for it, and its fixture under the fixtures directory, or -
# where the repository has none yet.
formats='MPEG-2 video|avdec_mpeg2video mpeg2dec|synthetic-mpeg2.ts
H.264 video|avdec_h264 openh264dec|-
AAC audio|avdec_aac avdec_aac_fixed faad fdkaacdec|-
AC-3 audio|avdec_ac3 avdec_ac3_fixed a52dec|-'

for tool in gst-inspect-1.0 gst-launch-1.0; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "The playback probe requires '$tool'" >&2
        exit 2
    }
done
while IFS='|' read -r label decoders fixture; do
    if [ "$fixture" != - ] && { [ ! -f "$fixtures/$fixture" ] || [ -L "$fixtures/$fixture" ]; }; then
        echo "The $label fixture is missing or is not a regular file: $fixtures/$fixture" >&2
        exit 2
    fi
done <<EOF
$formats
EOF

# Bound each decode so a stalled pipeline fails instead of hanging the job.
timeout_command=()
if command -v timeout >/dev/null 2>&1; then
    timeout_command=(timeout 60)
fi

temp_dir=$(mktemp -d)
trap 'rm -rf "$temp_dir"' EXIT HUP INT TERM

gst-launch-1.0 --version | sed -n '2p'

failures=0
for factory in $factories; do
    if ! gst-inspect-1.0 --exists "$factory"; then
        echo "The playback runtime lacks GStreamer factory $factory" >&2
        failures=$((failures + 1))
    fi
done

# Print how many frames DECODER produced from FIXTURE, or fail if the pipeline
# failed. fakesink reports each buffer it receives in its last-message property,
# which gst-launch-1.0 -v prints.
decoded_frames()
{
    local decoder=$1 fixture=$2 log status=0
    log="$temp_dir/$decoder.log"
    ${timeout_command[@]+"${timeout_command[@]}"} gst-launch-1.0 -v filesrc location="$fixture" ! parsebin \
        ! "$decoder" ! fakesink name=probe_sink silent=false >"$log" 2>&1 || status=$?
    if [ "$status" -ne 0 ]; then
        tail -n 20 "$log" >&2
        return 1
    fi
    grep -c 'last-message = chain.*(probe_sink:sink)' "$log" || true
}

while IFS='|' read -r label decoders fixture; do
    found=
    for decoder in $decoders; do
        if gst-inspect-1.0 --exists "$decoder"; then
            found="$found $decoder"
        fi
    done
    if [ -z "$found" ]; then
        echo "No software $label decoder: none of $decoders is installed" >&2
        failures=$((failures + 1))
        continue
    fi
    echo "$label decoders:$found"
    if [ "$label" = 'H.264 video' ] && [ "$found" = " $progressive_only_h264" ]; then
        echo "H.264 video: $progressive_only_h264 is the only decoder; it decodes progressive H.264, not interlaced (1080i)"
    fi
    if [ "$fixture" = - ]; then
        echo "$label: no fixture in the repository yet; decoder presence only"
        continue
    fi
    for decoder in $found; do
        if ! frames=$(decoded_frames "$decoder" "$fixtures/$fixture"); then
            echo "$decoder could not decode the $label fixture $fixture" >&2
            failures=$((failures + 1))
        elif [ "$frames" -lt "$min_frames" ]; then
            echo "$decoder decoded only $frames frames of the $label fixture $fixture" >&2
            failures=$((failures + 1))
        else
            echo "$decoder decoded $frames frames of the $label fixture $fixture"
        fi
    done
done <<EOF
$formats
EOF

if [ "$failures" -ne 0 ]; then
    echo "The playback runtime failed $failures check(s)" >&2
    exit 1
fi
echo 'The playback runtime has every structural factory and a working decoder for each broadcast format'

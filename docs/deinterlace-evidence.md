# Deinterlacing evidence and remaining gaps

V2.5 and [issue #78] remain open. Balun still selects software YADIF with
automatic field order, all fields, automatic mode, and no pattern locking.
This evidence changes the validation and claims, not that runtime policy.

## Synthetic results

The fixtures call the production configuration helper on a real GStreamer
`deinterlace` element. A live `appsrc` supplies synthetic I420 frames; a
non-synchronizing `fakesink` records output pixels, timestamps, and durations.
No tuner, broadcast recording, display, or network traffic is involved.

The buffer flags follow the documented
[GStreamer video-buffer contract](https://gstreamer.freedesktop.org/documentation/video/video-frame.html#GstVideoBufferFlags).
An interlaced buffer identifies its field order with TFF; its absence indicates
bottom-first. In mixed caps, the interlaced flag distinguishes an interlaced
buffer from a progressive one.

Local evidence on 2026-09-17 used Linux and GStreamer **1.28.7**:

| Fixture | Result and scope |
| --- | --- |
| Existing 528×480 mixed and 1920×1080 interleaved static detail | YADIF retains the two-line pattern and negotiates full field rate; the linear comparison blurs that pattern |
| Existing 1280×720 progressive caps | All 12 frames retain their pixels at the input frame rate |
| Mixed caps, 12 progressive buffers | Every single-line-detail frame passes once, with exact original pixels, timestamps, and durations |
| Mixed caps, top-first and bottom-first interlaced buffers | Eight fully surrounded input frames preserve the 16 successive field values and half-frame timing in both orders |
| Alternating progressive/interlaced runs in one stream | **Fails acceptance:** duplicate progressive content and nonmonotonic timestamps occur; some expected field values are absent. The cause is in the upstream element (below) |
| Mixed caps, 12 top-first interlaced buffers, every output | **Fails acceptance:** the first frame's fields carry the next frame's timestamps, and the last field is output three times. Same upstream cause |

The field-order fixture encodes a distinct increasing luminance in each field.
Its assertion covers the eight middle frames of a 12-frame run, so it cannot
be satisfied by merely reporting progressive output caps or producing a
minimum frame count. It does not claim correct startup or EOS cadence.

The passing fixtures are ordinary desktop tests on the native CI matrix. Local
execution passed all five normal deinterlacing tests, and native CI passed before
merging; a local Linux run is not evidence for macOS or Windows output.

On 2026-12-27 the fixtures ran again in an Ubuntu 26.04 container with GStreamer **1.28.2**. The
passing fixtures still pass, and the failing reproducer printed the same 18-output trace as
1.28.7. `gstdeinterlace.c` is byte-identical in the 1.28.2 and 1.28.7 tags.

## Hardware-decoded MPEG-2

On 2026-12-06 a 1080i football broadcast showed combing on all but slow motion on a Linux host
with an Intel GPU, while the log reported 60000/1001 output. Preferring `avdec_mpeg2video`
removed it, and Balun now does that on every platform.

GStreamer 1.28's `GstMpeg2Decoder`, the base of the VA-API, Direct3D, and V4L2 MPEG-2 decoders,
sets the interlaced buffer flag only for the second field of a field pair. All 1,347 pictures in
a 45-second sample were interlaced frame pictures. Clearing that flag after software decoding
reproduced the fault: frames stayed 33.4 ms apart under 60000/1001 caps, and combed pixels rose
from 0.02% to 3.53%.

One bypass remains. On Linux, interlaced H.264 decoded by VA-API into DMABuf memory reaches the
GTK sink unchanged, because the software deinterlacer cannot map that format and `mode=auto`
passes it through. `mode=auto-strict` is not a fix: negotiation fails and playback stops.

## Transition and edge timing: an upstream bug

Two ignored reproducers record the open failures. Each now requires the whole output: one buffer
per display interval, each progressive input once with its own pixels and timing, and each
interlaced input as its two fields in order, at the input timestamp and half a frame later. A
workaround that only removed the duplicate progressive frames would still fail them.

```bash
cargo test --locked --features desktop --lib deinterlace -- --ignored --nocapture
```

- `mixed_stream_switches_between_progressive_and_interlaced_buffers` feeds two progressive
  frames, two top-first interlaced frames, two progressive, two bottom-first interlaced, and four
  progressive frames: 16 display intervals. GStreamer emits 18 buffers. Input 2's fields carry
  input 3's timestamps, and input 3 repeats them. Progressive input 4 comes out as two
  half-frame fields and then again as itself, and so does input 8. Input 6's fields never appear.
- `interlaced_run_keeps_field_timing_at_start_and_end` feeds 12 top-first interlaced frames.
  GStreamer emits 26 buffers for 24 fields. Frame 0's fields carry frame 1's timestamps, and
  frame 1 repeats them. At EOS, field 22 carries frame 10's timestamp and field 23 is output
  three times.

### Where it comes from

The reproducers drive the element alone, so the fixture and the decoder/playsink graph are not
involved. A stock pipeline shows the same defect (see the report draft below). Reading
`gst-plugins-good/gst/deinterlace/gstdeinterlace.c` at 1.28.2, and a `deinterlace:6` trace,
explains each symptom:

1. `gst_deinterlace_output_frame()` takes the progressive or the interlaced path from
   `field1 = &self->field_history[self->history_count - 1]` (line 1604). That is the oldest field
   in the history, not the next field to output (`cur_field_idx`). A method with latency keeps
   fields there that it has already output, as backward references. For YADIF that is 2 fields
   (`yadif.c`, line 189); every other method except `linear` and `scalerbob` keeps 1. While an
   interlaced reference is the oldest field, the next progressive frame is deinterlaced as two
   fields. Once the references are popped, the progressive branch (line 1694) pushes the same
   buffer again.
2. That branch decrements `cur_field_idx` twice (lines 1729 and 1737), even for fields that have
   already been output. The index drops to −3 instead of −1, so the next interlaced frame is
   never at `cur_field_idx` and serves only as a reference.
3. Both field branches take the timestamp from `field_history[history_count - 1 - latency]`
   (lines 1844 and 2020), not from the field being written. The two match only in steady state.
   At the start of every interlaced run, `cur_field_idx` is `history_count - 1`, so the first
   frame's fields get the next frame's timestamps.
4. A flush (EOS, a DISCONT buffer, a new segment or caps) drains the history. When
   `cur_field_idx` has gone negative, the flush raises it back to 0 (line 1816), which selects a
   field that has already been output. The last field is output again, and point 3 stamps the
   drained fields with earlier timestamps.

`gst_deinterlace_output_frame()` on upstream `main` (7f9690e3, fetched 2026-12-27) differs from
1.28.2 only by new checks for a failed output-buffer map, so a newer GStreamer does not fix it.

### Configurations and graph changes considered

None fixes the cadence while keeping every other fixture passing:

- **A lower-latency method.** Only `linear` and `scalerbob` have latency 0, and both lose the
  static detail that the YADIF fixture protects.
- **`mode=interlaced`.** Every buffer, progressive ones included, would be deinterlaced. That
  breaks progressive passthrough under mixed caps. Set for every stream, it would also
  deinterlace progressive caps and refuse DMABuf.
- **Pattern locking.** Already tried and reverted: the duplicates stayed, and progressive
  durations changed.
- **A DISCONT flag on the first buffer after each change**, as a probe in front of the filter
  could set it (emulated in the fixture). This resets the history at each change. It removes
  the duplicate progressive frames, so the old progressive-only assertion passed. But each
  interlaced run is then drained by the flush path of point 4. Short runs fall back to `vfir`
  and `linear`, and every two-frame run still emitted five buffers for four fields, with
  backward timestamps (18 outputs for 16 intervals again). It was not adopted, and the
  reproducer was tightened so that it fails this.

The defect is upstream. Its effect on rendered broadcasts is not yet measured. Film converted to
30 frames/s by 3:2 pulldown, with its whole-film frames flagged progressive, repeats P P I I P
every five frames, which is the pattern that triggers it. The wave 4 captures should show whether
the 480i channels do this.

### Upstream report draft

For the maintainer to file in the GStreamer issue tracker against gst-plugins-good's
`deinterlace`. It contains no device or broadcast data.

> **Title:** deinterlace: mixed-interlace input repeats and drops fields, and timestamps go
> backwards, with yadif and other methods that have latency
>
> **Version:** 1.28.2 and 1.28.7 (`gstdeinterlace.c` is identical in both); the logic is
> unchanged on `main`.
>
> **Steps:** `interlace field-pattern=2:3` gives `interlace-mode=mixed` buffers in a repeating
> P P I I P pattern. Only the I buffers carry `GST_VIDEO_BUFFER_FLAG_INTERLACED`.
>
> ```sh
> gst-launch-1.0 -v videotestsrc num-buffers=12 \
>   ! video/x-raw,format=I420,width=720,height=480,framerate=24000/1001 \
>   ! interlace field-pattern=2:3 top-field-first=true \
>   ! deinterlace method=yadif fields=all \
>   ! fakesink silent=false
> ```
>
> **Expected:** 21 buffers with increasing PTS. Each of the 9 progressive inputs is output once
> (duration 33.4 ms). Each of the 6 interlaced inputs is output as two fields of 16.7 ms, at its
> PTS and 16.7 ms later.
>
> **Actual:** 23 buffers, with five backward PTS steps. PTS in ms:
> 0, 33.4, 100.1, 116.8, 100.1, 116.8, 133.5, 150.1, 133.5, 166.8, 200.2, 266.9, 283.6, 300.3,
> 317.0, 300.3, 333.7, 367.0, 433.8, 450.4, 433.8, 483.8, 467.1.
> Input 2's fields carry input 3's PTS (100.1 and 116.8 ms). Progressive inputs 4 and 9 are
> output as two 16.7 ms fields and then again as 33.4 ms frames. Nothing is output at the PTS of
> interlaced inputs 7 and 12 (233.6 and 400.4 ms).
>
> A steady interlaced input (`framerate=60000/1001 ! interlace field-pattern=1:1`, 12 buffers,
> so 6 frames) shows the edge cases. It gives 14 buffers instead of 12. Frame 0's fields carry
> frame 1's PTS (33.4 and 50.0 ms), and frame 1 repeats them. The last four buffers are
> stamped 133.5, 183.5, 166.8 and 166.8 ms, where fields 10 and 11 belong at 166.8 and
> 183.5 ms. (A fixture that gives each field its own luma level shows that the last three
> buffers are all field 11.)
>
> **Analysis:** (points 1–4 above, with their 1.28.2 line numbers)
>
> **Suggested direction:** classify and timestamp from the field at `cur_field_idx`, not from the
> oldest history entry. Keep the `latency` older fields only as references, without emitting
> them again or counting them in `cur_field_idx` when the progressive branch pops them. Derive
> each field's PTS from its own buffer plus a field duration if it is the buffer's second field.

## Film cadence

Inverse telecine stays in V2.5's scope until the maintainer decides otherwise (decision 6 of the
[burndown plan](backlog-review-2026-12-27.md)). The upstream bug above matters to it:
telecined film flagged frame by frame is the most direct source of alternating progressive and
interlaced buffers.

## Remaining acceptance

Keep the following work visible under V2.5/#78:

- File the upstream report. Promote both ignored reproducers into the required suite once a
  GStreamer release fixes the element, or once Balun adopts a correction that satisfies them.
- Choose the path for interlaced H.264 decoded by VA-API on Linux.
- Exercise the actual decoder/playsink graph, including field-order changes,
  repeated-field and one-field flags, and film cadence. A raw-frame fixture does
  not prove decoder flag propagation or correct inverse telecine.
- Collect sanitized comparative 480i/1080i/720p captures and CPU/resource
  measurements on the packaged platform matrix. Synthetic test elapsed time is
  not a playback CPU benchmark or a visual-quality result.
- Decide GPU and film work from those measurements, retaining the existing
  one-stream, teardown, and native-failure boundaries.

[issue #78]: https://github.com/jm2/balun/issues/78

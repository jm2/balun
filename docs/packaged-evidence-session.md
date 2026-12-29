# Packaged evidence session

One session on the maintainer's hardware produces the evidence that wave 4 of the
[2026-12-27 burndown](backlog-review-2026-12-27.md) needs. It covers H4.3, V2.1, V2.2, V2.5,
V2.6, V2.10 and V2.11, which CI and the synthetic suites cannot close. Run every item on one
candidate build, in the order below, and record the results as
[Recording results](#recording-results) describes.

This checklist does not lower any acceptance bar. A record is ticked in [`task.md`](task.md) only
when its evidence passes and is written up; a failed or skipped item keeps it open.

## Before the session

- [ ] **Candidate build.** Run the canary on `main` (`gh workflow run canary.yml --ref main`) and
  confirm every job passes, including the Linux package and Flatpak decoder probes. Take every
  package from that run, or tag a release candidate and use the draft release. Note the commit.
- [ ] **Devices.** One HDHomeRun CONNECT or FLEX (ATSC 1.0), one PRIME with a lineup of 400 or
  more channels, and the HDHR5-4K for ATSC 3.0.
- [ ] **Platforms.**
  - Linux on Wayland and on X11.
  - macOS from the DMG.
  - Windows from the installer.
  - Android: the released APK on a phone and on a laptop, plus one Android 12–15 device if one
    is available.
- [ ] **Captures for V2.5.** 30 s transport-stream captures of a 480i MPEG-2, a 1080i MPEG-2, a
  1080i H.264 and a 720p H.264 channel. Keep them local; they contain broadcast content.
- [ ] **Logs.** Start Balun from a console. On Windows, use the `-Run` console build
  ([tune-timing.md](tune-timing.md#collecting-observations)).
  - For V2.1, use `RUST_LOG=off,balun::playback::timing=debug`. Its records carry no address,
    channel or device identifier.
  - For V2.5, use `RUST_LOG=off,balun::playback=info,balun::playback::timing=debug`, which adds
    the `pipeline playing` line. It also adds `tune requested`, which names each channel's
    DeviceID and guide number: remove those before sharing the log.

## V2.1: tune, switch and release budgets

On the CONNECT or FLEX and on the PRIME, on Linux and on one other desktop platform:

- [ ] **First frame.** Ten cold tunes per device. Record the median and the worst offsets of
  `video_decoder_output` and `video_frame_presented` from `requested`.
- [ ] **Switch.** Ten switches between two channels per device. Record the same phases for the
  successor, and the predecessor's release.
- [ ] **Release.** After Stop, after a switch, and after a failed tune, confirm the next tune
  starts without a busy refusal.
- [ ] **Usable-media deadline.** Tune a weak or unlocked channel. Record whether Balun fails it
  with "no usable media" after about 8 seconds, or whether the 10-second idle-read deadline
  ends it first. A normal channel must never reach the deadline.
- [ ] **Presented frame.** Confirm `video_frame_presented` appears on Wayland, X11, macOS and
  Windows. It proves a GTK paint, not when the compositor displays the frame.

Replace the "to be re-taken" row in
[compatibility-v0.1.md](compatibility-v0.1.md#tune-and-teardown-budgets) with the new figures.

## V2.2: rapid switching and large lineups

On the PRIME:

- [ ] **Ten presses.** Press `Ctrl+Page Down` (`⌘Page Down` on macOS) ten times within one
  second. Exactly one tune follows, and the device never answers 503. The timing log shows one
  `requested` after the burst.
- [ ] **Held frame.** While switching, the previous picture stays until the new channel's first
  frame, and never longer than 3 seconds. It clears at once on a failure and on Stop.
- [ ] **Frame copy cost.** Note any visible stall when a switch starts from a 1080 picture; the
  copy is made on the main thread.
- [ ] **Large lineup.** With 400 or more channels, scrolling and search stay smooth. A lineup
  refresh keeps the scroll position and the highlighted channel.
- [ ] **macOS shortcuts.** On the Mac, `⌘Page Down` and `⌘Page Up` (`Fn+⌘↓` and `Fn+⌘↑` on a
  laptop) step channels and `Ctrl+Page Down` does not. `⌘F` focuses search, `⌘R` refreshes,
  `⌃⌘F` and `⌘Return` enter and leave fullscreen, `Escape` leaves it, and `⌘Q` quits.
- [ ] **Shortcuts.** The step shortcuts and the arrow buttons work on every desktop platform and
  do nothing while a dialog is open.

## V2.5: deinterlacing

- [ ] **Live channels and CPU.** In Balun, tune a 480i MPEG-2, a 1080i MPEG-2, a 1080i H.264 and
  a 720p H.264 channel. For each, record the `pipeline playing` deinterlace line, visible combing on
  motion, and CPU use (`pidstat -u -p <pid> 5 12`).
- [ ] **Saved captures.** Balun plays only a tuner's HTTP stream, so it cannot open the captures
  from [Before the session](#before-the-session). Analyze them with `gst-launch-1.0`, and name
  the command that produced each recorded result.
  - H.264 (1080i and 720p): steps 3 and 4 in
    [deinterlace-evidence.md](deinterlace-evidence.md#interlaced-h264-through-va-api).
  - MPEG-2 (480i and 1080i): the lines below, which use the software decoder Balun prefers for
    MPEG-2 and Balun's deinterlace settings. Measure each with `/usr/bin/time -v`, and look at
    it once with `autovideosink` instead of `fakesink`. Repeat for the 1080i capture.

    ```sh
    SRC="filesrc location=sample-480i.ts ! tsdemux ! mpegvideoparse"
    gst-launch-1.0 $SRC ! avdec_mpeg2video ! fakesink sync=true              # decode only
    gst-launch-1.0 $SRC ! avdec_mpeg2video ! deinterlace method=yadif mode=auto \
      fields=all tff=auto locking=none ! fakesink sync=true                  # as Balun plays it
    ```

- [ ] **Interlaced H.264 on Linux.** Run the five steps in
  [deinterlace-evidence.md](deinterlace-evidence.md#interlaced-h264-through-va-api) on a machine
  with VA-API, then choose option A or C as its step 5 says.
- [ ] **Bypass on other platforms.** On macOS and Windows, record whether 1080i H.264 shows
  `output=interlaced` with GPU memory, which means it bypasses the deinterlacer.

## V2.6: translations and layout

- [ ] **German.** Use Balun in German throughout this session's desktop runs, including the
  device and channel sidebars, dialogs, failure pages, toasts and `balun-discover --help`.
- [ ] **One long-string locale.** Repeat the layout check in Russian or Polish. Look for clipped,
  overlapping or wrapped labels at the default and at the smallest window size.
- [ ] **Native review.** Where a native speaker is available, have them review that language's
  catalog. [localization.md](localization.md) lists which strings were machine-written.
- [ ] **Software centre.** The translated desktop entry and AppStream listing show up in one
  software centre.

## H4.3: accessibility

Use Balun's translated build for each of the following on the platform matrix: Orca on Linux,
VoiceOver on macOS, Narrator on Windows, TalkBack on Android.

- [ ] **Keyboard only.** Discover devices, select one, search channels, tune, step channels,
  change volume, go fullscreen and back, and stop, without a pointer.
- [ ] **Screen reader.** Each control, row and status page has a spoken name. The channel rows
  read their number and name, and the step buttons read their action.
- [ ] **Dynamic status.** Connecting, playing, failure and "no usable media" are announced
  without moving focus.
- [ ] **Focus recovery.** After a dialog closes, a failure, a lineup refresh or a device change,
  focus lands on a sensible control.
- [ ] **High contrast and large text.** Every control stays visible and labels stay readable.

## V2.10 and V2.11: Android

- [ ] **Released APK.** Install the release's APK on the phone and the laptop, and on the
  Android 12–15 device if available. Discover, tune and play; background playback keeps going
  after Home and with the screen locked.
- [ ] **Network changes.** Move between two Wi-Fi networks, and between Wi-Fi and mobile data.
  Tuner addresses learned through the old network expire within a few seconds, and a device
  reachable through the new one is found again. Subnet search stays unavailable
  ([why](../android/README.md#known-gaps)).

## Recording results

- Record no device ID, address, channel name or number, callsign, credential or network topology.
  [`scripts/hardware-validation-privacy.sh`](../scripts/hardware-validation-privacy.sh), the
  packaged validator's sanitizer, shows what it removes.
- Write results into [compatibility-v0.1.md](compatibility-v0.1.md), with the date, the
  candidate's commit, the platform, the device model and the pass or fail.
- Then tick only the records whose items all passed, update their "Landed" notes in
  [task.md](task.md), and close or comment on their issues.

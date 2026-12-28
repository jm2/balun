# Open-issue burndown — 2026-12-27

This assessment covers `main` at `96bb09d`: v0.3.0 (released 2026-12-23) plus two build updates.
It checks all 16 open issues and their comments against:

- the [ledger](task.md);
- the pull requests merged since September;
- the 69 CI runs after 2026-11-24;
- the code each issue names.

It adds no new physical-tuner or platform evidence. The ledger stays the record of status, and
nothing below checks a record.

## Progress at 2026-12-28

Waves 0–3 and the code parts of wave 5 are in [#307], a draft pull request from
`claude/trusting-goodall-4awz6u`. Nothing below is on `main` until it merges. Merge it without
squashing or rebasing: the security review names commit `297baed`. No ledger box is checked yet.
The evidence comes from wave 4.

| Wave | State | Left |
| --- | --- | --- |
| 0 | Done. The rerun of `main` passed. #264 is closed. The #275 triage is [on the issue](https://github.com/jm2/balun/issues/275): no security fix was found in the six changes, so no security release; they ship with the next release, and Android keeps FFmpeg 9.0.3 until the 9.1 Meson port configures (#295). The issue edits are applied, except #91, #184 and #186 (decision 2). | — |
| 1 | In #307: `package.yml`, a weekly `canary.yml` with no attest, sign or publish rights, shared MSYS2 and Flatpak setup, the release Flatpak in CI's pinned image, and the Debian, RPM, Arch and Flatpak decoder probes. | The canary's first run, after merge: GitHub runs scheduled and dispatched workflows only from the default branch. The probes decode only the MPEG-2 fixture; H.264, AC-3 and AAC are found, not decoded, because the repository has no fixture in those formats ([support](support-v0.1.md#codecs)). |
| 2 | In #307. #306's cause was feeder timestamps taken before `appsrc` played, now fixed. `BALUN_REQUIRE_GST_FACTORIES=1` turns a missing factory into a failure, and CI sets it. The production backend runs display-free with injected sinks, and `HeadlessBackend` is gone. `live_hardware.rs` runs through the session. | `packaged_probe.rs` keeps its own `DecoderRankGuard` and `prefer_software_mpeg2_decoders` (Windows production code), with no comment saying why. |
| 3A | In #307: both sidebars, the device-search notices, CLDR plural forms, `balun-discover` (its `key=value` records stay English), and the desktop and AppStream translations, in all 13 locales. | Native review of the machine-written text, and long-string layout, in wave 4. |
| 3B | In #307: V2.1's decoder-output and presented-frame phases and the 8-second usable-media deadline; V2.2's keyed lineup diff, channel up/down with a 500 ms settle, and a 3-second last-frame hold. | V2.1 budgets in wave 4. V2.3 waits for them. |
| 3C | In #307, differently from the plan: Android polls the interface inventory once a second and offers no readiness, so subnet search stays off. Polling cannot see a change of route alone ([gap](../android/README.md#known-gaps)). | Decision: accept the gap, or add a `ConnectivityManager` route signal. |
| 3D | In #307: the mixed-cadence failure is an upstream `deinterlace` bug, and a [report is drafted](deinterlace-evidence.md#upstream-report-draft). The log says when interlaced video bypasses the deinterlacer. | Filing the report. Choosing an [interlaced H.264 option](deinterlace-evidence.md#interlaced-h264-through-va-api) after the wave 4 captures. Decision 6. |
| 4 | The [checklist](packaged-evidence-session.md) is written. | The session itself, on the maintainer's hardware. |
| 5 | In #307: H3.4's refreshed [review](security-review-v0.1.md), and H2.3's mismatch test, which CI runs, with `release.yml` using the tested script. | H3.4 is checked after merge. H2.2, H1.3, H1.4 and H2.4 wait on decision 2; H2.1 on signers. |

Found and fixed while doing this: on Windows and macOS an accepted socket keeps the listener's
nonblocking mode, so the fake device, the packaged probe's fixture server and the playback test
server spun instead of waiting. Two fake-device test groups took their locks in opposite orders.

Decisions 3 and 4 below were built with their defaults: V2.2 landed before the V2.1 budgets, and
`balun-discover` and the desktop and AppStream metadata are translated. Decisions 2, 5, 6 and 7
are open, and the work added these:

- Android subnet search, as in wave 3C.
- Whether the RPM should fail its probe because `openh264dec` cannot decode interlaced H.264
  ([support](support-v0.1.md#codecs)).
- H.264, AC-3 and AAC fixtures for the package probes.
- The defaults: `Ctrl+Page Up/Down`, the 500 ms settle, the 3-second hold and the 8-second
  deadline ([playback](playback.md)).
- From the security review: support only 0.3.x ([SECURITY.md](../SECURITY.md)), a named approver
  for the four exceptions that have none, and whether to open issues for Android device-to-device
  transfer and the missing controller-exit notice ([follow-ups](security-review-v0.1.md#follow-ups)).

After #307 merges: #306 closes with it, and #163 can close. #177 can close once the canary has
run, and #174 then too, unless the missing fixtures should block it. #74, #78, #188 and #64's
V2.11 part follow wave 4. #275 closes at the next release.

## Summary

- **16 open issues and no open pull requests.** The ledger reads 46/62. Its 16 open records fall
  under 11 of the issues. The other five (#275, #264, #163, #174, #177) are not ledger records.
- **`main` is red.** The latest CI run on `96bb09d`
  ([52109766525](https://github.com/jm2/balun/actions/runs/52109766525)) failed in Linux
  desktop. In `fake_device_production_session_tunes_switches_and_releases_the_tuner`, the finite
  channel did not fail within its 10-second bound (`src/playback/fake_device_e2e.rs:284`, called
  from line 640). The pull request's own run passed that job, so this is a flake, now tracked
  as [#306].
- **Several issues describe work that has since moved on:**
  - #183 and #185 are titled "paused". The maintainer resumed both on 2026-12-12, and #292
    landed tag-run releases and provenance.
  - #284 (in v0.3.0) met two of #174's three acceptance criteria.
  - #285 landed diagnostics for #264. The flake has not recurred in the 69 runs after 2026-11-24.
  - The three bugs #188 says to fix first (#164, #165, #169) are all closed.
  - #91, #184 and #186 were deferred "until after the P4.1 packaged hardware pass". P4.1 closed on
    2026-10-24 (#182), so these deferrals no longer have a trigger.
  - `task.md` still says "Last audited: 2026-09-17", and its Current focus section describes the
    v0.2.0 window.
- **#275 is a release trigger.** The Bundled libraries workflow closes it once a release records
  the new versions.
- **The remaining work is of two kinds:**
  - Code that can start now: #177, #174, #163, #74, parts of #63, V2.11 in #64, and the VA-API
    H.264 path in #78.
  - Evidence that only the maintainer's hardware can produce: H4.3, the V2.1 budgets, the V2.5
    captures and V2.10's released-APK check. Batch these into one packaged session (wave 4).

## Status by issue

Sizes count implementation only: S is up to a day, M two to four days, L one to two weeks.
Evidence sessions are extra.

| Issue | Ledger | Landed | Left | Blocked by | Size |
| --- | --- | --- | --- | --- | --- |
| [#275] Bundled libraries changed | — | The daily drift check. v0.3.0 bundled GStreamer 1.28.10 and GLib 2.90.3. | Six libraries moved since v0.3.0. Homebrew: dav1d 1.6.0, faad2 2.12.1. MSYS2: FFmpeg 9.1-4, GLib 2.90.3-2, HarfBuzz 15.2.0-3. Android upstream: FFmpeg 9.1. | Advisory triage. FFmpeg 9.1's Meson port does not configure yet (#295). | S + release |
| [#264] Windows ARM64 paced-retry flake | — | #285: the hook times only sends the OS accepted, and the responder blocks and records its errors. | Nothing reproducible: no recurrence in the 69 CI runs after 2026-11-24. | — | Close |
| [#163] Playback tests pass silently | — | Shared `src/playback/test_support.rs`. A display-free test of the PAUSED hold (`HeadlessBackend`, `session.rs:2856`). | 39 silent returns in 28 tests, and no switch makes them fail. `GstreamerBackend` hard-codes `gtk4paintablesink` (`session.rs:865`), so only three Weston-gated tests run it. `HeadlessBackend` is a copy that skips audio, the bus watch, media observation, timing and quarantine. The helpers have 3–4 copies each. `live_hardware.rs` builds its own playbin. | — | M |
| [#174] Packages don't guarantee broadcast decoders | — | #284: dropped the dead Flatpak extension; the RPM recommends `gstreamer1-plugin-openh264`. | Per-package decoder probes for MPEG-2, AC-3, AAC and H.264. `validate-bundle-runtime.sh` still installs with `--no-related` and checks seven structural factories. | Deb, RPM and Arch packages are built only at release time (#177). | M |
| [#177] No release dry run or canary | — | Android builds in a reusable workflow (`android.yml`). | A canary that builds every artifact without attesting or publishing. The MSYS2 package lists are duplicated (`ci.yml:667`, `release.yml:443`). Release builds the Flatpak with the runner's apt flatpak; CI uses the pinned gnome-50 container. | — | L |
| [#187] Refresh the security evidence | H3.4 | #111, #125; the Android and provenance sections. The Follow-ups list is current. | One consolidated pass at a fixed commit. Add #148, #156, #166 and #172, none of which the review mentions. Fold the dated appendices (729 lines) into current guarantees with test links. | Best after waves 1–2, so it can cite the new gates. | M |
| [#188] Validate packaged accessibility | H4.3 | #164, #165 and #169 are fixed. | Record keyboard, screen reader, dynamic status, focus recovery, high contrast and large text on each packaged platform. | About 85 strings are still English, accessible labels included (#74). Needs the maintainer's hardware. | M prep + session |
| [#186] Contain native archive inspection | H2.4 | Member preflight for RPM, Debian and Arch (#121, #128, #135). | Parser isolation and extraction budgets. | Decision: the deferral trigger has passed, and the review advised freezing, since the inspected archives are the project's own. | Decision |
| [#185] Attach build provenance | H2.3 | #292: every release file is attested and verified before the draft. | Native build-input identity, which needs H2.2. An automated test that a mismatched source or payload is rejected. | H2.2, for the identity part only. | S (test) |
| [#184] Pin release build inputs | H2.2 | Containers, lint closures, coverage wheels, the Flatpak generator lock (#139) and the release compiler (#141). | Native packages, runner images, the Flatpak runtime and Rust digests. Pinned digests never refresh. Pinned images are followed by `apt-get update` / `pacman -Syu`. | Decision: the deferral trigger has passed; is the remaining scope proportionate? | M–L |
| [#183] Enforce release source identity | H2.1 | #292: a release runs on its annotated tag, whose commit must be on `main`, with tested rejection paths. | Trusted signers, and signed tags. | The maintainer designates signers. | Decision |
| [#91] Inventory native runtimes; advisory response | H1.3, H1.4 | The portable join and CycloneDX output (#112, #114). A macOS ledger bound to the reopened DMG (#115–#117). APK licences (#295). The daily drift alert, which is not H1.4. | Catalog assembly. Windows, Linux/Flatpak and Android adapters. Attaching inventories to releases. An advisory policy, exercised on an affected-version fixture. | Decision: the deferral trigger has passed. | L |
| [#78] Improve deinterlacing quality | V2.5 | YADIF policy. #277: MPEG-2 decodes in software everywhere, which fixes combing on GPU decode. `video_decoder=` in the `pipeline playing` log. | On Linux, interlaced H.264 decoded by VA-API into DMABuf bypasses the deinterlacer. The mixed-cadence reproducer is still `#[ignore]` (`deinterlace.rs:397`). Captures, CPU/GPU use, film cadence and per-platform logs. | Captures need the maintainer's hardware. | M code + evidence |
| [#74] Localize the interface | V2.6 | 13 catalogs with 129 keys; tests for parity, fallback and a German launch. The player, dialogs, startup and subnet-search copy. | About 85 distinct English strings: channel sidebar 36 (it never calls `t!`), device sidebar 42, window toasts 14, device-row subtitle 2. No plural rules (`objects.rs:38-45`; `at most %{requests} requests`). `balun-discover` is untranslated. No desktop or metainfo translations. Layout and translation quality are unreviewed. | — | L (four PRs) |
| [#64] Android, Google TV and iOS/tvOS ports | V2.7, V2.10, V2.11 | The v0.3.0 preview APK (arm64 and x86_64). Phone, laptop and emulator runs of development builds. | V2.10: no released APK has been tested yet. V2.11: nothing watches network changes on Android (`discovery/changes.rs:315` covers Linux, macOS and Windows only), so subnet search is off. V2.7: GTK-free TV, iOS and tvOS feasibility. | V2.10 needs the maintainer's hardware; V2.7 needs a scope decision. | S / L / L |
| [#63] Faster tuning and switching | V2.1, V2.2, V2.3 | 15 tune phases, including sink-buffer and paintable proxies (`tune_timing.rs`, `media_observation.rs`). An unchanged lineup no longer replaces its rows (`channel_sidebar.rs:287`). A superseded tune's response is aborted. | V2.1: decoded and presented frame times, a usable-media deadline, and re-taken packaged budgets. V2.2: there is no channel up/down action and no coalescing; the picture clears on every switch (`player_view.rs:364`); any change replaces every row; no 400-row test. V2.3: no reuse prototype; the `buffering` flag stays set; no multiqueue tuning. | The V2.1 budgets need the maintainer's hardware. The ledger orders V2.2 and V2.3 after V2.1. | L+ |

## Plan

### Wave 0 — hygiene (about a day, mostly issue edits)

1. Make `main` green. Rerun the failed run, and file one issue for the fake-device end-to-end
   flake, with the assertion and the run link.
2. Triage #275. For each of the six changes, read its changelog or advisory and decide whether it
   fixes something a stream reaches. If one does, cut v0.3.1 for macOS and Windows. Leave
   Android's FFmpeg at 9.0.3 until the 9.1 Meson port configures, and note that in #275.
3. Close #264, pointing to #285. A recurrence now shows which side lost the request; reopen it
   with that output.
4. Correct the issue text, using the proposed edits below.
5. In `task.md`, update the audit date and the Current focus section, and link this plan.

### Wave 1 — release confidence: #177, then #174

Release is still the first time the Debian, RPM and Arch packages are built. A weekly canary
catches packaging breaks before a release does. #174's probes also need those packages, which
only `release.yml` builds today.

1. Move the build jobs (`build`, `flatpak`, `macos`, `windows`, `linux-deb`, `linux-rpm`,
   `linux-arch`, `android`) into a reusable `package.yml`, as `android.yml` already is.
   - `release.yml` calls it after `prepare`.
   - A new weekly, dispatchable `canary.yml` calls it on `main`. It has no `id-token`, no
     `contents: write` and no `android-release` environment, so it cannot attest, sign or
     publish.
   - `release-source.sh` stays on the release path only.
2. Share the MSYS2 package lists and the Flatpak generator install between CI and release, in
   one script or composite action. Build the release Flatpak in CI's pinned container.
3. Add #174's decoder probes to the package checks:
   - Each Linux package, installed in a clean container (Debian sid; Fedora 44 with the Cisco
     repo; Arch), must provide an MPEG-2, AC-3, AAC and H.264 decoder, and decode a short
     fixture with each.
   - The Flatpak gets the same check, with its related refs (`codecs-extra`) installed.
   - The Windows and macOS `--probe-playback` sets should cover the same four.
4. Close #177 and #174.

### Wave 2 — trustworthy tests: #163 and the flake

1. Add a helper in `test_support.rs` that requires a factory. With
   `BALUN_REQUIRE_GST_FACTORIES=1` it fails; otherwise it prints a visible skip. Replace the 39
   silent returns with it, and set the variable in the Linux desktop, macOS and Windows lanes,
   which install every plugin.
2. Let `GstreamerBackend` take its video sink, so a test can pass `fakesink`. Then drive the
   real backend in the display-free test, replacing `HeadlessBackend`, so audio, the bus watch,
   media observation, timing, mute before NULL and quarantine are all covered.
3. Keep one copy of each duplicated helper (`DecoderRankGuard`, `prefer_software_mpeg2_decoders`,
   `native_error_summary`, `mpeg2_decoder_available`) in `test_support.rs`. The copies in
   `packaged_probe.rs` are Windows production code: share them through a non-test module, or keep
   them and say why.
4. Build `live_hardware.rs`'s pipeline through the production session, with the PAUSED hold and
   `configure_playbin_*`.
5. Find the cause of the wave 0 flake. Do not just lengthen the bound.

### Wave 3 — user-facing work (independent PRs, which can run in parallel)

**A. #74 (V2.6), in four PRs:**

1. Channel sidebar: the search placeholder, status pages, tooltips, accessible labels and lineup
   failure copy. Build each row's accessible label from a catalog template, not from English
   words joined by commas.
2. Device sidebar, plus the device-row subtitle with plural rules for tuner and address counts.
   Choose the plural mechanism first: Polish and Russian need `few` and `many`, while Japanese,
   Korean and Chinese have one form.
3. Window toasts, the hostname-resolution and exact-search copy, and the
   `at most %{requests} requests` plural.
4. `balun-discover`'s user-facing output (or a decision that the CLI stays English, recorded in
   #74). Desktop `Name[xx]` and `Comment[xx]`, and metainfo `xml:lang`, with a check that they
   stay in step with the catalogs.

Translation quality and long-string layout are checked in wave 4. V2.6 can be checked off after
that.

**B. #63 (V2.1, then V2.2):**

1. V2.1 code: add decoder-output and presented-frame phases, and a usable-media deadline that
   fails a tune whose bytes trickle in without producing frames. The budgets are re-taken in
   wave 4.
2. V2.2, one slice at a time. Each slice keeps one-stream ownership and joined release under
   test.
   - Keyed lineup diff by `ChannelKey`, with a 400-row test. It does not touch tuning (see
     decision 3).
   - Channel up/down actions, which do not exist yet, with a settle window: the channel number
     updates at once, and only the channel the user stops on is tuned.
   - Last-frame hold. Show a copied texture of the predecessor's last frame, not its live
     paintable, so a failed teardown still cannot leak frames (the rule at
     `player_view.rs:362`). Clear it on failure or Stop.
3. V2.3 waits for wave 4's measurements: a reuse prototype (a generation-keyed URI handler and
   `instant-uri`) compared with the baseline.

**C. #64 (V2.11):** add an Android network-change source. Rust's `target_os = "android"`
excludes the Linux netlink source, so nothing observes changes on Android today. Feed
`ConnectivityManager` callbacks through the existing Java code into V2.8's change semantics,
then turn subnet search on.

**D. #78 (V2.5 code):**

- Choose the path for interlaced H.264 on Linux: software H.264 for interlaced streams, or VA-API
  post-processing into system memory.
- Fix the mixed-cadence failure behind the ignored reproducer, or report it upstream if it is a
  GStreamer bug.
- With maintainer agreement, drop film cadence (IVTC) from V2.5 unless captures show bobbed
  3:2 material.

### Wave 4 — one packaged evidence session (maintainer hardware)

The step-by-step checklist is [packaged-evidence-session.md](packaged-evidence-session.md).

Prepare one checklist and one candidate build, so a single pass on Linux (Wayland and X11), macOS,
Windows and Android covers:

- **H4.3:** keyboard-only use; a screen reader (Orca, VoiceOver, Narrator, TalkBack); dynamic
  status; focus recovery; high contrast; large text. Run this after wave 3A, so the labels are
  translated.
- **V2.6:** German, plus one long-string locale, for layout. A native-speaker review where one is
  available.
- **V2.1:** first-frame, switch and release budgets on one CONNECT or FLEX and one PRIME.
- **V2.2:** ten presses within a second against a PRIME give one tune and no HTTP 503; a
  400-channel lineup scrolls and searches smoothly.
- **V2.5:** sanitized 480i MPEG-2, 1080i MPEG-2, 1080i H.264 and 720p captures, and CPU use.
- **V2.10:** the released APK on the phone and the laptop, plus one Android 12–15 device if one
  is available.

### Wave 5 — assurance, as the maintainer decides

1. **H3.4 (#187):** after waves 1–2, refresh the security evidence at one fixed commit.
2. **H2.3 (#185):** add the automated mismatch test now. Native build-input identity waits for
   H2.2.
3. **H2.2 (#184):** if it continues, first add a scheduled refresh for the pinned container
   digests (Dependabot does not update `jobs.<job>.container`), then pin packages as the
   [remaining scope](build-input-pins.md) lists. Otherwise, record it as a beta item.
4. **H1.3 and H1.4 (#91):** the wave 1 canary is the natural place to emit each artifact's
   inventory. Attach it at release, then write the advisory policy. #275's drift alert is an
   input to that policy, not the response.
5. **H2.4 (#186):** close it as out of scope while the only archives inspected are the project's
   own. Or keep it deferred with a named trigger, such as inspecting third-party archives.
6. **H2.1 (#183):** stays open until signers are designated.

## Decisions for the maintainer

1. **#275:** cut v0.3.1 now as a security release, or let the six changes wait for the next
   feature release?
2. **#91, #184, #186:** their deferral ended with P4.1 on 2026-10-24. Resume them, defer them to
   a named trigger such as beta, or close #186?
3. **#63:** may the keyed lineup diff (V2.2) land before the V2.1 budgets are re-taken? It does
   not touch tuning.
4. **#74:** should `balun-discover` be translated, or stay English? Are the desktop and metainfo
   translations part of V2.6?
5. **#64:** is V2.7 (GTK-free Google TV, iOS and tvOS) still in scope now that Android ships
   through GTK (2026-12-11)? If so, split it into its own issue, so #64 can close with V2.10
   and V2.11. If not, record that and drop it from #64.
6. **#78:** drop film cadence from V2.5 unless evidence shows it is needed?
7. **Wave 4:** when is the hardware session, and on which devices (CONNECT or FLEX, PRIME,
   Android 12–15)?

## Proposed issue edits

Applied on 2026-12-27, except #91, #184 and #186, which wait for decision 2. The flake is
[#306].

- **#183:** retitle to "Ledger H2.1: Enforce release source identity (tag signing paused)".
  Comment that #292 landed tag-run releases with rejection tests; trusted signers remain.
- **#185:** retitle to "Ledger H2.3: Attach build provenance". Comment that #292 attests and
  verifies every release file; native build-input identity (H2.2) and a mismatch test remain.
- **#174:** comment that #284 fixed the Flatpak extension and the RPM recommendation. Only the
  per-package decoder probes remain, planned with #177.
- **#264:** close, as in wave 0.
- **#188:** comment that #164, #165 and #169 are fixed. The remaining prerequisite is #74's
  sidebar and toast copy.
- **#187:** comment that the Follow-ups list is current, and that #148, #156, #166 and #172 still
  need entries.
- **#91, #184, #186:** comment with the answer to decision 2.
- **New issue:** the fake-device end-to-end flake on `main` ([#306]).

## Ledger outlook

Suppose waves 0–4 land and the evidence session passes. Then H4.3, V2.1, V2.2, V2.5, V2.6, V2.10
and V2.11 can be checked off, and H3.4 after wave 5: 54/62.

The other eight are V2.3, which follows the measurements, and V2.7, H1.3, H1.4 and H2.1–H2.4, which
are assurance work or wait on decisions.

On the issue side:

- Waves 0–2 close #264, #177, #174 and #163, and #275 at the next release.
- Waves 3–4 close #74 and #188, and #78 and #64 if decisions 5 and 6 go that way.
- #63 stays open until V2.3.

[#63]: https://github.com/jm2/balun/issues/63
[#64]: https://github.com/jm2/balun/issues/64
[#74]: https://github.com/jm2/balun/issues/74
[#78]: https://github.com/jm2/balun/issues/78
[#91]: https://github.com/jm2/balun/issues/91
[#163]: https://github.com/jm2/balun/issues/163
[#174]: https://github.com/jm2/balun/issues/174
[#177]: https://github.com/jm2/balun/issues/177
[#183]: https://github.com/jm2/balun/issues/183
[#184]: https://github.com/jm2/balun/issues/184
[#185]: https://github.com/jm2/balun/issues/185
[#186]: https://github.com/jm2/balun/issues/186
[#187]: https://github.com/jm2/balun/issues/187
[#188]: https://github.com/jm2/balun/issues/188
[#264]: https://github.com/jm2/balun/issues/264
[#275]: https://github.com/jm2/balun/issues/275
[#306]: https://github.com/jm2/balun/issues/306
[#307]: https://github.com/jm2/balun/pull/307

# Changelog

All notable changes to Balun are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Network-change detection on Android: Balun checks the device's network addresses once a second,
  and tuner addresses found through one that is gone expire. Subnet search stays unavailable there.
- Channel up and down: the arrows in the channel header, or `Ctrl+Page Up` and `Ctrl+Page Down`
  (`⌘` on macOS), step through the channel list. A quick run of presses tunes only the channel you
  stop on, so it no longer uses up the tuner's streams on the way.
- On macOS, `⌃⌘F` and `⌘Return` also toggle fullscreen, since macOS keeps `F11` for Show Desktop
  by default, and the Refresh tooltip names `⌘R` instead of `F5`.

### Changed

- The playback log says when interlaced video reaches the screen without deinterlacing, as
  hardware-decoded H.264 on Linux can.
- The channel and device lists, their status pages, and the device-search notices are
  translated into all thirteen languages, and counts such as tuners and addresses use each
  language's plural forms. The new translations still need review by native speakers.
- `balun-discover` help and messages, and Balun's app-menu entry and software-center listing, are
  translated into all thirteen languages; the tool's report lines stay English for scripts.
- A changed channel lineup updates only the channels that changed, so a long channel list keeps
  its scroll position and highlighted channel.
- Switching channels keeps the previous channel's last picture on screen until the next channel
  shows its first frame, instead of going blank, for up to three seconds.
- A channel that sends data but no picture or sound within eight seconds now stops with a
  message and frees the tuner, instead of staying on "Connecting". The new message's
  translations still need review by native speakers.
- Each release checks that the Debian, RPM, and Arch packages, installed on a clean system, and the
  Flatpak bring MPEG-2, H.264, AC-3, and AAC decoders, and that the MPEG-2 decoders play a test
  stream.

### Fixed

- On macOS, screen readers announce the Command shortcuts of channel search and Refresh instead of
  Control ones.
- Playback no longer sometimes freezes a moment after it starts. The freeze also kept a stream
  that then ended from being reported as unavailable.

## [0.3.0] — 2026-12-23

### Added

- A preview Android package: one APK for arm64 and x86_64, Android 12 or later. A channel keeps
  playing after Home or with the screen locked, until a call, its notification, or Android's media
  controls stop it. It includes the licences of the libraries and Rust crates inside it.
- The daily check for updates to the native libraries also follows upstream releases of the
  libraries in the Android package that a stream reaches.

### Fixed

- The player's status text shortens in a narrow window instead of cutting off the controls.
- The channel list no longer stays empty after selecting a device whose lineup loads very quickly.
- The Fedora RPM recommends `gstreamer1-plugin-openh264`, Fedora's only software H.264 decoder.
- The Flatpak no longer asks for an FFmpeg extension that Flathub doesn't publish. Its decoders come
  from the runtime's `codecs-extra` extension, as before.
- Narrow windows show one page at a time instead of squeezing the device and channel lists side by
  side.
- Going back to Devices in a narrow window is no longer undone when the channel list loads or the
  devices refresh.

### Changed

- Updated Rust dependencies (`tokio`, `gtk4`, `if-addrs`, `windows-sys`, `tracing-subscriber`,
  `getrandom`, and others).

### Security

- Every release file has GitHub build provenance naming the release tag and its commit. Check one
  with `gh attestation verify FILE --repo jm2/balun`. Releases run only from a tag on `main`.
- Updated `serde_json` for RUSTSEC-2026-0649 and RUSTSEC-2026-0650, and replaced yanked `serde`
  1.0.229.
- Bundled GStreamer 1.28.10 (fixing CVE-2026-125674 in the MPEG-TS parser and other advisories) and
  GLib 2.90.3 (fixing CVE-2026-86469 and CVE-2026-140063) across the macOS, Windows, and Android
  packages, and updated the Android package's Expat (2.11.0), PCRE2 (10.50), libjpeg-turbo (3.2.2),
  and Pango (1.59.0).

## [0.2.5] — 2026-12-06

### Fixed

- Lines across anything moving on 1080i and 480i MPEG-2 channels when the GPU decodes the video.

### Changed

- Updated blake3 and ipnet.

## [0.2.4] — 2026-12-01

### Security

- The macOS package bundles Homebrew's current libraries. 0.2.3's carried FFmpeg 9.0.2, GTK
  4.24.1, and HarfBuzz 15.1.0 from the build machine's snapshot, though newer versions were out.
- The macOS and Windows packages bundle GLib 2.90.2, which fixes CVE-2026-102038 (argument
  injection when GLib starts a program on Windows), a stack buffer overflow in GRegex, and
  memory-safety bugs in GDBus, and GTK 4.24.2, which fixes a use-after-free and other
  memory-safety bugs in its CSS parser.
- Daily checks for advisories against the dependency locks and for updates to the native
  libraries in the macOS and Windows packages.

### Changed

- Updated crc32fast, and the release toolchain to Rust 1.100.1.

## [0.2.3] — 2026-11-23

### Fixed

- Two running copies of Balun overwriting each other's remembered tuners.
- A briefly locked settings file turning off saving until restart; saves now retry first.

### Changed

- Updated nix, zeroize, and other Rust dependencies, and the release toolchain to Rust 1.100.

### Security

- Updated `url` to 2.5.9 for RUSTSEC-2026-0592, a stack overflow on nested `blob:` URLs.

## [0.2.2] — 2026-11-12

### Changed

- Updated Tokio to 1.54.1 and other Rust dependencies.

### Security

- CI fails on any known advisory in the npm and Python tool locks, not just `Cargo.lock`.
- Cleared a high-severity re2js advisory in the Markdown lint tools; the app never included it.

## [0.2.1] — 2026-10-24

### Fixed

- A tuner seen on two network interfaces disappearing when one of them goes down.
- One malformed channel row hiding the whole lineup; such rows are now skipped and counted.
- Hong Kong, Macau, and Singapore Chinese, and any language after an unsupported first preference,
  falling back to English.
- The player header showing English "Playback failed" in every language after a stop failure.
- F5, Ctrl+R, and F11 acting behind open dialogs; search and refresh now use ⌘ on macOS.
- Text containing `&` or `<` blanking or garbling banners, notices, and status pages.
- Discovery errors blaming redirects for any HTTP status, duplicate IPv6 probes on one network, and
  a malformed deprecated tag rejecting a tuner's reply.
- The Windows installer offering "Launch Balun" only to silent installs and upgrades, and upgrades
  leaving behind files a newer version removed.
- Software centers listing Balun as needing an Internet connection and a 768 px display.
- The Debian package description containing the entire README, and its maintainer having no address.
- The macOS app declaring macOS 13 support while its bundled libraries need macOS 15.

## [0.2.0] — 2026-09-25

### Added

- Search a private subnet (/23 to /32) for tuners, confirmed before every search.
- Remember device in a discovered tuner's right-click menu, saving it like a tuner added by address.
- Native network-change detection on macOS and Windows, as on Linux.
- Translations in thirteen languages, chosen from the system locale, for most of the interface.
- Fedora COPR, AUR (`balun`, `balun-bin`, `balun-git`), and winget (`jm2.Balun`) packages.

### Changed

- `balun-discover --approved-range` follows the subnet-search limits: /23 to /32, 30 seconds.
- Settings live in a private profile and show a notice when they cannot be saved.
- Hardened builds and packages: pinned build containers and tools, and bounded checks of every
  Linux, macOS, and Windows package before upload.

### Removed

- Route-table tunnel discovery (Search routes behind your tunnel) and `balun-discover --providers`;
  use Search a subnet or Find device by address instead.

### Fixed

- Routine IPv6 address refreshes on Linux cancelling device searches every few seconds.
- A remembered device not being tried again after its startup search was interrupted.
- Losing one IPv6 address, such as a rotated temporary address, removing IPv4 tuners or stopping
  playback.
- Keyboard focus, scroll position, and an open device menu resetting when the device list updates.
- Reload channels losing the highlighted channel.
- A stream that ends before sending data staying on "Connecting…" until Stop.
- A stream that ends mid-playback returning to the idle page instead of reporting the channel
  unavailable.
- Channels with teletext or DVB subtitles failing without those decoders, and burned-in subtitles.
- Discovery stalling when a tuner's address moves to another tuner or one tuner reports a bad count,
  and re-probing the playing tuner stopping playback.
- Tuner and channel names with ampersands or markup-like text displaying incorrectly.
- Slow hostname lookups delaying window close.
- Device errors and playback logs carrying device-supplied text.
- Settings failing to load from a folder writable by your user-private group.
- macOS builds requiring Homebrew's unavailable FDK AAC plugin.

## [0.1.1] — 2026-09-05

### Fixed

- Missing icons in macOS development builds and application bundles.
- MPEG-2 playback failing with a VideoToolbox internal error on macOS.
- Missing volume and mute support in the macOS playback plugin bundle.
- GTK 3 and Python plugin warnings during macOS development launches.
- The Quit menu and Command-Q failing to close the application cleanly.
- The missing About dialog, now matching Tributary across all platforms.
- Lowercase application names in the native macOS About and Quit menus.
- The Devices header being cut off beside macOS window controls.

## [0.1.0] — 2026-09-05

### Added

- **HDHomeRun discovery** — Find tuners on every attached interface with IPv4 broadcast and IPv6
  multicast, probe one exact address or hostname (resolved to at most four unicast addresses) for
  a tuner behind WireGuard or another routed link, and enumerate one approved private range no
  wider than `/24` from the diagnostic.
- **Remembered devices** — A tuner found by address or hostname is remembered once it answers and
  probed again at the next launch, up to 32 entries, once the launch discovery settles;
  right-click a listed device to forget its entry. Hostnames stay remembered by name when multiple
  addresses answer and across startup rediscovery, without persisting their resolved addresses.
- **Stable device and channel identity** — One validated DeviceID per tuner even when it answers
  at several addresses, stale addresses that expire independently, and lineups that are never
  merged across devices.
- **Device inspection and lineups** — Identity-checked `discover.json` and `lineup.json` from the
  responder that answered, with strict size, time, redirect, and credential limits. **Reload
  channels** retries failures or fetches lineup changes directly from the selected device.
- **GTK 4 / libadwaita desktop** — An adaptive window with a device sidebar, a per-device channel
  sidebar with favorite, HD, and protected badges, channel search, a favorites-only filter, and a
  live-TV pane; one local discovery runs at launch, and window size and maximized state are
  remembered.
- **Live channel playback** — Click or press Enter on an unprotected channel. A generation-owned
  `playbin3` session renders through `gtk4paintablesink`, starts its live clock only once the
  first stream bytes arrive, settles the previous tune before the next, and tears down in bounded
  time.
- **Application-owned stream transport** — GStreamer receives only the constant `appsrc://balun`
  URI; Balun's own HTTP client, with proxies, redirects, Referer, and DNS disabled, fetches the
  MPEG-TS stream (ADR-0001).
- **Playback controls** — Stop, a volume slider, an independent mute toggle, and fullscreen with
  `F11` and `Escape`; volume and mute carry across channel changes.
- **Software deinterlacing** — Adaptive YADIF at full field rate for interlaced SD and HD video,
  with automatic field order and progressive passthrough; diagnostics report the method and
  negotiated output frame rate. GPU deinterlacing and inverse telecine remain deferred.
- **Playback idle inhibition** — Request that the display and computer stay awake while playing
  or buffering, and release the request on Stop, failure, replacement, or close.
- **Playback errors that name the device and channel** — Failures reduce to fixed messages (no
  tuner available, channel unavailable, stream rejected, device unavailable, missing codec,
  protected channel, internal error) that name the tuner and channel but never a stream URL or
  `DeviceAuth`; a missing decoder is named from a closed list such as AC-4 audio or HEVC video.
- **Discovery feedback** — Every address search shows a searching notice and then a result notice
  for a reply, no reply, failure, stop, or replacement, and routed-discovery failures name their
  topology-safe reason.
- **Keyboard navigation and accessibility** — Tab order across the three panes, arrow-key item
  navigation, Enter and Space activation, `Ctrl+F` for channel search, and accessible roles and
  names for assistive technologies.
- **Network-change handling (Linux)** — Adapter, address, and route changes cancel any routed
  scan, expire addresses seen only through a lost interface, keep devices with another valid
  address, and show a brief notice; nothing rescans on its own.
- **Route-table-derived tunnel discovery (Linux)** — **Search routes behind your tunnel** proposes
  a bounded private-address scan from the active tunnel route, asks for approval once per route
  set with the address count and packet budget, and **Forget routed approvals** revokes it.
- **Windows local discovery** — Each network is derived from the OS-reported prefix length and
  probed with the vendor-compatible limited broadcast from an interface-bound socket.
- **`balun-discover` diagnostic** — A GTK-free command-line tool for local discovery,
  exact-address probes, approved-range enumeration, route-provider reports, and `--inspect`
  summaries that never open a stream or allocate a tuner.
- **Diagnostic logging** — Discovery, lineup, tune, and playback outcomes go to standard error at
  `info` by default (`RUST_LOG=balun=debug` for detail), including the native GStreamer error
  behind a playback failure; stream URLs, credentials, and query values are never logged. On
  Windows, `.\scripts\build-windows.ps1 -Run` keeps the console attached for developers.
- **Versioned settings** — An atomic, schema-versioned `settings.json` under the platform
  configuration directory holds window state and remembered addresses; a malformed or newer file
  is reported and left untouched.
- **Packages** — Flatpak x86_64 and aarch64 on the GNOME 50 runtime, Debian amd64 and arm64, RPM
  x86_64 and aarch64, an Arch x86_64 package, an Apple Silicon DMG, and Windows x86_64 and ARM64
  ZIPs and installers. Every package is reopened and validated after it is built, and the macOS
  and Windows packages carry a reviewed, capability-derived GStreamer closure that is probed
  before upload.
- **Release automation** — A manual workflow builds every package from one annotated tag, checks
  the tag against every version declaration, requires exactly 12 binary artifacts plus
  `SHA256SUMS.txt`, and creates a draft release from a job that checks out no source.
- **Build helpers and CI** — Tributary-derived Linux, macOS, and Windows helpers with the same
  filenames and flags, a `--run` (`-Run`) build-and-launch route, runtime plugin gates,
  installed-runtime playback probes, strict Clippy on every native lane, an exact-MSRV job
  (Rust 1.98), a dependency audit, and repository linting.
- **Verified on real hardware** — Live TV with audio on Linux, macOS, and Windows against CONNECT,
  CONNECT 4K, and PRIME tuners across two sites, including Clear QAM, DRM refusal, tuner-busy
  handling, and routed tunnel discovery within a 64 packet/s budget with no idle traffic.
- **Hardware and synthetic proofs** — Opt-in live-hardware tests, a loopback fake HDHomeRun that
  drives the real controller end to end, teardown-release proofs, and a checked-in MPEG-2 fixture
  rendered under headless Wayland in CI.
- **Desktop metadata and assets** — The `io.github.jm2.Balun` desktop entry, AppStream metainfo,
  icon, and a sanitized 1280×720 screenshot.
- **Documentation** — The v0.1 plan and ledger, sanitized compatibility notes, an evidence-backed
  support matrix, `CONTRIBUTING.md`, and `SECURITY.md`.
- **Live audio timing** — The MPEG-TS feed carries arrival timestamps, so audio stays in sync
  when usable media arrives after the first transport bytes instead of turning choppy or silent.
- **Routed discovery through route-event bursts** — On Linux a kernel or NetworkManager change
  arrives as several datagrams; the route observers wait for the burst to settle, retry a
  rejected baseline a bounded number of times, and are re-established by the next request.
- **Reply banner** — A successful exact reply is announced in the sidebar for three seconds;
  failures stay until the next search.
- **Channel list position** — The channel list keeps its scroll position and selection across
  snapshots that leave the lineup unchanged, such as tuning.

### Security

- **Private vulnerability reporting** — Enabled GitHub's private report form linked by the security
  policy, which now covers v0.1 alpha versions.
- **Security and privacy review** — Network admission, persisted state, logs and diagnostics,
  package contents and CI, and every tuner-allocation path are audited in
  `docs/security-review-v0.1.md`; `settings.json` is owner-only on Unix.
- **Pinned device HTTP** — Metadata and lineup requests go only to the responder that answered
  discovery, on the observed ports, without credentials, redirects, proxies, or DNS, and only
  after the device identity matches.
- **Bounded untrusted input** — Malformed, oversized, or out-of-prefix discovery replies are
  rejected, lineup rows are capped while parsing, and the registry caps devices, locators, and
  origins and refuses conflicting DeviceID ownership.
- **Bounded routed discovery** — Range enumeration needs an explicit RFC 1918 range no wider than
  `/24` with capped candidates, rate, and concurrency; route-table-derived authority fails closed
  on ambiguous topology, changed policy, clock rollback, or uncertain durability, and the Linux
  runner rechecks authority and its pinned interface before every datagram.
- **Release component policy** — A shared, fail-closed policy rejects dedicated optical-disc
  decryption and proprietary DRM components across repository inputs, build helpers, and every
  completed package, while leaving ordinary codecs, TLS, and general-purpose cryptography alone.
- **Pinned workflow actions** — Every GitHub action in CI and the release workflow runs from an
  immutable commit.

### Privacy

- **Local and explicit discovery only** — Balun contacts tuners on attached networks or at
  addresses and ranges you supply or approve; it never calls a cloud discovery service, analytics
  endpoint, or guide scraper.
- **Credential-safe diagnostics** — Advertised URLs are hidden, `DeviceAuth` is never read,
  stored, or printed, and metadata buffers are wiped after parsing.
- **Topology-redacted approvals** — Remembered routed-discovery consent stores only keyed
  fingerprints and bounded policy state, never raw routes, interface names, or prefixes.
- **Sanitized hardware evidence** — The opt-in packaged-hardware validator redacts addresses and
  device identifiers from its displayed and saved output; production logging is unchanged.

### Known limitations

- **Packaged live-tuner acceptance** — The recorded Linux and Windows physical-tuner trials used
  development builds; package gates cover the artifacts, but no cross-platform packaged tuner
  result is recorded yet (P4.1).
- **Architecture evidence differs** — ARM64 Linux and Windows packages pass native CI build and
  package gates, but the physical-tuner trials do not separately cover every CPU architecture.
- **macOS Gatekeeper** — The DMG is ad-hoc signed but not notarized, so the first launch needs the
  one-time `xattr -cr` step from the README.
- **Windows plugin cache** — The Windows package uses GStreamer's default per-user registry cache.
- **No program guide** — Guide data is a v0.2 candidate; the tested CONNECT's per-channel streams
  carry no PSIP tables, so an in-band guide needs a full-multiplex crawl or XMLTV.
- **ATSC 3.0** — HEVC video needs gst-libav or a platform decoder, and AC-4 audio has no open
  decoder, so those channels fail closed and cannot be transcoded.

[Unreleased]: https://github.com/jm2/balun/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/jm2/balun/compare/v0.2.5...v0.3.0
[0.2.5]: https://github.com/jm2/balun/compare/v0.2.4...v0.2.5
[0.2.4]: https://github.com/jm2/balun/compare/v0.2.3...v0.2.4
[0.2.3]: https://github.com/jm2/balun/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/jm2/balun/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/jm2/balun/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/jm2/balun/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/jm2/balun/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/jm2/balun/releases/tag/v0.1.0

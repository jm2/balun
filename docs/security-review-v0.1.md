# Balun security and privacy review

- Reviewed: 2026-12-27 at commit `297baed215e2e3a9633559004afc298a26d8f5be` (ledger record
  H3.4, [#187]).
- Replaces: the v0.1 review of 2026-09-03 (P4.3, at `8c0df0e`), its 2026-09-04 delta check, and
  the dated sections added after them. Each statement of theirs that is still true is restated
  below. [History](#history) keeps the dates that explain a current boundary.
- Contracts checked: [`plan-v0.1.md`](plan-v0.1.md) §5–§8,
  [ADR-0001](architecture/adr-0001-discovery-playback.md),
  [ADR-0002](architecture/adr-0002-scope-and-diagnostics.md),
  [ADR-0003](architecture/adr-0003-retire-route-derived-discovery.md), the
  [typed-subnet contract](typed-subnet-discovery.md), [`playback.md`](playback.md), the
  [settings boundary](settings-file-trust.md), the
  [native media boundary](native-media-failure-boundary.md), the
  [release component policy](release-component-policy.md), and the contracts in
  [`CONTRIBUTING.md`](../CONTRIBUTING.md#contracts-a-change-must-not-weaken).

## How to read this review

Each area has four parts:

- **Guaranteed now**: what the code at the reviewed commit enforces, where, and the tests or
  scripts that fail if it stops holding.
- **Threat boundary**: what the guarantee assumes, and what it does not cover.
- **Accepted exceptions**: limits the maintainer accepted, with who and when, as the linked
  document records it. An exception with no recorded approver says so.
- **Findings**: open findings, then closed issues with what fixed them.

Tests are named by function, with their file. Unmarked tests run in CI's `cargo test`: the Linux
jobs run them all, and the macOS and Windows lanes run the library suites. Tests marked *display*
run in `scripts/test-desktop-lifecycle.sh`, which the Linux desktop job runs under an isolated
compositor. Scripts are named by path; the CI job that runs each is in `.github/workflows/`.

### Checks run for this review

On 2026-12-27, at the reviewed commit:

- 83 of the cited tests passed and none failed, in an Ubuntu 26.04 container with GTK 4.22 and
  GStreamer 1.28: 38 built without the `desktop` feature and 45 with it.
- These scripts passed on a Linux host: `scripts/test-verify-release-provenance.sh` (the real
  file verifies; all 11 mismatches are refused), `scripts/test-release-source.sh`,
  `scripts/check_workflow_pins.py` and `scripts/test_workflow_pins.py`,
  `scripts/check_builder_images.py`, `scripts/check_release_rust.py`,
  `build-aux/flatpak/test-permissions.sh`,
  `build-aux/packaging/test-release-component-policy.sh`,
  `scripts/test-hardware-validation-privacy.sh`, and `build-aux/linux/test-probe-decoders.sh`.
- The branch protection of `main` and the repository's security settings were read through the
  GitHub API.

Not run here: the *display* tests, the native macOS, Windows, and Android CI lanes, the package
jobs, and anything that needs a tuner or an Android device. CI runs the display tests and native
lanes on every push, and the package jobs in each release and weekly canary.

## Threat model

What Balun protects:

- `DeviceAuth`, and any credential or query value a device might put in a URL.
- Stream URLs.
- The user's network topology: interfaces, addresses, routes, and the private prefixes they type.
- Tuners. A device has few, frees one only on its own idle timer after a stream closes, and
  answers HTTP 503 when all are busy.
- The settings profile.
- Release artifacts and the workflows that build them.

Who it assumes:

- Any host on the LAN, or reached through a tunnel, can answer discovery and HTTP as a tuner.
  HDHomeRun devices offer no TLS and no device authentication. DeviceID checks pin identity and
  send HTTP only to the responder, but nothing authenticates the responder. Every device reply is
  untrusted input and is bounded.
- Anyone on the network path can read and alter the cleartext UDP and HTTP the device speaks.
- Anyone can open a pull request, and Dependabot proposes dependency updates.

Out of scope: the operating system and the account owner, and other processes of the same
account ([settings boundary](settings-file-trust.md#accepted-trust-boundary)). Also out of scope
are downstream routers' directed-broadcast forwarding
([delivery boundary](typed-subnet-discovery.md#approved-delivery-boundary)), native decoder code
beyond the [H3.5 boundary](native-media-failure-boundary.md), and HDHomeRun firmware
([`SECURITY.md`](../SECURITY.md)).

## Summary

| Area | Result | Open findings |
| --- | --- | --- |
| [1. Network admission](#1-network-admission) | Guarantees hold, each with tests | None; Android no-readiness lacks a test |
| [2. Persisted state](#2-persisted-state) | Guarantees hold, each with tests | Low: Android device-to-device transfer |
| [3. Logs, diagnostics, and displayed text](#3-logs-diagnostics-and-displayed-text) | Guarantees hold, each with tests | Re-audit new log sites at each review |
| [4. Packages, CI, and release](#4-packages-ci-and-release) | Guarantees hold; repository settings have no test | H2.1–H2.4, H1.3/H1.4, [#275] |
| [5. Tuner allocation, playback, and native code](#5-tuner-allocation-playback-and-native-code) | Guarantees hold within the H3.5 boundary | V2.1 continuing media progress |

No High or Medium finding is open. Closed issues placed in this refresh: [#148] (§1), [#156]
(§1), [#166] (§3), and [#172] (§4).

## 1. Network admission

### Guaranteed now

- **Nothing is sent unasked.** `ControllerActor::new` opens no socket. Only a local refresh, an
  exact or hostname target, and a consented subnet search send (`start_discovery`,
  `start_subnet_search`, `src/controller/runtime.rs`). The window queues one local discovery at
  launch, then probes each remembered target once, in settled lanes (`advance_rediscovery`,
  `src/ui/window.rs`; `src/controller/remembered.rs`). A network change expires addresses and
  cancels an in-flight refresh; nothing rescans on its own. Tests: `construction_is_inert` and
  `network_change_cancels_an_in_flight_local_refresh_into_idle` (`src/controller/runtime.rs`),
  `construction_is_inert_and_subscription_is_single_use` (`src/controller/network.rs`).
- **Local discovery is bounded per interface.** `ProbeConfig::default`
  (`src/discovery/client.rs`) allows 2 attempts with 200 ms reply windows, 256 datagrams, and 64
  devices per socket. There is one socket per eligible interface address; loopback and
  point-to-point interfaces are skipped (`src/discovery/local.rs`). Only the IPv4 broadcast probe
  enables broadcast. A reply counts only from the probed prefix on port 65001
  (`source_matches`, `validate_endpoint`). Tests: `default_budget_matches_two_official_windows`,
  `targeted_source_must_match_address_and_port`, and
  `broadcast_source_must_belong_to_the_probed_interface_prefix` (`src/discovery/client.rs`).
- **Exact targets are unicast and budgeted.** `ExactDiscoveryTarget::parse`
  (`src/discovery/manual.rs`) bounds input size and control characters before parsing. It refuses
  URLs, hostnames, ports, ranges, unspecified, loopback, multicast, and limited-broadcast
  addresses, IPv4-mapped IPv6, and scoped or link-local IPv6. The desktop and
  `balun-discover --target` share it and `ProbeConfig::exact_target`: 2 attempts, 200 ms, 16
  datagrams, and one identity. A session admits at most 32 exact targets
  (`MAX_EXACT_DISCOVERY_TARGETS_PER_SESSION`) before any I/O. The CLI admits its whole command
  line, at most 32 actions and one range, before it runs any. Tests:
  `rejects_non_unicast_and_ipv4_mapped_addresses`,
  `rejects_hostname_url_cidr_port_and_malformed_brackets`, and
  `input_size_and_control_characters_are_bounded_before_parsing` (`src/discovery/manual.rs`);
  `exact_probe_budget_is_fixed_and_neighbor_friendly` (`src/controller/runtime.rs`);
  `target_admission_and_reply_budget_match_the_desktop_boundary` and
  `complete_cli_is_admitted_before_any_action_can_run` (`src/bin/balun-discover.rs`).
- **Hostname lookups are bounded (H0.3).** `resolve_hostname` (`src/discovery/hostname.rs`) takes
  names of at most 253 bytes, waits five seconds, and keeps at most four addresses, each checked
  again as an exact target. Lookups run on owned threads under a process-wide limit of four
  (`MAX_CONCURRENT_HOSTNAME_LOOKUPS`). Admission never queues: at the limit a name fails as
  `Busy`. A worker keeps its slot until its system call returns, and its late result is discarded
  and never starts a probe. No controller runtime owns these threads, so they cannot delay closing
  the window. Tests: `timed_out_worker_keeps_its_slot_until_actual_exit`,
  `cancelled_waiter_keeps_its_slot_and_discards_the_late_result`, and
  `every_default_resolver_shares_the_process_wide_admission_limit`
  (`src/discovery/hostname/resolver.rs`);
  `timed_out_system_lookup_cannot_hold_controller_close_or_start_late_probes`
  (`src/controller/runtime.rs`).
- **Subnet search sends only what the user confirmed (V2.4).** A search admits one canonical RFC
  1918 `/23`–`/32` scope (`TypedSubnetScope`, `src/discovery/typed_subnet.rs`). Admission goes
  through a `SubnetSearchConsent` that is bound to a ready network-change observation generation
  and consumed once (`src/discovery/subnet.rs`). Its limits:
  - at most 510 candidates and 1,020 requests;
  - 15.625 ms pacing plus 0–25% jitter, at the send boundary;
  - 16 probes in flight, and one search per process;
  - 200 ms, 16 datagrams, and one identity per candidate;
  - 64 devices or 30 seconds end it as incomplete.

  Sockets keep broadcast disabled. A send the OS classifies as a broadcast is refused and never
  retried. Authority is checked again after readiness, before every send and retry. A detected
  network change revokes the search and joins it before any debounce, and voids an open
  confirmation. The desktop asks before every search; the CLI's consent waits for an observation
  and is spent once. The contract's [implementation table](typed-subnet-discovery.md#implementation-v24)
  maps each limit to its test. Those run for this review:
  `a_slash_23_spends_exactly_its_budget_paced_at_the_send_boundary`,
  `revocation_after_readiness_prevents_every_send_including_a_retry`,
  `a_local_directed_broadcast_is_refused_before_the_socket_on_every_platform`, and
  `consent_binds_the_scope_and_its_generation` (`src/discovery/subnet.rs`);
  `subnet_search_without_observation_is_refused_before_any_send`,
  `a_detected_change_revokes_and_joins_an_active_search_before_any_debounce`, and
  `the_production_service_refuses_a_second_search_in_the_process`
  (`src/controller/runtime.rs`);
  `a_network_change_invalidates_an_open_or_queued_confirmation_for_good`
  (`src/ui/subnet_search_dialog.rs`); `subnet_consent_waits_for_observation_and_is_spent_once`
  (`src/bin/balun-discover.rs`).
- **Network-change sources fail closed.** Linux reads rtnetlink, macOS a `PF_ROUTE` socket, and
  Windows IP Helper notifications (`src/discovery/changes/`). Each offers subnet-search readiness
  only from a reconciled baseline, and revokes it on detection.

  Android gives an app no kernel notification, so Balun polls the interface inventory once a
  second (`src/discovery/changes/android.rs`, V2.11):
  - a change revokes readiness at the next poll and is delivered after the debounce;
  - an unreadable poll revokes at once and ends the observation;
  - an unreadable baseline fails closed.

  Polling cannot see a change that moves only a route, so the Android source never offers
  readiness (`offered_readiness`, `src/controller/network.rs`). Subnet search stays unavailable
  there, while addresses found through a vanished interface still expire. Tests:
  `a_polled_change_revokes_at_the_next_poll_and_is_delivered_after_the_debounce`,
  `a_change_undone_between_two_polls_is_not_seen`,
  `an_unreadable_poll_revokes_at_once_and_ends_the_observation`, and
  `an_unreadable_baseline_fails_closed_before_readiness` (`src/discovery/changes/android.rs`,
  which also compiles and runs on Linux). No test covers Android's `offered_readiness`: it
  compiles only for Android, and Android CI builds and lints but runs no tests.
- **Device HTTP goes only to the responder.** `normalize_url` (`src/hdhr/http.rs`) pins every
  advertised host to the address that answered (`set_ip_host`). It refuses other schemes,
  credentials, a query or fragment, port 0, cross-host and cross-origin lineup URLs, URLs over
  4,096 bytes, and scoped IPv6. Metadata and lineups use port 80 (`ensure_metadata_port`), and
  streams port 5004 (`require_port`). The fake device's loopback exemption exists only in desktop
  test builds. `DeviceHttpClient::new` disables redirects, Referer, and proxies, with 3 s connect,
  5 s metadata, and 10 s lineup deadlines. Bodies are capped at 64 KiB for `discover.json` and
  4 MiB for `lineup.json`, and a lineup at 4,096 channels (`MAX_LINEUP_CHANNELS`). Numeric hosts
  mean no DNS. Tests: `rejects_redirects_without_contacting_the_location`,
  `rejects_cross_host_numeric_and_unsafe_urls`, `production_locators_require_the_device_http_port`,
  `rejects_scoped_ipv6_until_the_http_transport_can_preserve_it`, and
  `loopback_fake_device_metadata_port_is_exempt_exactly_while_installed` (`src/hdhr/http.rs`).
- **The stream transport is Balun's own.** `StreamTransport` (`src/playback/transport.rs`) uses
  its own client. It reads no proxy configuration, follows no redirect, and sends no Referer. It
  speaks HTTP/1.1 with no idle pool, and has a 5 s connect deadline and 10 s header and idle-read
  deadlines. It accepts only a credential-free HTTP URL with a numeric host
  (`parse_private_stream_url`), and maps HTTP statuses to fixed categories. Tests:
  `private_stream_urls_require_direct_numeric_http_without_credentials`,
  `http_statuses_map_to_fixed_categories_without_following_redirects`, and
  `ambient_proxy_configuration_is_never_consulted_by_the_transport`
  (`src/playback/transport.rs`).
- **One bad reply cannot hide other devices ([#148]).** A reply's tuner count must be 1 to 32,
  the range device metadata accepts (`ProtocolError::InvalidTunerCount`,
  `src/hdhr/protocol.rs`). The controller projects each device on its own (`project_devices`), so
  an invalid reply drops only that device. Tests:
  `response_accepts_only_tuner_counts_that_device_metadata_accepts` (`src/hdhr/protocol.rs`);
  `one_invalid_tuner_count_is_skipped_without_hiding_other_devices` and
  `network_change_unlists_a_device_whose_surviving_evidence_is_invalid`
  (`src/controller/runtime.rs`). The [adversarial suites](adversarial-regressions.md) replay
  packet, JSON, and URL corpora against the same parsers.

### Threat boundary

- Balun bounds what it sends and what it accepts, but cannot authenticate a tuner. A host that
  answers from the probed prefix with a valid DeviceID is listed. It can then serve metadata,
  lineups, and streams.
- Subnet search bounds Balun's outbound requests, not deliveries downstream. It relies on routers
  keeping directed-broadcast forwarding disabled (accepted below).
- The OS resolver cannot be cancelled. Up to four lookup threads can outlive their timeout, until
  their system calls return or the process exits.
- Limits are per operation and per session. A user who refreshes again, or adds targets, sends
  more within those caps.

### Accepted exceptions

| Exception | Accepted | Review trigger |
| --- | --- | --- |
| The library's `DiscoveryClient` (`invalid_target`) still accepts loopback, for real-socket fixtures and embedders. Both shipped entry points use the stricter exact-target parser. | `jm2`, 2026-09-17 ([H3.3 dispositions](archive/discovery-low-findings-2026-09.md#maintainer-approved-bounded-acceptances)) | Before beta; any new network entry point |
| Subnet search trusts downstream routers to block directed broadcasts (option A). Balun keeps broadcast off and refuses local directed broadcasts. | `jm2`, 2026-09-18 ([delivery boundary](typed-subnet-discovery.md#approved-delivery-boundary)) | Before beta; changed routing assumptions; unexpected broadcast delivery |
| IPv4 link-local and interior directed-broadcast addresses pass the exact-target parser. Broadcast is off, so a send the OS classifies as a broadcast fails; delivery downstream falls under the boundary above. | Recorded by the 2026-09-03 review and clarified 2026-09-18; no named approver | With the delivery boundary |

### Findings

- Open: none. Android's lack of readiness has no test (see Follow-ups, V2.11).
- [#148] (P2) closed 2026-09-24 by [#194]: the tuner-count check and per-device projection above.
  A notice for a controller thread that exits was left undone: no issue tracks it, and an internal
  registry invariant failure still ends the controller (`expire_origins`). Requests then fail as
  `ControllerStopped`, with no window-wide notice.
- [#156] (P2) closed 2026-09-24 by [#189] and its follow-up `f6c313a`. **Forget routed approvals**
  cancelled a running routed scan when the command was admitted. V2.9 removed routed discovery,
  that command, and its tests the same day ([History](#2026-09-24-route-derived-discovery-retired-v29)).

## 2. Persisted state

### Guaranteed now

- **`settings.json` holds no secrets, and no topology but the remembered targets.** It is
  schema 2 (`src/settings/mod.rs`), with `deny_unknown_fields` on every stored struct.
  `StoredSettingsV2` holds only the window's width, height, and maximized state, and remembered
  targets, each an address or a hostname. The retired `device_names` field of earlier builds is
  read, ignored, and never written again. Loading refuses symlinks, non-regular and hard-linked
  files, files over 64 KiB, newer schemas, and malformed documents with fixed, path-free errors,
  and leaves the file untouched. Tests:
  `serialized_document_is_versioned_and_carries_no_endpoints_or_secrets`,
  `newer_schema_is_reported_and_left_untouched`,
  `malformed_documents_are_reported_and_left_untouched`,
  `oversized_file_is_rejected_without_reading_it`, `symlinked_settings_file_is_rejected`,
  `errors_are_path_free`, and `retired_device_names_from_earlier_builds_load_and_are_not_rewritten`
  (`src/settings/mod.rs`).
- **Saves are private and transactional (H3.2).** `SettingsStore` (`src/settings/store.rs`) pins
  the profile on first access through `cap-std` handles. A cooperative lock covers each read,
  check, and replace, and every save re-reads the current document and preserves a newer or
  malformed one. A save writes a private temporary file, flushes it, renames it, and flushes the
  directory. On Unix the store enforces the owner and owner-only modes, and clears group and other
  bits on a legacy profile through the held handle. On Windows it requires a restrictive inherited
  DACL. One worker thread does the I/O, with two-second load and close waits. Tests:
  `saved_file_is_readable_by_its_owner_only` (`src/settings/mod.rs`);
  `newer_or_malformed_document_after_startup_is_never_overwritten`,
  `a_pinned_profile_cannot_follow_a_replacement_directory`,
  `hard_linked_settings_or_lock_are_rejected`,
  `a_fifo_substituted_after_inspection_cannot_block_or_be_read`,
  `foreign_owned_directory_metadata_is_rejected`, and
  `private_modes_are_enforced_and_legacy_owned_directories_are_tightened`
  (`src/settings/store.rs`). The boundary's [regression evidence](settings-file-trust.md#regression-evidence-and-limits)
  lists the rest.
- **`subnet-prefix` never authorizes a search (V2.4).** The file holds one canonical prefix, at
  most 64 bytes, written only after the controller admitted a search the user confirmed. It fills
  in the dialog and nothing more. It uses the same pinned profile and checks; an invalid file is
  ignored and left untouched, and `settings.json` stays at schema 2. Tests:
  `the_subnet_prefix_file_holds_one_canonical_prefix_beside_an_unchanged_schema` and
  `an_invalid_subnet_prefix_file_is_ignored_and_left_untouched` (`src/settings/mod.rs`);
  `subnet_prefix_operations_fail_closed_like_the_settings_document` (`src/settings/store.rs`);
  `a_sent_subnet_search_is_remembered_only_once_seen_admitted` (`src/ui/window.rs`).
- **Nothing else is written.** Production code writes only the settings files, plus:
  - the Windows packaged-runtime probe's fresh cache and sentinel, during the package build
    (`src/playback/platform_runtime.rs`);
  - Android's GLib and fontconfig caches in the app directory (`src/android.rs`).

  Test-only code also writes: the desktop-metadata generator (`src/localization/desktop_entry.rs`)
  and the live-hardware harness. Balun never reads, writes, or deletes the `routed-approvals/`
  directory that v0.1.x kept ([retired store](settings-file-trust.md#retired-routed-approval-store-2026-09-24)).
  No type carries `DeviceAuth`: `RawDeviceInfo` has no such field, and `LineupChannel` cannot be
  serialized.
- **Android keeps settings private.** Settings live in the app's private directory
  (`<app>/.config/balun`, `src/android.rs`), and the manifest sets `android:allowBackup="false"`.
  No test checks the manifest attribute.
- **Captures and fixtures stay synthetic.** `write_metadata_captures`
  (`src/playback/live_hardware.rs`) writes under the ignored `target/tmp/live-hardware/`. It
  writes model, firmware, counts, and each channel's guide number, flags, and synthesized name;
  it writes no address, DeviceID, name, or URL. Fixtures in `tests/fixtures/hdhr/` use
  documentation addresses, the unit tests' DeviceIDs, a placeholder `DeviceAuth`, synthesized
  names, and header-only 404 and 503 captures.

### Threat boundary

- The profile is local, private, and per user. Balun trusts the OS, the account owner, and the
  existing configuration parent. Shared and network profiles are excluded, as are hostile
  processes of the same account and editors that ignore the lock.
- The store gives no confidentiality against someone who can read the profile. Remembered
  addresses and hostnames are stored in plain text.
- On Windows, Rust's mode checks do not attest the inherited ACL.
- OS I/O already in progress cannot be cancelled. A save that times out may still complete.

### Accepted exceptions

| Exception | Accepted | Review trigger |
| --- | --- | --- |
| The private-profile boundary and the two-second load and close waits: a stalled save may lose the newest preferences. | `jm2`, 2026-09-17; amended for [#152] ([settings boundary](settings-file-trust.md#accepted-trust-boundary)) | Before beta; profile import, export, or sync; shared or network profiles; a changed local-user threat model |
| Live-hardware captures keep real guide numbers, model, and firmware under the ignored `target/` tree; the fixture provenance records the renumbering applied before anything is committed. | Recorded by the 2026-09-03 review; no named approver | — |

### Findings

- Low, open: for apps that target Android 12 or later, Android's
  [backup behavior changes](https://developer.android.com/about/versions/12/behavior-changes-12#backup-restore)
  say that on some devices `allowBackup="false"` still allows device-to-device transfer. Balun
  targets API 36 and sets no `android:dataExtractionRules`, so remembered targets, the window
  state, and the last subnet could move to a new device. They hold no credentials. No issue
  tracks this.

## 3. Logs, diagnostics, and displayed text

### Guaranteed now

- **`DeviceAuth` is never parsed.** `RawDeviceInfo` (`src/hdhr/http.rs`) has no such field, and
  `fetch_device_info` zeroizes the body. Test:
  `fetches_metadata_without_referer_and_discards_device_auth` (`src/hdhr/http.rs`).
- **JSON errors carry no device value (H3.1).** Metadata and lineup parsing turn serde errors at
  once into `JsonParseError`, a fixed category plus line and column (`src/hdhr/json_error.rs`).
  The original error and its source chain are discarded. Tests:
  `original_serde_value_is_discarded_in_every_error_representation` (`src/hdhr/json_error.rs`),
  `inspection_messages_and_debug_omit_json_value_markers` (`src/hdhr/inspection.rs`), and
  `cli_inspection_stderr_keeps_json_category_and_position_without_values`
  (`src/bin/balun-discover.rs`).
- **`Debug` output redacts.** These types redact URLs, addresses, or prefixes:
  - `LineupChannel`, `DeviceLineup`, and `DeviceSnapshot` (`src/hdhr/lineup.rs`);
  - `DeviceSnapshotTarget` and `ResolvedDeviceSnapshot` (`src/hdhr/resolver.rs`);
  - `StreamHandoff`, whose URI is zeroized on drop and settable only inside the crate, and
    `StreamHandoffReceiver` (`src/controller/handoff.rs`);
  - `DeviceHttpClient` (`src/hdhr/http.rs`) and `DiscoveryObservation`
    (`src/discovery/client.rs`);
  - `LocatorClaim` (`src/discovery/registry.rs`);
  - `TypedSubnetScope` and, through it, `SubnetSearchConsent` (`src/discovery/typed_subnet.rs`,
    `src/discovery/subnet.rs`);
  - network-change events, which never name an interface or address.

  Tests: `handoff_debug_always_redacts_the_uri` (`src/controller/handoff.rs`);
  `stream_handoff_is_current_generation_origin_checked_and_url_redacted`
  (`src/controller/runtime.rs`); `snapshot_and_resolution_debug_never_render_stream_urls`
  (`src/hdhr/resolver.rs`); `observation_debug_redacts_advertised_urls`
  (`src/discovery/client.rs`); `locator_claim_debug_redacts_advertised_urls`
  (`src/discovery/registry.rs`); `diagnostic_formatting_cannot_echo_scope_or_rejected_input`
  (`src/discovery/typed_subnet.rs`); `debug_output_never_names_an_interface_or_address`
  (`src/discovery/changes.rs`); `debug_and_errors_do_not_expose_entered_topology`
  (`src/discovery/manual.rs`).
- **Transport errors drop the URL.** `DeviceHttpError::Transport` is built through
  `reqwest::Error::without_url`, and `EndpointError` renders roles, addresses, and ports only.
  Test: `transport_failures_render_without_the_endpoint` (`src/hdhr/http.rs`).
- **Snapshots are URL-free.** `DeviceSummary` (`src/controller/state.rs`) holds the DeviceID,
  name, model, tuner count, and socket addresses. `ChannelSummary` holds the channel key, name,
  and flags, and status enums fail by category. `balun-discover` prints DeviceID, address,
  method, interface, counts, name, model, and firmware; `advertised_url_summary` hides advertised
  URLs. Test: `advertised_url_summary_never_exposes_the_value` (`src/bin/balun-discover.rs`).
- **GStreamer never sees a device URL.** The pipeline gets only `appsrc://balun`
  (`PIPELINE_URI`), set and read back by `GstreamerBackend::start` (`src/playback/session.rs`).
  The transport parses the URL inside its own reader thread, and posts a failure as one integer
  category (`FailureSink::post`, `src/playback/transport.rs`). Tests:
  `fake_device_end_to_end_reaches_the_controller_handoff_and_transport_eos`
  (`src/playback/fake_device_e2e.rs`); the Linux, macOS, and Windows package builds run
  `installed_runtime_maps_the_constant_uri_to_exact_appsrc` (`src/playback/source_policy.rs`).
- **Native diagnostics are closed labels.** Balun's native playback reports discard GStreamer
  error and debug text and details (`src/playback/pipeline_failure.rs`). They map domains and
  factory names to closed labels, keep only known error codes and typed counters, and accept
  caps only from a closed media and format vocabulary with bounded integers. Stream collections
  report at most 16 entries, and frame rates use a fixed vocabulary or `other`. Tests:
  `emitted_native_logs_discard_plugin_text_and_stream_values` and
  `diagnostic_caps_require_typed_bounded_fields_and_known_labels`.
- **Log sites added up to 2026-12-27 carry closed labels and typed values:**
  - "no usable media before the deadline" logs the deadline in milliseconds and whether video was
    selected;
  - "tune startup phase" logs a phase label and its elapsed microseconds;
  - "pipeline playing" logs the latency, each audio sink's factory label and caps summary, the
    video decoder's class (`hardware`, `software`, or `none`, `describe_decoder`), and the
    deinterlacer's closed output and memory labels;
  - "stream handoff refused", "stream transport failed to start", and "discovered device not
    listed" log value-free error enums;
  - "tune requested" logs the `ChannelKey`, a DeviceID and guide number, as ADR-0002 allows for
    device identity.

  Test: `diagnostics_report_interlaced_frames_the_filter_passes_through`
  (`src/playback/deinterlace.rs`).
- **Failure copy reads only categories.** `classify_pipeline_message`
  (`src/playback/pipeline_failure.rs`) reads only the error domain and code, the caps name of a
  missing plugin, and the transport marker's integer. `pipeline_failure_copy`
  (`src/ui/player_view.rs`) adds only the device and channel names. Test:
  `pipeline_failure_copy_is_exhaustive_stable_and_endpoint_free`.
- **Device text renders literally ([#166]).** Device and channel names allow punctuation. Every
  status-page description in the sidebars and the player goes through `src/ui/plain_text.rs`
  (`description_markup`, `set_status_description`), which escapes once at the widget boundary.
  The device banner, the toasts, and the dialogs' headings and bodies turn markup off. Device rows
  use plain `set_text` and `set_tooltip_text`. Translations substitute a value once and never
  expand placeholders inside it. Tests: `markup_metacharacters_render_literally`
  (`src/ui/plain_text.rs`); `status_descriptions_preserve_literal_names_without_formatting` and
  `every_failure_description_keeps_device_metadata_literal` (`src/ui/player_view.rs`);
  `device_sidebar_accessibility_contract` (*display*, `src/ui/device_sidebar.rs`), which checks
  the banner; `subnet_dialogs_preview_confirm_once_and_close_when_the_network_changes`
  (*display*, `src/ui/subnet_search_dialog.rs`); `device_rows_keep_names_literal_everywhere`
  (`src/localization/device_sidebar.rs`). No test checks the toasts' markup setting.
- **CLI output is translated; records stay English.** `balun-discover` translates its help,
  usage errors, and failures into all 13 catalogs, falling back to English. Failures print a
  message, not a `Debug` dump. Its `key=value` report records stay English for scripts. Rejected
  values are quoted with Rust's escaping, so control characters print as escapes, and placeholder
  text in an argument is never expanded. Tests: `report_records_stay_english_in_every_locale`
  (`src/bin/balun-discover.rs`); `help_follows_lang_and_falls_back_to_english_quietly`,
  `usage_errors_are_translated_and_exit_with_status_one`, and
  `rejected_values_are_quoted_inside_translated_errors` (`tests/discover_cli.rs`);
  `interpolated_text_is_never_expanded_again` (`src/localization/cli.rs`).
- **Packaged-hardware output is sanitized.** The opt-in packaged-hardware validator passes its
  output through `scripts/hardware-validation-privacy.sh`, which replaces credentials, channel
  names, addresses, DeviceIDs, and RF frequencies. Test:
  `scripts/test-hardware-validation-privacy.sh`.

### Threat boundary

- Logs go to standard error through Balun's `tracing` subscriber (`src/logging.rs`; `RUST_LOG`,
  default `balun=info`). Under ADR-0002 they and the failure copy may name a device's friendly
  name, address, and DeviceID, and the tuned channel's guide number.
- GStreamer's own `GST_DEBUG` output, and other native libraries' output, bypass the subscriber;
  this is not a native-code sandbox.
- On Android, standard output and error are copied to the system log (`copy_output_to_logcat`,
  `src/android.rs`), so the same lines reach logcat. Two Android startup lines print GStreamer's
  own initialization and sink-registration error text, before any stream exists.

### Accepted exceptions

| Exception | Accepted | Review trigger |
| --- | --- | --- |
| Logs, failure copy, and `balun-discover` output may name the device; `DeviceEndpoint`'s derived `Debug` shows responder-pinned URLs, and the lineup body is not zeroized. | ADR-0002, accepted 2026-09-02 | Firmware that puts credentials in lineup or stream URLs |

### Findings

- Open: none. Re-audit each log site added after this review against the `Debug` list above.
- [#166] (P3) closed 2026-10-24 by [#236]. The routed dialog it named had already left with V2.9.
  The pull request turned markup off for the banner and toasts, and moved escaping into
  `src/ui/plain_text.rs` for every status page, as described above. It extended the
  [2026-09-17 player correction](#2026-09-17-overclaims-corrected-h31-111-125) ([#125]).

## 4. Packages, CI, and release

### Guaranteed now

#### Workflow tokens

Every workflow sets a top-level token of `contents: read`, or none, and a job widens it only
where named below. No workflow uses `pull_request_target`.

| Workflow | Runs on | Elevated jobs | Secrets |
| --- | --- | --- | --- |
| `ci.yml` | Push to and pull requests for `main` | None | None; the provenance test downloads a public release file with the default token |
| `package.yml`, `android.yml` | `package.yml` is called by `release.yml` and `canary.yml`; `android.yml` by `ci.yml` and `package.yml` | None | None; the APK gets a throwaway key |
| `canary.yml` | Mondays 04:37 UTC, and by hand | None: no `id-token`, no `contents: write`, no `android-release` | None |
| `release.yml` | By hand on a release tag | `attest` (`id-token`, `attestations: write`); `verify-provenance` (`attestations: read`); `publish` (`contents: write`); `android-sign` (environment `android-release`) | The Android keystore, in `android-sign` only |
| `adversarial.yml`, `security-audit.yml` | Daily | None | None |
| `bundled-libraries.yml` | Daily | `issues: write`, to open the update issue | None |
| `dependabot-auto-merge.yml` | Pull requests | `contents` and `pull-requests: write`, only for a `dependabot[bot]` pull request in this repository; it checks out nothing and queues a merge only for non-major updates | The default token |

The canary's read-only token comes from its own `permissions` and GitHub's rule that a called
workflow cannot widen its caller's token. No script checks either.

#### Pinned inputs

- Every `uses:` names a full commit, and every checkout drops its token
  (`persist-credentials: false`), across 9 workflows and 2 local actions:
  `scripts/check_workflow_pins.py` and `scripts/test_workflow_pins.py`, in the Lint job.
- Every job container uses a reviewed image-index digest (10 containers, decoder probes
  included): `scripts/check_builder_images.py` and `scripts/test_builder_images.py`, against
  `build-aux/toolchain/builder-images.json` ([build-input pins](build-input-pins.md)).
- The five rustup-based release jobs read one exact Rust release, now 1.101.0, from
  `build-aux/release-toolchain/rust-toolchain.toml`: `scripts/check_release_rust.py` and
  `scripts/test_release_rust.py`. The compiler floor stays 1.98.
- The Inno Setup compiler is a fixed 6.7.3 download, capped in size and time and checked against
  its SHA-256 (`build-aux/inno/install-compiler.ps1`).
- `Cargo.lock` is committed and every cargo step is `--locked`. `cargo audit` (cargo-audit 0.22.2)
  runs on every push and daily, with `npm audit` for the lint tools and an OSV query for the
  pinned Python tools. Dependabot covers cargo, the release toolchain, npm, and actions.
- The [component policy](release-component-policy.md)
  (`build-aux/packaging/forbidden-bundled-components.txt`) is pinned by SHA-256 in
  `validate-release-components.sh`. Its fixtures run in CI and before every release
  (`build-aux/packaging/test-release-component-policy.sh`). The Linux, Flatpak, macOS, Windows,
  and Android package jobs apply it to their completed trees.

#### Linux packages and Flatpak

- The Flatpak's `finish-args` are exactly `wayland`, `fallback-x11`, `ipc`, `pulseaudio`,
  `network`, and `dri`, checked in canonical form and count by
  `build-aux/flatpak/validate-permissions.sh` (test: `build-aux/flatpak/test-permissions.sh`).
  There is no filesystem, D-Bus, or `--device=all` grant. Decoders come from the runtime's
  `codecs-extra` extension, outside the app. The build is offline and `--locked`.
  `validate-bundle-compliance.sh` reopens the bundle in an isolated OSTree repository and runs the
  metadata and tree validators.
- The deb, RPM, and Arch validators apply the component policy to the reopened payloads
  (`build-aux/linux/validate-package-compliance.sh`; test:
  `build-aux/linux/test-package-compliance.sh`). Their member preflight is described in
  [Linux archive snapshots](linux-archive-snapshots.md).
- **Decoder probes (2026-12-27).** Each release and canary installs every Linux package in a
  clean container of its distribution, from the build job's pinned image. The probe requires
  software MPEG-2, H.264, AC-3, and AAC decoders, and every MPEG-2 decoder must decode the
  checked-in fixture (`build-aux/linux/probe-package-decoders.sh`,
  `build-aux/linux/probe-playback-decoders.sh`; test: `build-aux/linux/test-probe-decoders.sh`).
  The Flatpak is probed the same way inside its sandbox
  (`build-aux/flatpak/validate-bundle-runtime.sh --decoders`; test:
  `build-aux/flatpak/test-bundle-runtime.sh`). These jobs read the repository only. The packages
  they install come from distribution mirrors and are not pinned (H2.2).
- CI's Linux desktop, macOS, and Windows test steps set `BALUN_REQUIRE_GST_FACTORIES=1`, so a
  playback test fails, rather than skips, when a GStreamer factory is missing (`ci.yml`).

#### macOS native closure (H0.4)

`scripts/macos_native_closure.py` reads bounded Mach-O headers and every architecture's load
commands for every native member: executables, helpers, frameworks, and loaded GStreamer and
pixbuf modules. Every dependency outside `/usr/lib/`, `/System/Library/Frameworks/`, and
`/System/Library/PrivateFrameworks/` must resolve to a compatible slice inside the app. The check
refuses an external run-path candidate, even when a bundled one follows, and also refuses absolute
non-system install names, bare relative names, missing dependencies, symlink escapes, malformed
headers, and dyld environment overrides. The packager repeats the check after ad-hoc signing,
after the runtime probe, and on the read-only reopened DMG. The relocated playback probe runs
under a `sandbox-exec` profile that denies reads from the Homebrew prefixes. The launcher accepts
its install key only as 16 hex digits and creates its cache under `umask 077`. Tests:
`scripts/test_macos_native_closure.py` (portable fixtures, plus real Mach-O files and an isolated
launch on the macOS lane) and `scripts/test-macos-package-policy.sh`. This is packaging evidence,
not a decoder sandbox, and it does not assert that the system libraries exist on older macOS.

#### Windows packages (H0.5, H1.1, H1.2)

- `build-windows.ps1` stages only its plugin closure and the DLLs those import, applying the deny
  policy at every copy, during import traversal, over the completed tree, and in the reopened
  ZIP. A packaged `balun.exe` must be a GUI-subsystem image.
- The packaged runtime probe runs the staged app with every `GST_*`, GIO, and proxy variable
  removed, `PATH` set to `System32`, and a fresh `GST_REGISTRY` that is deleted afterwards. The
  Rust side (`src/playback/platform_runtime.rs`) refuses any other inherited policy variable and
  writes its sentinel last.
- **Probe receipt (H0.5):** version 3 binds the whole staged tree, with ordinals, paths, member
  types, sizes, and SHA-256 hashes. It also binds the profile, packaging helper, Cargo manifest
  and lock, component policy, and Inno recipe, within fixed budgets. Reparse points, hard links,
  unsafe paths, and alternate data streams are refused. Tests: `scripts/test-windows-probe-receipt.ps1`;
  the native lanes also change one probed DLL's timestamp and require rejection.
- **Policy snapshot (H1.2):** the policy file is opened once with `FILE_FLAG_OPEN_REPARSE_POINT`.
  The handle must name a regular single-link file. A bounded byte snapshot is decoded strictly,
  hashed against the reviewed digest, and parsed, and no pathname is read again. Tests:
  `scripts/test-windows-component-policy.ps1` and `scripts/test-build-windows-routing.ps1`.
- **Completed installer (H1.1):** the [installer inspection gate](windows-installer-inspection.md)
  lists the compiled installer with a pinned tool that runs nothing, compares it with staging,
  then extracts it into fresh scratch space. The extracted tree is checked again and probed, and
  the installer's hash is checked before and after. Test:
  `scripts/test-windows-installer-policy.ps1`.

#### Android package

- Only `release.yml`'s `android-sign` job holds the release key, through the `android-release`
  environment. It checks out no code, takes the APK by its exact artifact name, and checks the
  signing certificate's SHA-256. Pull requests, CI, and the canary use a throwaway key.
- `android/build.sh` reopens the APK and requires exactly the staged files, exactly the reviewed
  permissions, and no import beyond the built libraries and Android's own. The reviewed
  permissions are `INTERNET`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MEDIA_PLAYBACK`,
  `WAKE_LOCK`, and `REORDER_TASKS`. The script also applies the component policy to the reopened
  tree. The playback service is not exported. Its notification names no channel or device, and it
  stops playback on its own controls, on a call, on loss of audio focus, on unplugged headphones,
  or when Android refuses to run it.
- The APK carries the licence files of each library built from `android/subprojects` and of
  each linked Rust crate.

#### Release source and provenance (H2.1, H2.3)

- A release runs on its annotated tag, whose commit must be on `main`. `scripts/release-source.sh`
  refuses a branch run, a lightweight or misnamed tag, a tag moved since the run began, another
  checkout, and a commit off `main`. `scripts/release_check.py` checks every version declaration.
  Tests: `scripts/test-release-source.sh` and `scripts/test_release_check.py`, in CI and before
  every release.
- `checksums` requires the exact inventory of 13 public files and `SHA256SUMS.txt`. `attest`,
  the only job that can request an OIDC token, checks out nothing and attests every listed file.
- `verify-provenance` checks every file as a user would, with `scripts/verify-release-provenance.sh`
  from a sparse checkout of the tagged commit. The attestation must name this repository's
  `release.yml`, the tag, its commit, and a GitHub-hosted runner.
- **Verifier test (H2.3, 2026-12-27).** `scripts/test-verify-release-provenance.sh` verifies
  against v0.3.0's attestation and Sigstore's trusted root, both committed under
  `tests/fixtures/provenance/`. Only the release file itself is downloaded, and its SHA-256 must
  match a pinned digest. The real file must verify. The test refuses another commit, tag, or
  repository, an appended byte, an unattested file, a short SHA, a branch name, a leading zero, a
  missing file argument, a prerelease tag, and a missing file. CI runs it.
- `publish` checks out nothing, uploads exactly the release files after checking them against
  the attested sums, and creates a draft only. It refuses a published release, or a draft holding
  any other file.
- **Package canary (2026-12-27).** `canary.yml` runs `package.yml`, the release's own package
  jobs, from the latest `main` every Monday. It signs, attests, and publishes nothing.

#### Bundled native libraries

The DMG, the Windows packages, and the APK carry their own GStreamer, FFmpeg, GLib, GTK, and
related libraries; a fix reaches users only with a Balun release. The daily
`bundled-libraries.yml` (`scripts/bundled_versions.py`; test: `scripts/test_bundled_versions.py`)
compares Homebrew's and MSYS2's current versions, and upstream releases of the Android package's
GStreamer, FFmpeg, GLib, GTK, Pango, HarfBuzz, and FreeType, with those recorded at the last
release. It opens an issue when one moves. The APK's other sources are checked by hand before each
release ([how](../android/README.md#layout)).

#### Repository settings ([#172])

On 2026-12-27, branch protection on `main` requires a pull request and 11 status checks: Linux
quality, Linux desktop, Desktop metadata, Flatpak (x86_64), Lint, MSRV, Security audit, macOS
compile smoke, Windows compile smoke, Windows ARM64 compile smoke, and Android / APK. It forbids
force pushes and deletion. Dependabot security updates, secret scanning, push protection, and
private vulnerability reporting are on. CodeRabbit reviews pull requests when its limit allows
([`CONTRIBUTING.md`](../CONTRIBUTING.md#pull-requests)). These are repository settings; no test
checks them.

### Threat boundary

- Checksums and attestations bind each file to the workflow, tag, commit, and a GitHub-hosted
  runner. They do not identify every build input: runner images, packages installed during the
  build, the Rust bootstrap, and the Flatpak runtime stay mutable (H2.2, H2.3). The maintainer
  deferred their pinning, and H2.4's containment, on 2026-09-24; neither is an accepted
  exception ([remaining scope](build-input-pins.md#remaining-h22-scope)).
- Tags are unsigned, so the tag's author is not verified (H2.1). Whoever can push a `v` tag can
  run that tag's release with the Android key; only the maintainer can push.
- The Linux archive validators assume trusted local build output; native archive inspection is
  not contained (H2.4).
- The Flatpak jobs' containers run `--privileged` so `flatpak-builder` can start bubblewrap. Their
  token is read-only, and they hold no secrets. Their host is an ephemeral GitHub-hosted runner,
  but a privileged container is not a host security boundary.
- Non-major Dependabot updates merge automatically once the required checks pass. The rule
  requires no approving review, does not apply to administrators, and does not require a branch
  to be up to date before merging.
- The desktop packages are not code-signed: the DMG is ad-hoc signed and not notarized.
- The `android-release` environment's own deployment rules could not be read through the API for
  this review. The rules above are the workflow's.

### Accepted exceptions

| Exception | Accepted | Review trigger |
| --- | --- | --- |
| Unsigned annotated release tags | Maintainer: for v0.1.0 (P4.5); signing held 2026-09-17 and kept deferred 2026-09-24; tag signing still paused when H2.1 resumed 2026-12-12 ([ledger](task.md#h2--beta-release-assurance)) | When trusted signers are designated |
| One Android release key, held in `android-release`; other signing paused | Maintainer, 2026-12-11 ([ledger](task.md#h2--beta-release-assurance)) | — |
| Privileged Flatpak build containers | Recorded by the 2026-09-03 review, its framing corrected by the [September review](archive/review-and-backlog-proposal-2026-09.md); no named approver | — |
| The packaged Windows app uses GStreamer's per-user registry cache under `%LOCALAPPDATA%`, shared with any other GStreamer there; it holds plugin metadata only. | Recorded by the 2026-09-03 review; no named approver | — |
| `avformat` imports the generic `libbluray`, which the component policy allows; no decryption component ships. | Component policy; recorded by the 2026-09-03 review | — |

### Findings

- Open: H2.1, H2.2, H2.3, H2.4, and H1.3/H1.4, and the bundled-library rebuild in [#275] (see
  [Follow-ups](#follow-ups)).
- [#172] (P2) closed 2026-11-23 by the maintainer, who turned on the settings above: required
  checks (10 when it closed; Android / APK has been added since), Dependabot alerts and security
  updates, and the CodeRabbit wording in `CONTRIBUTING.md`.

## 5. Tuner allocation, playback, and native code

### Guaranteed now

- **One fetch path.** The only stream fetch is `stream_body` in `StreamTransport::start`
  (`src/playback/transport.rs`). It is reached from `SourcePolicy::install`, on the pipeline that
  `PlaybackSession::begin_tune` builds for one `StreamSelection`. A selection comes only from a
  channel row's activation or a settled channel step (`activation_selection`, `step_selection`,
  `src/ui/channel_sidebar.rs`). The controller authorizes it without I/O
  (`resolve_stream_handoff`). It must name the current generation and the selected device, a
  channel in the current lineup that is not protected, and an origin that is still authorized.
  Each tune uses one reader thread and one connection. Nothing tunes at launch, and no preload,
  thumbnail, guide, or PSIP path exists. Tests:
  `stream_handoff_is_current_generation_origin_checked_and_url_redacted`
  (`src/controller/runtime.rs`);
  `fake_device_end_to_end_reaches_the_controller_handoff_and_transport_eos`
  (`src/playback/fake_device_e2e.rs`).
- **Metadata takes no tuner.** Device selection, inspection, and `--inspect` fetch only
  `discover.json` and `lineup.json` (`DeviceSnapshotResolver`, `fetch_device_snapshot`), and
  `LineupChannel::stream_url` is private to the crate. Test:
  `snapshot_verifies_identity_before_requesting_the_lineup` (`src/hdhr/lineup.rs`), which allows
  exactly two requests.
- **A burst of channel steps tunes once (2026-12-27).** Channel up and down move the highlight at
  once, and tune only after steps pause for 500 ms (`CHANNEL_STEP_SETTLE`,
  `src/controller/settle.rs`). A burst therefore cannot use up a device's tuners. Tests:
  `ten_channel_steps_within_a_second_tune_the_one_tuner_once` (`src/controller/settle.rs`), against
  a one-tuner fake device, with no busy refusal allowed;
  `channel_steps_name_each_channel_and_tune_only_the_last` (*display*,
  `src/ui/player_view.rs`).
- **The fake device refuses like a tuner (2026-12-27).** The test-only fake device
  (`src/hdhr/fake_device.rs`, compiled only for desktop tests) answers HTTP 503 and records a
  busy event when every tuner is serving. A test that claims release now fails if a stream was
  left open. Test: `a_stream_beyond_the_tuner_count_is_refused_busy_until_a_tuner_is_free`. The
  settle and deadline tests require no busy event.
- **Every exit releases the stream.** `SourcePolicy::retire` cancels the transport, and
  `begin_tune` retires the predecessor first. Stop, a device change, and window close call
  `PlaybackSession::stop`, and `retire_active` joins the reader, feeder, and pipeline within five
  seconds or quarantines them. Startup and retirement share one lifecycle lock (H0.2,
  [correction](playback.md#source-startup-and-retirement-correction-2026-09-17)). Tests:
  `fake_device_window_releases_tuners_on_device_change_mutation_and_close` (*display*,
  `src/ui/window.rs`); `fake_device_production_session_tunes_switches_and_releases_the_tuner`
  and `fake_device_production_session_failure_releases_the_tuner` (*display*,
  `src/playback/fake_device_e2e.rs`);
  `rapid_replacement_joins_the_predecessor_while_the_successor_streams`
  (`src/playback/transport.rs`).
- **Unusable media fails and frees the tuner (V2.1, 2026-12-27).** Eight seconds after a tune's
  first body bytes, it must have decoded a picture, or sound if the stream has no video. If not,
  it fails with its own message and releases its tuner (`USABLE_MEDIA_DEADLINE`,
  `src/playback/session.rs`). The timer runs on the GTK main context. A superseded, stopped, or
  failed tune never reports it. Tests:
  `bytes_without_usable_media_by_the_deadline_fail_and_retire_the_owner`,
  `the_usable_media_deadline_counts_from_the_first_body_bytes`,
  `a_decoded_picture_or_sound_without_video_meets_the_usable_media_deadline`, and
  `superseded_stopped_or_failed_tunes_never_report_the_usable_media_deadline`
  (`src/playback/session.rs`);
  `fake_device_trickle_without_media_fails_by_the_deadline_and_releases_the_tuner` and
  `fake_device_superseded_or_stopped_trickle_tunes_never_report_the_deadline`
  (`src/playback/fake_device_e2e.rs`), which trickle bytes from a fake channel.
- **A switch keeps a copy, not the old pipeline.** The last frame is held as a detached memory
  copy, for at most three seconds, while the predecessor is torn down. Test:
  `a_switch_holds_a_detached_copy_of_the_last_frame_until_the_next_one` (*display*,
  `src/ui/player_view.rs`).
- **Live-hardware tests never run by accident.** They compile only for desktop tests, are
  `#[ignore]`, and need `BALUN_LIVE_HARDWARE=1`. CI and the build helpers pass `--ignored` only
  with `--exact` names of runtime probes and display smokes (`scripts/test-desktop-lifecycle.sh`,
  `scripts/build-linux.sh`, `scripts/build-macos.sh`).
- **Unsafe Rust is confined.** `src/lib.rs` forbids unsafe code on every target except Windows
  and Android. `src/main.rs`, `src/bin/balun-discover.rs`, and `build.rs` forbid it everywhere,
  and `Cargo.toml` denies it. On Windows only `src/discovery/changes/windows.rs` allows it: three
  IP Helper registrations, their callbacks, and their cancellation. On Android only
  `src/android.rs` allows it: the entry point, directory setup for GLib, fontconfig, and
  GStreamer, the log copy, and the Java calls. Each unsafe block has a SAFETY note. The compiler
  enforces this.

### Threat boundary

- Native decoders, plugins, sinks, and graphics drivers run in the application process, and
  share its memory. Rust's lint does not confine them.
- A native call can block the UI and the close path before any timed wait. The five-second
  teardown deadline limits only waits that come after synchronous native work returns. Test:
  `synchronous_native_stalls_outlive_the_later_state_wait_deadline`
  (`src/playback/native_failure_study.rs`).
- Network progress does not prove useful media. The usable-media deadline covers only a tune's
  first decoded output, and its timer runs on the main context, so a blocked native call delays
  it too. Media that decodes and then stops is bounded only by the idle-read deadline and Stop.
- Balun closes its connection, but the device frees the tuner on its own idle timer.

### Accepted exceptions

| Exception | Accepted | Review trigger |
| --- | --- | --- |
| In-process native decoding with the limits above (H3.5) | `jm2`, 2026-09-17 ([native media boundary](native-media-failure-boundary.md#maintainer-approved-boundary)) | Before beta; any reproduced native hang |

### Findings

- Open: continuing media progress, and the packaged first-frame, switch, and release budgets
  (V2.1, [#63]).

## History

These dates explain a current boundary. Earlier reviews' remaining statements are superseded by
the sections above.

### 2026-09-03 review (P4.3) and 2026-09-04 delta check

The first review audited `main` at `8c0df0e`, and the Flatpak package as merged in `946a2ee`; the
delta check re-checked `2e1a8c0`. Their fixes stay: the settings file's explicit 0600 mode,
commit-pinned `actions/checkout` and `actions/upload-artifact`, redacting `Debug` for
`DiscoveryObservation` and `LocatorClaim`, and the test that transport errors drop the URL. Their
statements on route providers, the approval store, the routed runner, an unpinned Inno Setup, a
release that uploaded only diagnostics, and a missing macOS package no longer describe the code.

### 2026-09-17 routed-send correction (H0.1)

[#85] showed that the interface-pinned routed sender checked authority before it awaited write
readiness, but not after. The fix checked authority, the deadline, and both kernel pin views
after readiness and before every nonblocking attempt and retry. V2.9 removed the sender and its
regressions on 2026-09-24. The rule it set now governs subnet search: check authority at the send
boundary, after readiness, on every attempt and retry (`ScanContext::send`,
`revocation_after_readiness_prevents_every_send_including_a_retry`).

### 2026-09-17 overclaims corrected (H3.1, #111, #125)

Three earlier claims were wrong, which is why §3 states what Balun discards rather than what
devices send:

- **Serde errors.** The review said serde errors could never include a URL. [#93] showed a
  mistyped field echoing one, and H3.1 replaced them with categories and positions.
- **Native error text.** The review said a constant pipeline URI made native error text safe, but
  a plugin can put stream values into error text, caps, and stream IDs. The [#111] correction
  reduced native reports to closed labels.
- **Playback descriptions.** These interpreted markup, so a name containing `&` could break a
  status description. The [#125] correction escaped them at the widget boundary, and [#166] later
  covered every status page.

### 2026-09-17 H3.3 dispositions and H3.5

H3.3 added routed pacing jitter, CLI admission and the shared exact-target budget, and a
newer-schema quarantine; the [dispositions](archive/discovery-low-findings-2026-09.md) record the
library-loopback and fingerprint-key acceptances. The same day the maintainer accepted the
[native media boundary](native-media-failure-boundary.md) (H3.5), which superseded the first
review's unconditional teardown bound.

### 2026-09-24 route-derived discovery retired (V2.9)

V2.9 ([#181], [ADR-0003](architecture/adr-0003-retire-route-derived-discovery.md)) removed the
route providers, the approval policy and store, the fresh-route gate, the monitored runner, the
interface-pinned sender, and the routed approval interface. Findings about them, including
[#156], need no further action. The approved-range scanner kept at the time was replaced a day
later by subnet search.

### 2026-09-25 typed-subnet search (V2.4)

V2.4 ([#206]) added the desktop's **Search a subnet** and moved `balun-discover
--approved-range` onto the [typed-subnet contract](typed-subnet-discovery.md) (§1).

### 2026-12-11 and 2026-12-12 Android packages and release provenance

The maintainer designated one Android release key (V2.10), and resumed H2.1 and H2.3 for
tag-run releases and build provenance; tag signing stays paused (§4).

### 2026-12-27 changes covered here

The usable-media deadline, the fake device's busy refusal, channel-step coalescing, Android's
polled network-change source, the package canary ([#177]), the decoder probes ([#174]), required
GStreamer factories in CI ([#163]), the provenance verifier test, and the translated
`balun-discover` output.

## Follow-ups

Open items only:

- **H2.1 ([#183]):** designate trusted signers; tags stay unsigned until then.
- **H2.2 ([#184]):** pin or review the remaining build inputs, among them the runner images, the
  packages that builds and decoder probes install, the Rust bootstrap, and the Flatpak runtime
  ([remaining scope](build-input-pins.md#remaining-h22-scope)).
- **H2.3 ([#185]):** add native build-input identity to the provenance, after H2.2.
- **H2.4 ([#186]):** contain native archive inspection; the validators assume trusted local
  output until then.
- **H1.3 and H1.4 ([#91]):** inventory each shipped native runtime with an SBOM, then define
  advisory-driven rebuilds (H1.4 deferred on 2026-09-24).
- **[#275]:** rebuild the macOS, Windows, and Android packages with the bundled-library updates
  reported since v0.3.0.
- **V2.1 ([#63]):** supervise continuing media progress, and re-take the packaged first-frame,
  switch, and release budgets.
- **V2.11 ([#64]):** give Android a route signal or accept the gap, run the poller on a device,
  and test that Android offers no subnet-search readiness.
- **V2.10 ([#64]):** confirm a released APK on a phone and a laptop. Android 12 to 15 and a
  packaged runtime probe are not covered yet.
- **H4.3 ([#188]):** validate packaged accessibility, which the [#125] and [#166] fixes did not
  cover.
- **Android device-to-device transfer (no issue):** add `android:dataExtractionRules`, or accept
  that the profile can move to a new device (§2).
- **Controller exit (no issue):** show a notice when the controller thread ends; [#194] left
  this undone (§1).
- **Before beta (owner `jm2`):** review the H3.5 boundary, the delivery boundary, the library
  loopback acceptance, and the settings boundary, as their triggers require.
- **Next review:** re-audit every log site added after this commit (§3).

[#63]: https://github.com/jm2/balun/issues/63
[#64]: https://github.com/jm2/balun/issues/64
[#85]: https://github.com/jm2/balun/issues/85
[#91]: https://github.com/jm2/balun/issues/91
[#93]: https://github.com/jm2/balun/issues/93
[#111]: https://github.com/jm2/balun/issues/111
[#125]: https://github.com/jm2/balun/issues/125
[#148]: https://github.com/jm2/balun/issues/148
[#152]: https://github.com/jm2/balun/issues/152
[#156]: https://github.com/jm2/balun/issues/156
[#163]: https://github.com/jm2/balun/issues/163
[#166]: https://github.com/jm2/balun/issues/166
[#172]: https://github.com/jm2/balun/issues/172
[#174]: https://github.com/jm2/balun/issues/174
[#177]: https://github.com/jm2/balun/issues/177
[#181]: https://github.com/jm2/balun/issues/181
[#183]: https://github.com/jm2/balun/issues/183
[#184]: https://github.com/jm2/balun/issues/184
[#185]: https://github.com/jm2/balun/issues/185
[#186]: https://github.com/jm2/balun/issues/186
[#187]: https://github.com/jm2/balun/issues/187
[#188]: https://github.com/jm2/balun/issues/188
[#189]: https://github.com/jm2/balun/pull/189
[#194]: https://github.com/jm2/balun/pull/194
[#206]: https://github.com/jm2/balun/pull/206
[#236]: https://github.com/jm2/balun/pull/236
[#275]: https://github.com/jm2/balun/issues/275

# Localization

V2.6 ([issue #74](https://github.com/jm2/balun/issues/74)) remains open. The first
slice provides the shared catalog, startup selection, application menu, its
tooltip/accessibility label, and the About description. A follow-on slice adds
navigation titles, player-control copy, playback progress and failures, and device dialogs.
Subnet search copy is translated too. Later slices add plural forms, the channel and
device sidebars, the window's device-search notices, the
[`balun-discover` help and messages](#command-line-diagnostic), and the
[desktop entry and AppStream metadata](#desktop-and-appstream-metadata). Layout evidence and
native-speaker review of the translations remain pending.

## Catalog and startup contract

Balun uses [rust-i18n 4](https://docs.rs/rust-i18n/4.2.2/rust_i18n/) and
[sys-locale](https://docs.rs/sys-locale/0.3.2/sys_locale/), matching Tributary's
framework and initial locale set:

| Catalog | Language |
| --- | --- |
| `de` | German |
| `en` | English |
| `es` | Spanish |
| `fr` | French |
| `it` | Italian |
| `ja` | Japanese |
| `ko` | Korean |
| `nl` | Dutch |
| `pl` | Polish |
| `pt-BR` | Brazilian Portuguese |
| `ru` | Russian |
| `zh-CN` | Simplified Chinese |
| `zh-TW` | Traditional Chinese |

`locales/<locale>.yml` files compile into one GTK-free library backend. There is no
runtime catalog file loading, profile override, download, or live language switch.
`build.rs` watches the catalog directory so a translation-only edit rebuilds the
embedded tables. The YAML parser is used at build time and by catalog tests.

Desktop startup initializes the backend before creating widgets. Like Tributary,
one named, joined thread gives the generated initializer an explicit 8 MiB stack
as the catalogs grow. Subsequent initialization calls retain the first result and
selected locale. Platform packaging probes return before localization startup.

Selection walks the OS preferences returned by `sys-locale` (at most 32) and
uses the first one with a shipped catalog, as GTK and libadwaita do for their
own strings; English is used when none matches. For example, `LANGUAGE=ca:es`
selects `es`, and macOS `[pt-PT, pt-BR]` selects `pt-BR`. Each preference is
normalized for underscores and ASCII case, with POSIX encoding/modifier suffixes
removed. An exact catalog wins, then `zh-Hans[-…]` maps to `zh-CN` and
`zh-Hant[-…]` to `zh-TW`, then `zh-HK` and `zh-MO` map to `zh-TW` and `zh-SG`
to `zh-CN`, then a shipped base language is tried. For example, `de_DE.UTF-8`
selects `de`; `fr-CA` selects `fr`. Unsupported, missing, or overlong
identifiers and identifiers with empty or non-alphanumeric components match
nothing. Regional-only catalogs do not imply support for their whole language:
`pt-PT` and bare `zh` match nothing on their own.

On Linux, `sys-locale` checks `LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, then `LANG`.
For a deterministic manual check with a display available:

```sh
env -u LANGUAGE -u LC_ALL -u LC_MESSAGES LANG=de_DE.UTF-8 \
  cargo run --locked --features desktop --bin balun
```

The application menu, About description, navigation titles, player controls, and
playback progress, startup status, and session errors are translated, along with
the Find, Forget, and Remember device copy, device-search notices, subnet search, the
channel and device sidebars, and the unsaved-settings notice. Brand names, tuner-provided
names, and diagnostics stay as they are. The native GTK/libadwaita controls also depend on
the platform's own translations and locale setup.

## Adding presentation text

Use a literal key in a `rust_i18n::t!` call in the shared presentation module and
add it to **every** catalog. Keep translated text in presentation helpers so the
desktop and `balun-discover` share the backend without duplicating it.
Retain mnemonic underscores only in menu action labels; tooltips and accessible
names share their plain-text key. Brands, channel names, guide content, URLs,
trace fields, and domain diagnostics do not become translation keys.

English is the runtime fallback for a missing translation. Tests inspect raw
catalog keys before fallback and compare each value with the compiled backend;
missing or extra keys, missing locales, empty translations, and placeholder-name
mismatches fail `cargo test`.
Locale selection and explicit lookups have portable tests. Linux child-process
tests verify actual `LANG` startup, absent/unsupported fallback, and repeated
initialization without changing the parent test process's global locale.

```sh
cargo test --locked --lib localization::
```

Translation quality, mnemonic usability, long-string layout, screen-reader
announcements, and native menus still need review across the platform matrix.
Catalog parity alone does not establish those outcomes. Complete V2.6 alongside
the H4.3 accessibility evidence and the remaining CLI and desktop-metadata copy.

The plural forms, the channel- and device-sidebar copy, and the device-search notices
were machine-written for every non-English catalog, matching each catalog's existing
terms. They need review by native speakers (wave 4) before V2.6 closes.

## Plural forms

rust-i18n 4 interpolates `%{count}` but does not choose a plural form. A counted
message is therefore a catalog map with one form per
[CLDR cardinal category](https://cldr.unicode.org/index/cldr-spec/plural-rules) its
language uses, and `localization::plural` picks the form for an integer count:

| Catalogs | Forms |
| --- | --- |
| `en`, `de`, `es`, `it`, `nl` | `one` (1), `other` |
| `fr`, `pt-BR` | `one` (0 and 1), `other` |
| `pl` | `one` (1), `few` (2–4, 22–24, …), `many` (0, 5–21, …), `other` |
| `ru` | `one` (1, 21, …), `few` (2–4, 22–24, …), `many` (0, 5–20, …), `other` |
| `ja`, `ko`, `zh-CN`, `zh-TW` | `other` |

Polish and Russian keep `other`, CLDR's fractional form, although integer counts
never select it. CLDR's `many` for exact millions in French, Spanish, Italian, and
Portuguese is left out; Balun's counts stay far below it. A missing form falls back
to the locale's `other` form, then to English. Counts are plain digits, without
digit grouping.

The names `zero`, `one`, `two`, `few`, `many`, and `other` are reserved as the last
segment of a catalog key. The catalog test requires every locale to carry exactly
the forms its language uses for each counted message, and each form to use the
placeholders of English `other`. A counted phrase includes the words that govern
its noun, such as "at most %{count} requests", so each language can choose the case
that context needs; Russian uses the genitive after "не более". Portable tests check
the selection rules and selected forms in every catalog.

Device rows count tuners and addresses this way, the subnet-search
confirmation states its request budget this way, and `balun-discover` uses it for
its counted messages.

## Navigation and player controls

The device header and navigation page share their title key. Channel, live-TV,
and combined navigation pages use the same catalog. Player-control labels cover
volume, mute/unmute, stop, enter/exit fullscreen, the video accessible name,
playback-status tooltip, and the desktop's idle-inhibition reason. Playback session
errors and startup/idle copy are described below.

Tooltips and accessible names share translated text. The mute toggle retains a
stable translated name while its checked state conveys muting; its tooltip
switches to the translated unmute action. Fullscreen label/tooltip updates still
follow the compositor-confirmed state. `F11`, `Escape`, and GTK shortcut syntax
remain language-independent.

Portable tests check distinct action names and navigation titles in all thirteen
catalogs. The display-backed lifecycle script repeats its production player
binding test in an isolated German-locale process, including fullscreen
transitions and translated tooltip checks. This native CI check supplements the
English control/session smoke; it does not establish screen-reader output or
long-string layout quality on every platform.

## Playback progress

Header labels cover stopped, connecting, playing, buffering, and unavailable
states. Buffering headers and descriptions interpolate the same percentage,
clamped to 0–100. Connecting descriptions interpolate device/channel display
names into the selected template; values are never translated or recursively
expanded as placeholders. The status-page boundary escapes the complete message
once before markup rendering, preserving ampersands and markup-like names.

Portable tests check percentage bounds and uninterpreted display names in every
catalog, plus explicit translated templates. The English/German native player
smoke checks status transitions and parses the widget's actual descriptions back
to their literal text. Fallback device/channel names and session failure messages
use the same startup locale, as described below.

## Playback startup

The initial status page and the same page restored after Stop use translated
ready, missing-component, and initialization-failure messages. The presentation
helper matches the typed initialization error exhaustively; it never translates
or interpolates native error text. Version numbers and required factory names
remain literal values. Domain errors and tracing retain their English diagnostics.

All thirteen catalogs carry these messages and their recovery hint that discovery
and lineup inspection remain available. Portable playback tests exercise every
initialization category, preserved runtime versions, literal component values,
and selected German/French results. The English/German native player smoke checks
the initial message and its restoration after Stop, including literal markup
round trips. Native layout and translation-quality review remain outstanding.

## Playback failures

All thirteen catalogs translate busy, unavailable-channel, rejected-request,
offline, missing-codec/plugin, protected-channel, no-usable-media, and
internal-error messages.
Each description is a complete localized message including its recovery hint;
there is no English suffix assembled at runtime. Known codec identifiers such as
`AC-4` and `H.264` stay literal while audio/video wording is translated. Generic
startup failure and the distinct close-before-retuning instruction after a
teardown failure are translated too. Domain errors and tracing remain unchanged.

The helper accepts closed failure categories and admitted device/channel display
names. Native exception text does not enter its API. Snapshot fallback names and
bare channel-number labels use the same locale. Values are interpolated once;
the player still escapes the completed description at the GTK markup boundary.

Portable tests cover every category and known codec across the thirteen catalogs,
literal placeholder-like display names, English fallback, and selected translated
results. The native English/German player smoke verifies the actual failure,
teardown, and generic status widgets and their literal descriptions. These checks
do not complete translation-quality, long-string, or screen-reader acceptance.

The no-usable-media title and description (`failure.no_media_title` and
`failure.no_media_description`, added December 27, 2026 with the usable-media
deadline) were machine-written for every non-English catalog, reusing each
catalog's existing recovery sentence. They need review by native speakers
(wave 4) before V2.6 closes.

## Device dialogs

Find device by address translates the dialog, entry label, response buttons,
validation messages, and matching launcher tooltip/accessibility name. Typed
address/hostname failures select fixed catalog messages; rejected input never
becomes a translation parameter. The existing parser, entry bounds, canonical
admission, close-time clearing, and language-independent response IDs are retained.

Forget device translates the context-menu action, confirmation, and completion
notices, including the session-only notice when settings are read-only. Cancel
remains the default and close response. Device names are interpolated once into
a plain-text dialog body, so markup and placeholder-looking text remain literal.
The existing session and persistence behavior is unchanged. Remember device, offered
in its place for a device with nothing remembered, translates its action and its
saved, session-only, and unavailable notices.

The window's notices for a search by address or name are translated too: searching,
busy, found, replaced, each way a search can settle without a reply, and each
name-resolution failure. They are fixed messages that never repeat the entered address or
name, nor the resolver's own error.

Catalog/placeholder parity and portable presentation tests cover all thirteen
locales, rejected-input privacy, literal device names, distinct search notices, and the
distinct session-only notice. Existing dialog admission tests still cover cancellation and consumption
after close-time clearing. Packaged dialog layout, screen-reader announcements,
and translation quality remain part of the outstanding V2.6/H4.3 evidence.

## Subnet search

The **Search a subnet** action, entry dialog, validation messages, confirmation,
Forget subnet, progress/result statuses, and sidebar banners are translated.
Validation selects fixed catalog messages and never repeats rejected input. The
only interpolated values are the validated, canonical subnet and its candidate
and request counts, and text containing them is rendered as plain text.

Portable tests check the exact scope and budget in every confirmation, rejected
input privacy, incomplete-versus-failed wording, and translated copy for every
status across all thirteen catalogs. Layout, screen-reader announcements, and
translation quality remain part of the outstanding V2.6/H4.3 evidence.

## Channel sidebar

The channel pane's list, spinner, search entry, favorites filter, and Reload
channels action have translated tooltips and accessible names. The status pages for
no selected device, loading, an empty lineup, each lineup failure, and filters that
hide every row are translated too, as are the row icons' tooltips and the HD badge.
The Reload label matches the unavailable-channel failure copy that names it.

The search placeholder names the window's search shortcut: `⌘F` on macOS, and
elsewhere the catalog's own key label, such as `Strg+F` in German. Each row's
accessible name and tooltip come from a catalog template holding the channel number,
its name, and its shown details (favorite, protected, high definition), joined by the
catalog's separator, such as `、` in Japanese and Chinese. Lineup numbers and names are
interpolated once and never translated or expanded as placeholders.

Portable tests check the template's order, literal names, platform shortcuts, distinct
failure copy, and that every state has translated text in all thirteen catalogs.

## Channel switching

The channel header's previous and next channel buttons take their tooltips and accessible
names from the `channel_switching` group. Their shortcuts, `Ctrl+Page Up` and `Ctrl+Page Down`
(`⌘` on macOS), are exposed as accessible key shortcuts in GTK's language-independent syntax
and are not translated. A portable test checks that both names are translated and distinct in
all thirteen catalogs.

## Device sidebar

The device pane's list, spinner, Refresh and Stop actions, and row icon have translated
tooltips and accessible names; the Refresh tooltip names `F5` on every platform. The empty
pages for local and exact-address discovery, their failures, and the banners kept above
listed devices are translated, as are the network-change notices. Subnet and incomplete
searches keep the subnet-search copy described above.

A device row's title joins the device name and DeviceID, and its subtitle joins the model,
tuner count, preferred address, and address count, with the catalog's separator (` · `, or
`・` in Japanese). Counts use the plural forms above. The row's accessible name is a catalog
template of its title and subtitle. Names, model numbers, DeviceIDs, and addresses are
interpolated once and never translated or expanded as placeholders.

Portable tests check row text, plural counts, literal names, the Refresh shortcut, and that
every discovery outcome has translated copy in all thirteen catalogs.

## Command-line diagnostic

`balun-discover` selects its language at startup exactly as the desktop does, with the same
quiet English fallback, from the GTK-free library. Its help, usage errors, error messages, the
subnet-search scope and outcome summaries, the empty-result line, and the inspection prose
diagnostics come from the `cli` catalog group. Errors are printed as one translated message
(previously Rust's debug form); every failure still exits with status 1, and help and success
with 0.

Output that a script might read is not catalog text and stays English, byte for byte, in every
locale: each `key=value` record line on standard output or standard error (device observations,
advertised-URL presence, probe counters and limits, the probe budget, inspection summaries, and
the probe-issue and inspection-route-issue lines, including their category words), option
names, and exit statuses. Typed arguments are quoted with Rust's escaping before interpolation,
so control characters are never printed, and domain diagnostics inside a message (for example an
operating-system error) keep their English text.

Counted phrases use the [plural forms](#plural-forms): the action and address-length limits,
the subnet-search request budget (the desktop confirmation's own phrase), the requests sent and
refused, and the inspected devices and locators. Labeled values such as `addresses: 510` and
the report-limit values stay count-neutral. The usage text is pre-wrapped in each catalog at 80
terminal columns, counting East Asian wide characters as two; tests check that width, the option
names, and the limits it states in every locale. Library tests render every message and every
plural form in every catalog; unit tests pin the record lines in all thirteen locales; and Linux
integration tests run the real binary under `LANG` for German, Japanese, French, unsupported,
and absent locales.

```sh
env -u LANGUAGE -u LC_ALL -u LC_MESSAGES LANG=de_DE.UTF-8 \
  cargo run --locked --bin balun-discover -- --help
```

The `cli` translations were machine-written and still need native-speaker review.

## Desktop and AppStream metadata

The `desktop_entry` catalog group is the single source of the desktop entry's `GenericName`,
`Comment`, and `Keywords` and of the AppStream `summary` and component `description` (its
paragraph and feature list). Its `summary` is both the desktop `Comment` and the AppStream
summary, and today matches the About description. `Name` is the brand and stays `Balun` in
every language; release notes and the screenshot caption stay English.

`data/io.github.jm2.Balun.desktop` carries `Key[xx]=` lines and
`data/io.github.jm2.Balun.metainfo.xml` carries `xml:lang` elements for every non-English
catalog, using gettext tags (`pt_BR`, `zh_CN`, `zh_TW`). Library tests regenerate those parts
of both files from the catalogs and fail if the committed files differ, so edit the catalogs
and then rewrite the files:

```sh
BALUN_UPDATE_DESKTOP_METADATA=1 cargo test --locked --lib localization::desktop_entry
```

The same tests check that keywords end with `;` and include `HDHomeRun`, and that values are
single plain-text lines without placeholders. `desktop-file-validate`,
`appstreamcli validate --no-net` (the CI `desktop-metadata` job), and
`appstream-util validate-relax` (the RPM build) accept the translated files, and
`appstreamcli compose` carries each language's summary, description, and keywords into the
software catalog.

The `desktop_entry` translations were machine-written and still need native-speaker review.

//! `balun-discover` presentation: help, errors, and prose summaries.
//!
//! Only text meant for a person is translated. Report records (lines of
//! `key=value` fields, including the category words inside them), option
//! names, and exit codes are not catalog text: they stay English in every
//! locale so scripts read the same bytes. Arguments a person typed are quoted
//! with Rust's escaping before interpolation, and domain diagnostics such as
//! operating-system errors keep their English text inside translated copy.
//! Counted phrases use the language's plural forms; labeled tallies such as
//! `addresses: 510` and report-limit values are count-neutral.

use std::borrow::Cow;
use std::time::Duration;

use crate::discovery::{
    DiscoveryError, InvalidExactDiscoveryTarget, InvalidTypedSubnetScope, SubnetAdmissionError,
    SubnetScanError, SubnetScanIncomplete, TypedSubnetScope,
};
use crate::domain::DeviceId;
use crate::hdhr::DeviceInspectionError;
use crate::localization::plural;

/// Invocation forms, printed literally under the translated heading.
pub const SYNOPSIS: &str = "  balun-discover
  balun-discover [--inspect] --local
  balun-discover [--inspect] --target <IP> [--target <IP> ...]
  balun-discover [--inspect] --approved-range <PRIVATE-CIDR>";

/// The complete `--help` text in `locale`.
pub fn usage(locale: &str) -> String {
    format!(
        "{}\n{SYNOPSIS}\n\n{}",
        rust_i18n::t!("cli.usage_heading", locale = locale),
        rust_i18n::t!("cli.usage", locale = locale)
    )
}

/// One complete error report for standard error.
pub fn error_line(locale: &str, message: &str) -> Cow<'static, str> {
    rust_i18n::t!("cli.error", locale = locale, message = message)
}

/// One human-readable `balun-discover` message.
#[derive(Clone, Copy, Debug)]
pub enum Message<'a> {
    MissingTarget,
    MissingRange,
    DuplicateRange,
    /// An unrecognized argument, exactly as typed.
    UnknownOption(&'a str),
    TooManyActions {
        maximum: usize,
    },
    /// A rejected `--target` value, exactly as typed.
    InvalidTarget {
        value: &'a str,
        error: InvalidExactDiscoveryTarget,
    },
    /// A rejected `--approved-range` value, exactly as typed.
    InvalidRange {
        value: &'a str,
        error: InvalidTypedSubnetScope,
    },
    ObservationUnavailable,
    ObservationTimeout(Duration),
    SubnetCancelled,
    SubnetAdmission(SubnetAdmissionError),
    SubnetScan(SubnetScanError),
    /// The invocation's final failure after an incomplete subnet search.
    SubnetIncomplete(SubnetScanIncomplete),
    /// The scope and budget a subnet search is about to spend.
    SubnetScope(TypedSubnetScope),
    /// What a finished subnet search sent, and whether it probed everything.
    SubnetOutcome {
        requests: usize,
        refused: usize,
        incomplete: Option<SubnetScanIncomplete>,
    },
    Discovery(&'a DiscoveryError),
    Inspection(DeviceInspectionError),
    InspectionFailed {
        failed: usize,
        attempted: usize,
    },
    NoTuners,
    NoSupportedLocator(DeviceId),
    LocatorsFailed {
        device: DeviceId,
        supported: usize,
    },
}

impl Message<'_> {
    /// Render this message in `locale`, quietly using English for any other.
    #[must_use]
    pub fn render(self, locale: &str) -> Cow<'static, str> {
        match self {
            Self::MissingTarget => rust_i18n::t!("cli.missing_target", locale = locale),
            Self::MissingRange => rust_i18n::t!("cli.missing_range", locale = locale),
            Self::DuplicateRange => rust_i18n::t!("cli.duplicate_range", locale = locale),
            Self::UnknownOption(option) => rust_i18n::t!(
                "cli.unknown_option",
                locale = locale,
                option = format!("{option:?}")
            ),
            Self::TooManyActions { maximum } => {
                plural::counted(locale, "cli.too_many_actions", count(maximum))
            }
            Self::InvalidTarget { value, error } => rust_i18n::t!(
                "cli.invalid_target",
                locale = locale,
                value = format!("{value:?}"),
                reason = target_reason(locale, error)
            ),
            Self::InvalidRange { value, error } => rust_i18n::t!(
                "cli.invalid_range",
                locale = locale,
                value = format!("{value:?}"),
                reason = range_reason(locale, error)
            ),
            Self::ObservationUnavailable
            | Self::SubnetAdmission(SubnetAdmissionError::ObservationUnavailable) => {
                rust_i18n::t!("cli.observation_unavailable", locale = locale)
            }
            Self::ObservationTimeout(limit) => rust_i18n::t!(
                "cli.observation_timeout",
                locale = locale,
                limit = format!("{limit:?}")
            ),
            Self::SubnetCancelled => rust_i18n::t!("cli.subnet_cancelled", locale = locale),
            Self::SubnetAdmission(SubnetAdmissionError::Stale) => {
                rust_i18n::t!("cli.subnet_stale", locale = locale)
            }
            Self::SubnetScan(SubnetScanError::Busy) => {
                rust_i18n::t!("cli.subnet_busy", locale = locale)
            }
            Self::SubnetScan(SubnetScanError::Request) => {
                rust_i18n::t!("cli.subnet_request", locale = locale)
            }
            Self::SubnetScan(SubnetScanError::Interfaces) => {
                rust_i18n::t!("cli.subnet_interfaces", locale = locale)
            }
            Self::SubnetIncomplete(reason) => rust_i18n::t!(
                "cli.subnet_incomplete",
                locale = locale,
                reason = incomplete_reason(locale, reason)
            ),
            Self::SubnetScope(scope) => rust_i18n::t!(
                "cli.subnet_scope",
                locale = locale,
                subnet = scope.to_string(),
                candidates = scope.candidate_count().to_string(),
                budget = plural::counted(
                    locale,
                    "subnet_search.at_most_requests",
                    count(scope.maximum_request_attempts())
                )
            ),
            Self::SubnetOutcome {
                requests,
                refused,
                incomplete: None,
            } => rust_i18n::t!(
                "cli.subnet_complete",
                locale = locale,
                sent = plural::counted(locale, "cli.requests_sent", count(requests)),
                refused = plural::counted(locale, "cli.requests_refused", count(refused))
            ),
            Self::SubnetOutcome {
                requests,
                refused,
                incomplete: Some(reason),
            } => rust_i18n::t!(
                "cli.subnet_stopped",
                locale = locale,
                reason = incomplete_reason(locale, reason),
                sent = plural::counted(locale, "cli.requests_sent", count(requests)),
                refused = plural::counted(locale, "cli.requests_refused", count(refused))
            ),
            Self::Discovery(DiscoveryError::Cancelled) => {
                rust_i18n::t!("cli.discovery_cancelled", locale = locale)
            }
            Self::Discovery(error) => rust_i18n::t!(
                "cli.discovery_failed",
                locale = locale,
                error = error.to_string()
            ),
            Self::Inspection(DeviceInspectionError::Registry(error)) => rust_i18n::t!(
                "cli.inspection_registry",
                locale = locale,
                error = error.to_string()
            ),
            Self::Inspection(DeviceInspectionError::Cancelled) => {
                rust_i18n::t!("cli.inspection_cancelled", locale = locale)
            }
            Self::Inspection(DeviceInspectionError::Deadline { deadline }) => rust_i18n::t!(
                "cli.inspection_deadline",
                locale = locale,
                deadline = format!("{deadline:?}")
            ),
            Self::Inspection(DeviceInspectionError::ReportLimit {
                field,
                actual,
                maximum,
            }) => rust_i18n::t!(
                "cli.inspection_report_limit",
                locale = locale,
                field = field,
                actual = actual.to_string(),
                maximum = maximum.to_string()
            ),
            Self::InspectionFailed { failed, attempted } => rust_i18n::t!(
                "cli.inspection_failed",
                locale = locale,
                failed = failed.to_string(),
                devices = plural::counted(locale, "cli.of_discovered_devices", count(attempted))
            ),
            Self::NoTuners => rust_i18n::t!("cli.no_tuners", locale = locale),
            Self::NoSupportedLocator(device) => rust_i18n::t!(
                "cli.inspection_no_locator",
                locale = locale,
                device = device.to_string()
            ),
            Self::LocatorsFailed { device, supported } => rust_i18n::t!(
                "cli.inspection_locators_failed",
                locale = locale,
                device = device.to_string(),
                tried = plural::counted(locale, "cli.locators_tried", count(supported))
            ),
        }
    }
}

/// A count for [`plural::counted`].
fn count(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// Fixed copy for each typed `--target` rejection.
fn target_reason(locale: &str, error: InvalidExactDiscoveryTarget) -> Cow<'static, str> {
    match error {
        InvalidExactDiscoveryTarget::Empty => rust_i18n::t!("cli.target_empty", locale = locale),
        InvalidExactDiscoveryTarget::TooLong { maximum } => {
            plural::counted(locale, "cli.target_too_long", count(maximum))
        }
        InvalidExactDiscoveryTarget::ControlCharacter => {
            rust_i18n::t!("cli.target_control_character", locale = locale)
        }
        InvalidExactDiscoveryTarget::InvalidSyntax => {
            rust_i18n::t!("cli.target_syntax", locale = locale)
        }
        InvalidExactDiscoveryTarget::UnicastRequired => {
            rust_i18n::t!("cli.target_unicast", locale = locale)
        }
        InvalidExactDiscoveryTarget::Ipv4MappedIpv6Unsupported => {
            rust_i18n::t!("cli.target_ipv4_mapped", locale = locale)
        }
        InvalidExactDiscoveryTarget::LinkLocalIpv6ScopeRequired => {
            rust_i18n::t!("cli.target_link_local", locale = locale)
        }
        InvalidExactDiscoveryTarget::ScopedIpv6Unsupported => {
            rust_i18n::t!("cli.target_scoped", locale = locale)
        }
    }
}

/// Fixed copy for each typed `--approved-range` rejection.
fn range_reason(locale: &str, error: InvalidTypedSubnetScope) -> Cow<'static, str> {
    match error {
        InvalidTypedSubnetScope::InvalidSyntax => {
            rust_i18n::t!("cli.range_syntax", locale = locale)
        }
        InvalidTypedSubnetScope::Noncanonical => {
            rust_i18n::t!("cli.range_noncanonical", locale = locale)
        }
        InvalidTypedSubnetScope::TooWide => rust_i18n::t!("cli.range_too_wide", locale = locale),
        InvalidTypedSubnetScope::NotPrivate => {
            rust_i18n::t!("cli.range_not_private", locale = locale)
        }
    }
}

/// Why a subnet search stopped early, as a clause that follows a colon.
fn incomplete_reason(locale: &str, reason: SubnetScanIncomplete) -> Cow<'static, str> {
    match reason {
        SubnetScanIncomplete::Deadline => rust_i18n::t!("cli.incomplete_deadline", locale = locale),
        SubnetScanIncomplete::DeviceLimit => {
            rust_i18n::t!("cli.incomplete_device_limit", locale = locale)
        }
        SubnetScanIncomplete::NetworkChanged => {
            rust_i18n::t!("cli.incomplete_network_changed", locale = locale)
        }
        SubnetScanIncomplete::Cancelled => {
            rust_i18n::t!("cli.incomplete_cancelled", locale = locale)
        }
        SubnetScanIncomplete::Unprobed => {
            rust_i18n::t!("cli.incomplete_unprobed", locale = locale)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localization::SUPPORTED_LOCALES;

    /// Terminal columns, counting East Asian wide characters as two.
    fn columns(line: &str) -> usize {
        line.chars()
            .map(|character| match u32::from(character) {
                0x1100..=0x115F
                | 0x2E80..=0x303E
                | 0x3041..=0x33FF
                | 0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xA960..=0xA97F
                | 0xAC00..=0xD7A3
                | 0xF900..=0xFAFF
                | 0xFE30..=0xFE4F
                | 0xFF00..=0xFF60
                | 0xFFE0..=0xFFE6 => 2,
                _ => 1,
            })
            .sum()
    }

    /// Every message, with typed values that make each variant distinct.
    fn messages() -> Vec<Message<'static>> {
        static DISCOVERY: DiscoveryError = DiscoveryError::Task(String::new());
        let scope: TypedSubnetScope = "192.168.2.0/23".parse().unwrap();
        let device = DeviceId::new(0x105A_1232).unwrap();
        let mut messages = vec![
            Message::MissingTarget,
            Message::MissingRange,
            Message::DuplicateRange,
            Message::UnknownOption("--bogus"),
            Message::TooManyActions { maximum: 32 },
            Message::ObservationUnavailable,
            Message::ObservationTimeout(Duration::from_secs(10)),
            Message::SubnetCancelled,
            Message::SubnetAdmission(SubnetAdmissionError::ObservationUnavailable),
            Message::SubnetAdmission(SubnetAdmissionError::Stale),
            Message::SubnetScan(SubnetScanError::Busy),
            Message::SubnetScan(SubnetScanError::Request),
            Message::SubnetScan(SubnetScanError::Interfaces),
            Message::SubnetScope(scope),
            Message::SubnetOutcome {
                requests: 1020,
                refused: 2,
                incomplete: None,
            },
            Message::Discovery(&DISCOVERY),
            Message::Discovery(&DiscoveryError::Cancelled),
            Message::Inspection(DeviceInspectionError::Cancelled),
            Message::Inspection(DeviceInspectionError::Deadline {
                deadline: Duration::from_secs(3),
            }),
            Message::Inspection(DeviceInspectionError::ReportLimit {
                field: "observations",
                actual: 65,
                maximum: 64,
            }),
            Message::InspectionFailed {
                failed: 1,
                attempted: 2,
            },
            Message::NoTuners,
            Message::NoSupportedLocator(device),
            Message::LocatorsFailed {
                device,
                supported: 2,
            },
        ];
        for error in [
            InvalidExactDiscoveryTarget::Empty,
            InvalidExactDiscoveryTarget::TooLong { maximum: 64 },
            InvalidExactDiscoveryTarget::ControlCharacter,
            InvalidExactDiscoveryTarget::InvalidSyntax,
            InvalidExactDiscoveryTarget::UnicastRequired,
            InvalidExactDiscoveryTarget::Ipv4MappedIpv6Unsupported,
            InvalidExactDiscoveryTarget::LinkLocalIpv6ScopeRequired,
            InvalidExactDiscoveryTarget::ScopedIpv6Unsupported,
        ] {
            messages.push(Message::InvalidTarget {
                value: "tuner.example",
                error,
            });
        }
        for error in [
            InvalidTypedSubnetScope::InvalidSyntax,
            InvalidTypedSubnetScope::Noncanonical,
            InvalidTypedSubnetScope::TooWide,
            InvalidTypedSubnetScope::NotPrivate,
        ] {
            messages.push(Message::InvalidRange {
                value: "10.7.8.1/24",
                error,
            });
        }
        for reason in [
            SubnetScanIncomplete::Deadline,
            SubnetScanIncomplete::DeviceLimit,
            SubnetScanIncomplete::NetworkChanged,
            SubnetScanIncomplete::Cancelled,
            SubnetScanIncomplete::Unprobed,
        ] {
            messages.push(Message::SubnetIncomplete(reason));
            messages.push(Message::SubnetOutcome {
                requests: 1020,
                refused: 2,
                incomplete: Some(reason),
            });
        }
        messages
    }

    #[test]
    fn english_usage_is_unchanged() {
        assert_eq!(
            usage("en"),
            "\
Usage:
  balun-discover
  balun-discover [--inspect] --local
  balun-discover [--inspect] --target <IP> [--target <IP> ...]
  balun-discover [--inspect] --approved-range <PRIVATE-CIDR>

No arguments performs ordinary local-interface discovery.
--inspect also fetches bounded device metadata and lineup counts; it never
starts a stream or allocates a tuner.
--approved-range searches one canonical RFC 1918 subnet, /23 through /32, and
is this invocation's confirmation of that subnet and its request budget: at
most 510 addresses, two requests each, 64 requests per second, 30 seconds.
The system's current routing selects the path. It needs network-change
observation, stops if the network changes, and is never repeated.
At most 32 actions and one approved range are accepted per invocation.
--target uses the desktop's unicast address rules and bounded reply budget."
        );
    }

    #[test]
    fn usage_keeps_options_limits_and_terminal_width_in_every_locale() {
        for locale in SUPPORTED_LOCALES {
            let text = usage(locale);
            let (heading, rest) = text.split_once('\n').unwrap();
            assert_eq!(heading, rust_i18n::t!("cli.usage_heading", locale = locale));
            assert!(rest.starts_with(SYNOPSIS), "{locale}");
            for literal in [
                "--inspect",
                "--approved-range",
                "--target",
                "1918",
                "/23",
                "/32",
                "510",
                "64",
                "30",
                "32",
            ] {
                assert!(text.contains(literal), "{locale}: {literal}");
            }
            for line in text.lines() {
                assert!(columns(line) <= 80, "{locale}: {line}");
            }
            if locale != "en" {
                assert_ne!(text, usage("en"), "{locale}");
            }
        }
        assert_eq!(usage("unsupported"), usage("en"));
    }

    #[test]
    fn every_message_is_translated_and_keeps_its_values() {
        let messages = messages();
        for locale in SUPPORTED_LOCALES {
            for message in &messages {
                let text = message.render(locale);
                let english = message.render("en");
                assert!(!text.trim().is_empty(), "{locale}: {message:?}");
                assert!(!text.contains("%{"), "{locale}: {text}");
                if locale != "en" {
                    assert_ne!(text, english, "{locale}: {message:?}");
                }
                // Typed values appear literally; typed arguments stay quoted.
                for value in [
                    "\"--bogus\"",
                    "\"tuner.example\"",
                    "\"10.7.8.1/24\"",
                    "192.168.2.0/23",
                    "105A1232",
                    "observations",
                ] {
                    assert_eq!(
                        text.contains(value),
                        english.contains(value),
                        "{locale}: {value} in {text}"
                    );
                }
            }
            let scope = Message::SubnetScope("192.168.2.0/23".parse().unwrap()).render(locale);
            for value in ["192.168.2.0/23", "510", "1020"] {
                assert!(scope.contains(value), "{locale}: {scope}");
            }
        }
    }

    #[test]
    fn english_messages_keep_their_wording() {
        for (message, expected) in [
            (
                Message::UnknownOption("--providers"),
                "unknown option \"--providers\"",
            ),
            (
                Message::InvalidRange {
                    value: "10.7.8.1/24",
                    error: InvalidTypedSubnetScope::Noncanonical,
                },
                "invalid approved range \"10.7.8.1/24\": enter the network address without host \
                 bits or alternate spelling",
            ),
            (
                Message::InvalidTarget {
                    value: "localhost",
                    error: InvalidExactDiscoveryTarget::InvalidSyntax,
                },
                "invalid targeted address \"localhost\": enter an address without a hostname, \
                 URL, CIDR range, or port",
            ),
            (
                Message::SubnetIncomplete(SubnetScanIncomplete::NetworkChanged),
                "subnet search incomplete: the network changed",
            ),
            (
                Message::SubnetScope("192.168.2.0/23".parse().unwrap()),
                "subnet search: 192.168.2.0/23 as entered; addresses: 510; outbound request \
                 budget: at most 1020 requests; the system's current routing selects the path",
            ),
            (
                Message::SubnetOutcome {
                    requests: 1020,
                    refused: 2,
                    incomplete: Some(SubnetScanIncomplete::Deadline),
                },
                "subnet search incomplete: the 30-second deadline expired; 1020 outbound \
                 requests sent; 2 requests refused by the system and not retried",
            ),
            (
                Message::Discovery(&DiscoveryError::Cancelled),
                "discovery was cancelled",
            ),
            (
                Message::TooManyActions { maximum: 32 },
                "too many actions; at most 32 actions are accepted per invocation",
            ),
            (
                Message::InspectionFailed {
                    failed: 1,
                    attempted: 2,
                },
                "inspection failed for 1 of 2 discovered devices",
            ),
            (
                Message::LocatorsFailed {
                    device: DeviceId::new(0x105A_1232).unwrap(),
                    supported: 1,
                },
                "inspection issue: 105A1232 failed on every supported HTTP locator; 1 locator \
                 tried",
            ),
        ] {
            assert_eq!(message.render("en"), expected);
        }
        assert_eq!(error_line("en", "x"), "Error: x");
    }

    #[test]
    fn counts_use_each_language_plural_forms() {
        let outcome = |requests, refused| Message::SubnetOutcome {
            requests,
            refused,
            incomplete: None,
        };
        for (locale, message, expected) in [
            (
                "en",
                outcome(1, 0),
                "subnet search complete; 1 outbound request sent; 0 requests refused by the \
                 system and not retried",
            ),
            (
                "fr",
                outcome(2, 0),
                "recherche de sous-réseau terminée ; 2 requêtes sortantes envoyées ; 0 requête \
                 refusée par le système et non réessayée",
            ),
            (
                "ru",
                outcome(21, 3),
                "поиск в подсети завершён; отправлен 21 исходящий запрос; 3 запроса отклонены \
                 системой и не повторялись",
            ),
            (
                "ru",
                outcome(1020, 5),
                "поиск в подсети завершён; отправлено 1020 исходящих запросов; 5 запросов \
                 отклонено системой и не повторялось",
            ),
            (
                "pl",
                Message::TooManyActions { maximum: 32 },
                "za dużo akcji; na jedno wywołanie dozwolone są najwyżej 32 akcje",
            ),
            (
                "pl",
                Message::TooManyActions { maximum: 25 },
                "za dużo akcji; na jedno wywołanie dozwolonych jest najwyżej 25 akcji",
            ),
            (
                "de",
                Message::InspectionFailed {
                    failed: 1,
                    attempted: 1,
                },
                "die Inspektion ist für 1 von 1 gefundenen Gerät fehlgeschlagen",
            ),
            (
                "ja",
                Message::InspectionFailed {
                    failed: 2,
                    attempted: 3,
                },
                "検出された3台のデバイスのうち2台の検査に失敗しました",
            ),
        ] {
            assert_eq!(message.render(locale), expected, "{locale}");
        }

        // Every form of every counted message renders its count.
        let device = DeviceId::new(0x105A_1232).unwrap();
        for locale in SUPPORTED_LOCALES {
            for count in [0, 1, 2, 5, 21, 22, 112] {
                for message in [
                    Message::TooManyActions { maximum: count },
                    Message::InvalidTarget {
                        value: "tuner.example",
                        error: InvalidExactDiscoveryTarget::TooLong { maximum: count },
                    },
                    outcome(count, count),
                    Message::InspectionFailed {
                        failed: 0,
                        attempted: count,
                    },
                    Message::LocatorsFailed {
                        device,
                        supported: count,
                    },
                ] {
                    let text = message.render(locale);
                    assert!(text.contains(&count.to_string()), "{locale}: {text}");
                    assert!(!text.contains("%{"), "{locale}: {text}");
                }
            }
        }
    }

    #[test]
    fn interpolated_text_is_never_expanded_again() {
        let option = "--%{message}%{option}";
        for locale in SUPPORTED_LOCALES {
            let message = Message::UnknownOption(option).render(locale);
            assert!(message.contains("\"--%{message}%{option}\""), "{locale}");
            let line = error_line(locale, &message);
            assert!(line.contains(&*message), "{locale}: {line}");
        }
        // Control characters in typed arguments are escaped, not printed.
        let message = Message::UnknownOption("--\u{1b}[31m").render("en");
        assert_eq!(message, "unknown option \"--\\u{1b}[31m\"");
    }
}

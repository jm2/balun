//! Device-dialog presentation. Parser failures carry no entered values, and
//! remembered display names are interpolated once into plain-text dialog bodies.
//! Search and name-resolution outcomes are fixed copy: they never name the
//! entered address or name, nor the resolver's error.

use std::borrow::Cow;

use crate::controller::{DiscoveryFailure, DiscoveryKind, DiscoveryStatus};
use crate::discovery::{
    HostnameResolutionError, InvalidExactDiscoveryTarget, InvalidHostnameTarget,
};

/// Localized labels shared by the Find dialog and its accessible controls.
pub struct FindLabels {
    pub title: Cow<'static, str>,
    pub description: Cow<'static, str>,
    pub target: Cow<'static, str>,
    pub cancel: Cow<'static, str>,
    pub find: Cow<'static, str>,
}

impl FindLabels {
    /// Resolve the complete label set using the currently selected locale.
    pub fn current() -> Self {
        Self::for_locale(&rust_i18n::locale())
    }

    /// Resolve one explicit locale without changing process-wide language state.
    fn for_locale(locale: &str) -> Self {
        Self {
            title: rust_i18n::t!("device_dialogs.find_title", locale = locale),
            description: rust_i18n::t!("device_dialogs.find_description", locale = locale),
            target: rust_i18n::t!("device_dialogs.target", locale = locale),
            cancel: rust_i18n::t!("device_dialogs.cancel", locale = locale),
            find: rust_i18n::t!("device_dialogs.find", locale = locale),
        }
    }
}

/// Confirmation, action, and persistence-result copy for forgetting a device.
pub struct ForgetLabels {
    pub menu: Cow<'static, str>,
    pub heading: Cow<'static, str>,
    pub cancel: Cow<'static, str>,
    pub forget: Cow<'static, str>,
    pub forgotten: Cow<'static, str>,
    pub forgotten_session: Cow<'static, str>,
}

impl ForgetLabels {
    /// Resolve confirmation and result labels using the current locale.
    pub fn current() -> Self {
        Self::for_locale(&rust_i18n::locale())
    }

    /// Keep the persistent and session-only outcomes distinct in one locale.
    fn for_locale(locale: &str) -> Self {
        Self {
            menu: rust_i18n::t!("device_dialogs.forget_menu", locale = locale),
            heading: rust_i18n::t!("device_dialogs.forget_heading", locale = locale),
            cancel: rust_i18n::t!("device_dialogs.cancel", locale = locale),
            forget: rust_i18n::t!("device_dialogs.forget", locale = locale),
            forgotten: rust_i18n::t!("device_dialogs.forgotten", locale = locale),
            forgotten_session: rust_i18n::t!("device_dialogs.forgotten_session", locale = locale),
        }
    }
}

/// Action and result copy for remembering a device found without an entry.
pub struct RememberLabels {
    pub menu: Cow<'static, str>,
    pub remembered: Cow<'static, str>,
    pub remembered_session: Cow<'static, str>,
    pub unavailable: Cow<'static, str>,
}

impl RememberLabels {
    /// Resolve the action and result labels using the current locale.
    pub fn current() -> Self {
        Self::for_locale(&rust_i18n::locale())
    }

    /// Keep the persistent and session-only outcomes distinct in one locale.
    fn for_locale(locale: &str) -> Self {
        Self {
            menu: rust_i18n::t!("device_dialogs.remember_menu", locale = locale),
            remembered: rust_i18n::t!("device_dialogs.remembered", locale = locale),
            remembered_session: rust_i18n::t!("device_dialogs.remembered_session", locale = locale),
            unavailable: rust_i18n::t!("device_dialogs.remember_unavailable", locale = locale),
        }
    }
}

/// Toasts about finding a device by its entered address or name.
pub struct FindNotices {
    /// A search of the entered address started.
    pub searching: Cow<'static, str>,
    /// The search could not be queued; the address or name can be retried.
    pub busy_address: Cow<'static, str>,
    pub busy_name: Cow<'static, str>,
    /// The entered address answered, so it is remembered.
    pub found: Cow<'static, str>,
    /// Another discovery took the lane before the search finished.
    pub replaced: Cow<'static, str>,
}

impl FindNotices {
    /// Resolve the notices using the currently selected locale.
    #[must_use]
    pub fn current() -> Self {
        Self::for_locale(&rust_i18n::locale())
    }

    fn for_locale(locale: &str) -> Self {
        Self {
            searching: rust_i18n::t!("device_dialogs.find_searching", locale = locale),
            busy_address: rust_i18n::t!("device_dialogs.find_busy_address", locale = locale),
            busy_name: rust_i18n::t!("device_dialogs.find_busy_name", locale = locale),
            found: rust_i18n::t!("device_dialogs.find_found", locale = locale),
            replaced: rust_i18n::t!("device_dialogs.find_replaced", locale = locale),
        }
    }
}

/// The toast for a search of an entered address that settled in `status`
/// without a reply, or `None` while it runs or once it answered. A settled
/// operation of another kind replaced the search.
#[must_use]
pub fn find_failure(kind: DiscoveryKind, status: DiscoveryStatus) -> Option<Cow<'static, str>> {
    find_failure_in(&rust_i18n::locale(), kind, status)
}

fn find_failure_in(
    locale: &str,
    kind: DiscoveryKind,
    status: DiscoveryStatus,
) -> Option<Cow<'static, str>> {
    let key = match (kind, status) {
        (DiscoveryKind::Exact, DiscoveryStatus::Ready | DiscoveryStatus::Refreshing) => {
            return None;
        }
        (DiscoveryKind::Exact, DiscoveryStatus::NoResponse) => "device_dialogs.find_no_reply",
        (
            DiscoveryKind::Exact,
            DiscoveryStatus::Failed(DiscoveryFailure::ExactTargetLimitReached),
        ) => "device_dialogs.find_address_limit",
        (DiscoveryKind::Exact, DiscoveryStatus::Failed(_)) => "device_dialogs.find_failed",
        (DiscoveryKind::Exact, DiscoveryStatus::Idle) => "device_dialogs.find_stopped",
        _ => "device_dialogs.find_replaced",
    };
    Some(rust_i18n::t!(key, locale = locale))
}

/// Why a device name could not be turned into addresses, by category only.
#[must_use]
pub fn resolution_failure(error: HostnameResolutionError) -> Cow<'static, str> {
    resolution_failure_in(&rust_i18n::locale(), error)
}

fn resolution_failure_in(locale: &str, error: HostnameResolutionError) -> Cow<'static, str> {
    let key = match error {
        HostnameResolutionError::Busy => "device_dialogs.resolution_busy",
        HostnameResolutionError::Timeout => "device_dialogs.resolution_timeout",
        // The resolver's own error kind stays in diagnostics.
        HostnameResolutionError::Lookup(_) => "device_dialogs.resolution_failed",
        HostnameResolutionError::NoUsableAddress => "device_dialogs.resolution_no_address",
        HostnameResolutionError::ControllerStopped => "device_dialogs.shutting_down",
    };
    rust_i18n::t!(key, locale = locale)
}

/// Interpolate the display name once; callers must render the result as plain text.
pub fn forget_description(device: &str) -> Cow<'static, str> {
    forget_description_in(&rust_i18n::locale(), device)
}

/// Translate the template before substituting the literal device display name.
fn forget_description_in(locale: &str, device: &str) -> Cow<'static, str> {
    rust_i18n::t!(
        "device_dialogs.forget_description",
        locale = locale,
        device = device
    )
}

/// Describe an address rejection without accepting or echoing the rejected input.
pub fn address_validation(error: InvalidExactDiscoveryTarget) -> Cow<'static, str> {
    address_validation_in(&rust_i18n::locale(), error)
}

/// Exhaustively map typed address failures to fixed copy for one locale.
fn address_validation_in(locale: &str, error: InvalidExactDiscoveryTarget) -> Cow<'static, str> {
    match error {
        InvalidExactDiscoveryTarget::Empty => {
            rust_i18n::t!("device_dialogs.enter_target", locale = locale)
        }
        InvalidExactDiscoveryTarget::TooLong { .. }
        | InvalidExactDiscoveryTarget::ControlCharacter => {
            rust_i18n::t!("device_dialogs.numeric_address", locale = locale)
        }
        InvalidExactDiscoveryTarget::InvalidSyntax => {
            rust_i18n::t!("device_dialogs.address_syntax", locale = locale)
        }
        InvalidExactDiscoveryTarget::UnicastRequired => {
            rust_i18n::t!("device_dialogs.unicast", locale = locale)
        }
        InvalidExactDiscoveryTarget::Ipv4MappedIpv6Unsupported => {
            rust_i18n::t!("device_dialogs.ipv4_direct", locale = locale)
        }
        InvalidExactDiscoveryTarget::LinkLocalIpv6ScopeRequired => {
            rust_i18n::t!("device_dialogs.link_local", locale = locale)
        }
        InvalidExactDiscoveryTarget::ScopedIpv6Unsupported => {
            rust_i18n::t!("device_dialogs.scoped", locale = locale)
        }
    }
}

/// Describe a hostname rejection using only its value-free failure category.
pub fn hostname_validation(error: InvalidHostnameTarget) -> Cow<'static, str> {
    hostname_validation_in(&rust_i18n::locale(), error)
}

/// Exhaustively map typed hostname failures without interpolating user input.
fn hostname_validation_in(locale: &str, error: InvalidHostnameTarget) -> Cow<'static, str> {
    match error {
        InvalidHostnameTarget::Empty => {
            rust_i18n::t!("device_dialogs.enter_target", locale = locale)
        }
        InvalidHostnameTarget::TooLong { .. } | InvalidHostnameTarget::ControlCharacter => {
            rust_i18n::t!("device_dialogs.hostname_characters", locale = locale)
        }
        InvalidHostnameTarget::InvalidSyntax => {
            rust_i18n::t!("device_dialogs.hostname_syntax", locale = locale)
        }
        InvalidHostnameTarget::IpAddressLiteral => {
            rust_i18n::t!("device_dialogs.unicast", locale = locale)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::{DiscoveryEntry, InvalidDiscoveryEntry};
    use crate::localization::SUPPORTED_LOCALES;

    /// Exercise real parser failures across every catalog and check input privacy.
    #[test]
    fn rejected_entries_never_reach_translated_validation_copy() {
        for locale in SUPPORTED_LOCALES {
            for value in [
                "private-tuner-name_example",
                "http://198.51.100.247/private-token",
                "198.51.100.247:65001",
                "fe80::247%private-scope",
            ] {
                let message = match DiscoveryEntry::parse(value).unwrap_err() {
                    InvalidDiscoveryEntry::Address(error) => address_validation_in(locale, error),
                    InvalidDiscoveryEntry::Hostname(error) => hostname_validation_in(locale, error),
                };
                for marker in [value, "198.51.100.247", "private-", "fe80::247"] {
                    assert!(!message.contains(marker), "{locale}");
                }
                assert!(!message.starts_with("device_dialogs."), "{locale}");
            }
        }
        assert_eq!(
            address_validation_in("de", InvalidExactDiscoveryTarget::Ipv4MappedIpv6Unsupported),
            "Geben Sie die IPv4-Adresse direkt ein."
        );
        assert_eq!(
            hostname_validation_in("fr", InvalidHostnameTarget::Empty),
            "Saisissez l’adresse IP ou le nom d’hôte d’un appareil."
        );
    }

    /// Check literal name substitution and distinguish saved versus session-only outcomes.
    #[test]
    fn confirmation_preserves_literal_names_and_distinguishes_session_only_forgetting() {
        let device = "Tuner <b>Room & %{device}</b>";
        for locale in SUPPORTED_LOCALES {
            let body = forget_description_in(locale, device);
            assert_eq!(body.matches(device).count(), 1, "{locale}");
            let find = FindLabels::for_locale(locale);
            let forget = ForgetLabels::for_locale(locale);
            assert_eq!(find.cancel, forget.cancel);
            assert_ne!(forget.forgotten, forget.forgotten_session, "{locale}");
            for example in ["192.168.1.20", "fd00::20", "tuner.example"] {
                assert!(find.description.contains(example), "{locale}");
            }
        }
        assert_eq!(
            FindLabels::for_locale("de").title,
            "Gerät über Adresse suchen"
        );
        assert_eq!(ForgetLabels::for_locale("fr").forget, "Oublier");
    }

    /// Remember reads as its own action and outcome, translated in every catalog.
    #[test]
    fn remember_labels_are_translated_and_distinguish_session_only_remembering() {
        let english = RememberLabels::for_locale("en");
        for locale in SUPPORTED_LOCALES {
            let remember = RememberLabels::for_locale(locale);
            assert_ne!(remember.menu, ForgetLabels::for_locale(locale).menu);
            assert_ne!(remember.remembered, remember.remembered_session, "{locale}");
            if locale != "en" {
                for (text, english) in [
                    (&remember.menu, &english.menu),
                    (&remember.remembered, &english.remembered),
                    (&remember.remembered_session, &english.remembered_session),
                    (&remember.unavailable, &english.unavailable),
                ] {
                    assert_ne!(text, english, "{locale}");
                }
            }
        }
        assert_eq!(english.menu, "Remember device");
        assert_eq!(
            RememberLabels::for_locale("de").remembered,
            "Gerät gespeichert."
        );
    }

    fn resolution_errors() -> [HostnameResolutionError; 5] {
        [
            HostnameResolutionError::Busy,
            HostnameResolutionError::Timeout,
            HostnameResolutionError::Lookup(std::io::ErrorKind::NotFound),
            HostnameResolutionError::NoUsableAddress,
            HostnameResolutionError::ControllerStopped,
        ]
    }

    /// Every search and resolution outcome has distinct translated copy, and
    /// none repeats the resolver's error.
    #[test]
    fn find_outcomes_are_translated_and_distinct() {
        let settled = [
            (DiscoveryKind::Exact, DiscoveryStatus::NoResponse),
            (
                DiscoveryKind::Exact,
                DiscoveryStatus::Failed(DiscoveryFailure::ExactTargetLimitReached),
            ),
            (
                DiscoveryKind::Exact,
                DiscoveryStatus::Failed(DiscoveryFailure::Network),
            ),
            (DiscoveryKind::Exact, DiscoveryStatus::Idle),
            (DiscoveryKind::Local, DiscoveryStatus::Ready),
        ];
        for locale in SUPPORTED_LOCALES {
            let notices = FindNotices::for_locale(locale);
            let mut copy = settled
                .iter()
                .map(|&(kind, status)| find_failure_in(locale, kind, status).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(copy[4], notices.replaced, "{locale}");
            copy.pop();
            copy.extend(resolution_errors().map(|error| resolution_failure_in(locale, error)));
            copy.extend([
                notices.searching,
                notices.busy_address,
                notices.busy_name,
                notices.found,
                notices.replaced,
            ]);
            let distinct = copy.iter().collect::<std::collections::BTreeSet<_>>();
            assert_eq!(distinct.len(), copy.len(), "{locale}");
            for text in &copy {
                assert!(!text.is_empty() && !text.starts_with("device_dialogs."));
                assert!(
                    !text.contains("NotFound") && !text.contains("%{"),
                    "{locale}"
                );
            }
            for status in [DiscoveryStatus::Ready, DiscoveryStatus::Refreshing] {
                assert_eq!(find_failure_in(locale, DiscoveryKind::Exact, status), None);
            }
        }
        assert_eq!(
            find_failure_in("en", DiscoveryKind::Exact, DiscoveryStatus::NoResponse).as_deref(),
            Some("No valid HDHomeRun reply was received from the entered address.")
        );
        assert_eq!(
            resolution_failure_in("en", HostnameResolutionError::Busy),
            "Name resolution is busy. Try an IP address or retry later."
        );
        // The current-locale entry points agree with the explicit ones.
        let locale = rust_i18n::locale();
        assert_eq!(
            FindNotices::current().found,
            FindNotices::for_locale(&locale).found
        );
        assert_eq!(
            find_failure(DiscoveryKind::Exact, DiscoveryStatus::Idle),
            find_failure_in(&locale, DiscoveryKind::Exact, DiscoveryStatus::Idle)
        );
        assert_eq!(
            resolution_failure(HostnameResolutionError::Timeout),
            resolution_failure_in(&locale, HostnameResolutionError::Timeout)
        );
    }
}

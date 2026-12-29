//! Device-sidebar presentation.
//!
//! Device names, model numbers, DeviceIDs, and addresses come from admitted
//! discovery state; they are joined into catalog text once and never
//! translated or expanded as placeholders. Counts use the plural form of the
//! selected language. Discovery copy is fixed: controller snapshots carry no
//! entered address.

use std::borrow::Cow;

use crate::controller::{
    DeviceSummary, DiscoveryFailure, DiscoveryKind, DiscoveryStatus, NetworkChangeSummary,
};

use super::{plural, subnet_search};

/// The refresh shortcut a tooltip names. Mac keyboards send media keys from
/// the top row unless Fn is held, so macOS names Command+R, which also works.
const REFRESH_SHORTCUT: &str = "F5";
const MACOS_REFRESH_SHORTCUT: &str = "⌘R";

/// Labels, tooltips, and accessible names of the device pane's controls.
pub struct DeviceSidebarLabels {
    /// Accessible name of the device list.
    pub devices: Cow<'static, str>,
    /// Accessible name of the discovery spinner.
    pub discovering: Cow<'static, str>,
    /// Refresh tooltip, naming its shortcut, and accessible name.
    pub refresh_tooltip: Cow<'static, str>,
    pub refresh: Cow<'static, str>,
    /// Tooltip and accessible name of the stop action.
    pub stop: Cow<'static, str>,
    /// Tooltip of a row's device icon.
    pub device: Cow<'static, str>,
}

impl DeviceSidebarLabels {
    /// Resolve the complete label set using the currently selected locale.
    #[must_use]
    pub fn current() -> Self {
        Self::for_locale(&rust_i18n::locale(), cfg!(target_os = "macos"))
    }

    fn for_locale(locale: &str, macos: bool) -> Self {
        let shortcut = if macos {
            MACOS_REFRESH_SHORTCUT
        } else {
            REFRESH_SHORTCUT
        };
        Self {
            devices: rust_i18n::t!("device_sidebar.devices", locale = locale),
            discovering: rust_i18n::t!("device_sidebar.discovering", locale = locale),
            refresh_tooltip: rust_i18n::t!(
                "device_sidebar.refresh_tooltip",
                locale = locale,
                shortcut = shortcut
            ),
            refresh: rust_i18n::t!("device_sidebar.refresh", locale = locale),
            stop: rust_i18n::t!("device_sidebar.stop", locale = locale),
            device: rust_i18n::t!("device_sidebar.device", locale = locale),
        }
    }
}

/// A device row's title (its name and DeviceID) and subtitle (its model,
/// tuner count, preferred address, and address count).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceRowText {
    pub title: String,
    pub subtitle: String,
}

impl DeviceRowText {
    /// The row text for `summary` in the currently selected locale.
    #[must_use]
    pub fn new(summary: &DeviceSummary) -> Self {
        Self::for_locale(&rust_i18n::locale(), summary)
    }

    fn for_locale(locale: &str, summary: &DeviceSummary) -> Self {
        let separator = rust_i18n::t!("device_sidebar.detail_separator", locale = locale);
        let primary_name = summary
            .friendly_name()
            .or(summary.model_number())
            .unwrap_or("HDHomeRun");
        let title = format!("{primary_name}{separator}{}", summary.device_id());

        let mut details = Vec::with_capacity(4);
        if let Some(model) = summary
            .model_number()
            .filter(|model| *model != primary_name)
        {
            details.push(Cow::Borrowed(model));
        }
        if let Some(count) = summary.tuner_count() {
            details.push(tuner_count_in(locale, count));
        }
        details.push(Cow::Owned(summary.preferred_locator().to_string()));
        if summary.locator_count() > 1 {
            details.push(address_count_in(locale, summary.locator_count()));
        }
        Self {
            title,
            subtitle: details.join(&*separator),
        }
    }
}

/// A device row's accessible name: its title, then its subtitle if any.
#[must_use]
pub fn row_label(title: &str, subtitle: &str) -> Cow<'static, str> {
    row_label_in(&rust_i18n::locale(), title, subtitle)
}

fn row_label_in(locale: &str, title: &str, subtitle: &str) -> Cow<'static, str> {
    if subtitle.is_empty() {
        return Cow::Owned(title.to_owned());
    }
    rust_i18n::t!(
        "device_sidebar.row_with_details",
        locale = locale,
        title = title,
        details = subtitle
    )
}

/// A device's tuner count, such as "4 tuners".
#[must_use]
pub fn tuner_count(count: u8) -> Cow<'static, str> {
    tuner_count_in(&rust_i18n::locale(), count)
}

fn tuner_count_in(locale: &str, count: u8) -> Cow<'static, str> {
    plural::counted(locale, "device_sidebar.tuner_count", u64::from(count))
}

/// How many addresses a device answered at, such as "2 addresses".
#[must_use]
pub fn address_count(count: usize) -> Cow<'static, str> {
    address_count_in(&rust_i18n::locale(), count)
}

fn address_count_in(locale: &str, count: usize) -> Cow<'static, str> {
    plural::counted(
        locale,
        "device_sidebar.address_count",
        u64::try_from(count).unwrap_or(u64::MAX),
    )
}

/// Title and description of the device pane while it lists no device.
///
/// A subnet search, and any search that stopped short of its scope, uses
/// the subnet-search copy. `issue_count` counts ignored replies of a local
/// discovery that found no usable tuner.
#[must_use]
pub fn discovery_status(
    kind: DiscoveryKind,
    status: DiscoveryStatus,
    issue_count: u16,
) -> (Cow<'static, str>, Cow<'static, str>) {
    discovery_status_in(&rust_i18n::locale(), kind, status, issue_count)
}

fn discovery_status_in(
    locale: &str,
    kind: DiscoveryKind,
    status: DiscoveryStatus,
    issue_count: u16,
) -> (Cow<'static, str>, Cow<'static, str>) {
    if kind == DiscoveryKind::Subnet || matches!(status, DiscoveryStatus::Incomplete(_)) {
        return subnet_search::status_in(locale, status);
    }
    let text = |key: &'static str| -> Cow<'static, str> { rust_i18n::t!(key, locale = locale) };
    let (title, description) = match (kind, status) {
        (DiscoveryKind::Exact, DiscoveryStatus::Idle) => (
            "device_sidebar.exact_stopped_title",
            "device_sidebar.exact_stopped",
        ),
        (DiscoveryKind::Exact, DiscoveryStatus::Refreshing) => (
            "device_sidebar.exact_searching_title",
            "device_sidebar.exact_searching",
        ),
        (DiscoveryKind::Exact, DiscoveryStatus::Ready) => (
            "device_sidebar.exact_ready_title",
            "device_sidebar.exact_ready",
        ),
        (DiscoveryKind::Exact, DiscoveryStatus::NoResponse) => (
            "device_sidebar.exact_none_title",
            "device_sidebar.exact_none",
        ),
        (DiscoveryKind::Local, DiscoveryStatus::Refreshing) => (
            "device_sidebar.local_searching_title",
            "device_sidebar.local_searching",
        ),
        (DiscoveryKind::Local, DiscoveryStatus::Ready) => (
            "device_sidebar.local_none_title",
            if issue_count == 0 {
                "device_sidebar.local_none"
            } else {
                "device_sidebar.local_ignored"
            },
        ),
        (DiscoveryKind::Local, DiscoveryStatus::NoResponse) => (
            "device_sidebar.local_no_reply_title",
            "device_sidebar.local_none",
        ),
        (kind, DiscoveryStatus::Failed(failure)) => (
            match kind {
                DiscoveryKind::Exact => "device_sidebar.exact_failed_title",
                DiscoveryKind::Local | DiscoveryKind::Subnet => "device_sidebar.failed_title",
            },
            failure_key(kind, failure),
        ),
        // Local idle, and the subnet states handled above.
        _ => ("device_sidebar.idle_title", "device_sidebar.idle"),
    };
    (text(title), text(description))
}

fn failure_key(kind: DiscoveryKind, failure: DiscoveryFailure) -> &'static str {
    match (kind, failure) {
        (DiscoveryKind::Local, DiscoveryFailure::InterfaceEnumeration) => {
            "device_sidebar.interfaces"
        }
        (DiscoveryKind::Exact, DiscoveryFailure::InterfaceEnumeration) => {
            "device_sidebar.exact_interfaces"
        }
        (DiscoveryKind::Local, DiscoveryFailure::Network) => "device_sidebar.local_network",
        (DiscoveryKind::Exact, DiscoveryFailure::Network) => "device_sidebar.exact_network",
        (_, DiscoveryFailure::ExactTargetLimitReached) => "device_sidebar.address_limit",
        // Subnet failures have their own translated copy; these never reach
        // a local or exact operation.
        (
            _,
            DiscoveryFailure::Internal
            | DiscoveryFailure::SubnetUnavailable
            | DiscoveryFailure::SubnetConfirmationStale
            | DiscoveryFailure::NetworkChanged,
        )
        | (DiscoveryKind::Subnet, _) => "device_sidebar.internal",
    }
}

/// The banner kept above listed devices for a finished discovery, or `None`
/// when the outcome needs none (still running, idle, or a local discovery
/// that found devices). Subnet and incomplete searches use their own copy.
#[must_use]
pub fn discovery_banner(kind: DiscoveryKind, status: DiscoveryStatus) -> Option<Cow<'static, str>> {
    discovery_banner_in(&rust_i18n::locale(), kind, status)
}

fn discovery_banner_in(
    locale: &str,
    kind: DiscoveryKind,
    status: DiscoveryStatus,
) -> Option<Cow<'static, str>> {
    if kind == DiscoveryKind::Subnet || matches!(status, DiscoveryStatus::Incomplete(_)) {
        return subnet_search::banner_in(locale, status);
    }
    let key = match (kind, status) {
        (DiscoveryKind::Exact, DiscoveryStatus::Ready) => "device_sidebar.banner_exact_reply",
        (DiscoveryKind::Exact, DiscoveryStatus::NoResponse) => "device_sidebar.banner_exact_none",
        (
            DiscoveryKind::Exact,
            DiscoveryStatus::Failed(DiscoveryFailure::ExactTargetLimitReached),
        ) => "device_sidebar.banner_address_limit",
        (DiscoveryKind::Exact, DiscoveryStatus::Failed(_)) => "device_sidebar.banner_exact_failed",
        (DiscoveryKind::Local, DiscoveryStatus::NoResponse) => "device_sidebar.banner_local_none",
        (DiscoveryKind::Local, DiscoveryStatus::Failed(_)) => "device_sidebar.banner_local_failed",
        (_, DiscoveryStatus::Idle | DiscoveryStatus::Refreshing | DiscoveryStatus::Ready)
        | (DiscoveryKind::Subnet, _)
        | (_, DiscoveryStatus::Incomplete(_)) => return None,
    };
    Some(rust_i18n::t!(key, locale = locale))
}

/// A brief notice for the snapshot that reconciled a network change, shown
/// only when it retired evidence. The summary carries counts and nothing else.
#[must_use]
pub fn network_change_banner(network: NetworkChangeSummary) -> Option<Cow<'static, str>> {
    network_change_banner_in(&rust_i18n::locale(), network)
}

fn network_change_banner_in(
    locale: &str,
    network: NetworkChangeSummary,
) -> Option<Cow<'static, str>> {
    if network.sequence() == 0 {
        return None;
    }
    let key = if network.removed_devices() > 0 {
        "device_sidebar.banner_devices_removed"
    } else if network.expired_locators() > 0 {
        "device_sidebar.banner_addresses_dropped"
    } else {
        return None;
    };
    Some(rust_i18n::t!(key, locale = locale))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::DiscoveryIncomplete;
    use crate::domain::DeviceId;
    use crate::localization::SUPPORTED_LOCALES;

    fn summary(name: Option<&str>, model: Option<&str>, tuners: Option<u8>) -> DeviceSummary {
        DeviceSummary::new(
            DeviceId::new(0x105A_1232).unwrap(),
            name.map(str::to_owned),
            model.map(str::to_owned),
            tuners,
            "192.0.2.10:65001".parse().unwrap(),
            vec![
                "192.0.2.10:65001".parse().unwrap(),
                "[2001:db8::10]:65001".parse().unwrap(),
            ],
        )
        .unwrap()
    }

    fn every_status() -> Vec<DiscoveryStatus> {
        let mut statuses = vec![
            DiscoveryStatus::Idle,
            DiscoveryStatus::Refreshing,
            DiscoveryStatus::Ready,
            DiscoveryStatus::NoResponse,
            DiscoveryStatus::Incomplete(DiscoveryIncomplete::Deadline),
        ];
        statuses.extend(
            [
                DiscoveryFailure::InterfaceEnumeration,
                DiscoveryFailure::Network,
                DiscoveryFailure::ExactTargetLimitReached,
                DiscoveryFailure::Internal,
            ]
            .map(DiscoveryStatus::Failed),
        );
        statuses
    }

    #[test]
    fn device_counts_use_each_languages_plural_forms() {
        assert_eq!(tuner_count_in("en", 1), "1 tuner");
        assert_eq!(tuner_count_in("en", 4), "4 tuners");
        assert_eq!(address_count_in("en", 2), "2 addresses");
        assert_eq!(address_count_in("pl", 2), "2 adresy");
        assert_eq!(address_count_in("pl", 5), "5 adresów");
        assert_eq!(address_count_in("ru", 2), "2 адреса");
        assert_eq!(address_count_in("ru", 5), "5 адресов");
        assert_eq!(address_count_in("fr", 2), "2 adresses");
        for locale in SUPPORTED_LOCALES {
            for count in [1, 2, 5] {
                assert!(tuner_count_in(locale, count).contains(&count.to_string()));
                assert!(address_count_in(locale, count.into()).contains(&count.to_string()));
            }
        }
        // The current-locale entry points agree with the explicit ones.
        assert_eq!(tuner_count(2), tuner_count_in(&rust_i18n::locale(), 2));
        assert_eq!(address_count(3), address_count_in(&rust_i18n::locale(), 3));
    }

    #[test]
    fn device_rows_join_their_details_with_the_catalog_separator() {
        let row = DeviceRowText::for_locale(
            "en",
            &summary(Some("Living room"), Some("HDHR5-4K"), Some(4)),
        );
        assert_eq!(row.title, "Living room · 105A1232");
        assert_eq!(
            row.subtitle,
            "HDHR5-4K · 4 tuners · 192.0.2.10:65001 · 2 addresses"
        );
        assert_eq!(
            row_label_in("en", &row.title, &row.subtitle),
            "Living room · 105A1232, HDHR5-4K · 4 tuners · 192.0.2.10:65001 · 2 addresses"
        );
        let japanese = DeviceRowText::for_locale("ja", &summary(None, Some("HDHR5-4K"), Some(1)));
        assert_eq!(japanese.title, "HDHR5-4K・105A1232");
        assert_eq!(
            japanese.subtitle,
            "チューナー1基・192.0.2.10:65001・アドレス2件"
        );
        let unnamed = DeviceRowText::for_locale("de", &summary(None, None, None));
        assert_eq!(unnamed.title, "HDHomeRun · 105A1232");
        assert_eq!(unnamed.subtitle, "192.0.2.10:65001 · 2 Adressen");
        assert_eq!(row_label_in("de", "HDHomeRun PRIME", ""), "HDHomeRun PRIME");
    }

    /// Device names stay literal in every locale, even when they look like
    /// markup or catalog placeholders, and the row label names both lines.
    #[test]
    fn device_rows_keep_names_literal_everywhere() {
        let name = "<b>%{details}</b> & %{title}";
        for locale in SUPPORTED_LOCALES {
            let row = DeviceRowText::for_locale(locale, &summary(Some(name), None, Some(2)));
            assert!(row.title.starts_with(name), "{locale}");
            assert!(row.title.ends_with("105A1232"), "{locale}");
            assert!(row.subtitle.contains("192.0.2.10:65001"), "{locale}");
            assert!(!row.subtitle.contains("%{"), "{locale}");
            let label = row_label_in(locale, &row.title, &row.subtitle);
            assert_eq!(label.matches(name).count(), 1, "{locale}");
            assert!(label.ends_with(&row.subtitle), "{locale}");
        }
        // The current-locale entry points agree with the explicit ones.
        let device = summary(Some("Den"), None, Some(2));
        assert_eq!(
            DeviceRowText::new(&device),
            DeviceRowText::for_locale(&rust_i18n::locale(), &device)
        );
        assert_eq!(
            row_label("A", "B"),
            row_label_in(&rust_i18n::locale(), "A", "B")
        );
    }

    #[test]
    fn labels_name_the_refresh_shortcut_and_are_translated() {
        assert_eq!(
            DeviceSidebarLabels::for_locale("en", false).refresh_tooltip,
            "Refresh devices (F5)"
        );
        assert_eq!(
            DeviceSidebarLabels::for_locale("en", true).refresh_tooltip,
            "Refresh devices (⌘R)"
        );
        for locale in SUPPORTED_LOCALES {
            let macos = DeviceSidebarLabels::for_locale(locale, true);
            assert!(macos.refresh_tooltip.contains("⌘R"), "{locale}");
            assert!(!macos.refresh_tooltip.contains("F5"), "{locale}");
            let labels = DeviceSidebarLabels::for_locale(locale, false);
            assert!(labels.refresh_tooltip.contains("F5"), "{locale}");
            assert!(
                labels.refresh_tooltip.contains(&*labels.refresh),
                "{locale}"
            );
            for text in [
                &labels.devices,
                &labels.discovering,
                &labels.refresh,
                &labels.stop,
                &labels.device,
            ] {
                assert!(!text.is_empty() && !text.starts_with("device_sidebar."));
            }
        }
        assert!(!DeviceSidebarLabels::current().stop.is_empty());
    }

    #[test]
    fn every_discovery_outcome_has_translated_copy() {
        for locale in SUPPORTED_LOCALES {
            for kind in [
                DiscoveryKind::Local,
                DiscoveryKind::Exact,
                DiscoveryKind::Subnet,
            ] {
                for status in every_status() {
                    for issues in [0, 1] {
                        let (title, description) =
                            discovery_status_in(locale, kind, status, issues);
                        for text in [&title, &description] {
                            assert!(!text.is_empty(), "{locale}");
                            assert!(!text.starts_with("device_sidebar."), "{locale}");
                        }
                    }
                    if let Some(banner) = discovery_banner_in(locale, kind, status) {
                        assert!(!banner.starts_with("device_sidebar."), "{locale}");
                    }
                }
            }
            let (_, none) =
                discovery_status_in(locale, DiscoveryKind::Local, DiscoveryStatus::Ready, 0);
            let (_, ignored) =
                discovery_status_in(locale, DiscoveryKind::Local, DiscoveryStatus::Ready, 2);
            assert_ne!(none, ignored, "{locale}");
            for network in [
                NetworkChangeSummary::new(2, 0, 3),
                NetworkChangeSummary::new(3, 1, 3),
            ] {
                assert!(network_change_banner_in(locale, network).is_some());
            }
        }
        let exact = |status| discovery_status_in("en", DiscoveryKind::Exact, status, 0);
        assert_eq!(
            exact(DiscoveryStatus::Idle),
            (
                Cow::Borrowed("Device search stopped"),
                Cow::Borrowed("No exact-address discovery request is running.")
            )
        );
        assert_eq!(
            exact(DiscoveryStatus::Failed(DiscoveryFailure::Network)).1,
            "The exact-address discovery request could not be completed."
        );
        // A subnet or incomplete search reads as the subnet search does.
        let deadline = DiscoveryStatus::Incomplete(DiscoveryIncomplete::Deadline);
        assert_eq!(
            discovery_status_in("de", DiscoveryKind::Local, deadline, 0),
            subnet_search::status_in("de", deadline)
        );
        assert_eq!(
            discovery_banner_in("de", DiscoveryKind::Subnet, DiscoveryStatus::Ready),
            subnet_search::banner_in("de", DiscoveryStatus::Ready)
        );
    }

    #[test]
    fn discovery_failures_map_to_bounded_user_facing_copy() {
        let local = |failure| {
            discovery_status_in(
                "en",
                DiscoveryKind::Local,
                DiscoveryStatus::Failed(failure),
                0,
            )
            .1
        };
        assert_eq!(
            local(DiscoveryFailure::InterfaceEnumeration),
            "Balun could not inspect this computer's network interfaces."
        );
        assert_eq!(
            local(DiscoveryFailure::Network),
            "The local discovery scan could not be completed."
        );
        assert_eq!(
            local(DiscoveryFailure::Internal),
            "Device discovery stopped because of an internal error."
        );
        assert_eq!(
            local(DiscoveryFailure::ExactTargetLimitReached),
            "This session has reached its limit for distinct device addresses."
        );
        // Subnet failures have their own copy; none reads as a local one.
        assert_eq!(
            failure_key(DiscoveryKind::Subnet, DiscoveryFailure::Network),
            "device_sidebar.internal"
        );
        assert_eq!(
            discovery_banner_in("en", DiscoveryKind::Local, DiscoveryStatus::Ready),
            None
        );
        assert_eq!(
            network_change_banner_in("en", NetworkChangeSummary::INITIAL),
            None
        );
        assert_eq!(
            network_change_banner_in("en", NetworkChangeSummary::new(1, 0, 0)),
            None
        );
        // The current-locale entry points agree with the explicit ones.
        let locale = rust_i18n::locale();
        assert_eq!(
            discovery_status(DiscoveryKind::Local, DiscoveryStatus::Idle, 0),
            discovery_status_in(&locale, DiscoveryKind::Local, DiscoveryStatus::Idle, 0)
        );
        assert_eq!(
            discovery_banner(DiscoveryKind::Exact, DiscoveryStatus::NoResponse),
            discovery_banner_in(&locale, DiscoveryKind::Exact, DiscoveryStatus::NoResponse)
        );
        let network = NetworkChangeSummary::new(2, 0, 1);
        assert_eq!(
            network_change_banner(network),
            network_change_banner_in(&locale, network)
        );
    }
}

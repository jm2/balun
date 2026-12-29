//! Channel-sidebar presentation.
//!
//! Channel numbers and names come from the selected device's lineup. They are
//! interpolated once into catalog templates and never translated or expanded
//! as placeholders.

use std::borrow::Cow;

use crate::controller::{LineupFailure, SelectedLineupStatus};

/// The search shortcut on macOS, where GTK's `<primary>` is Command. Other
/// platforms name their Control key in the catalog (German says Strg).
const MACOS_SEARCH_SHORTCUT: &str = "⌘F";

/// Labels, tooltips, and accessible names of the channel pane's controls.
pub struct ChannelSidebarLabels {
    /// Accessible name of the channel list.
    pub lineup: Cow<'static, str>,
    /// Accessible name of the loading spinner.
    pub loading: Cow<'static, str>,
    /// Search entry placeholder, naming the platform's shortcut.
    pub search_placeholder: Cow<'static, str>,
    pub search_tooltip: Cow<'static, str>,
    /// Accessible name of the search entry.
    pub search: Cow<'static, str>,
    /// Tooltip and accessible name of the favorites filter.
    pub favorites_only: Cow<'static, str>,
    /// Tooltip and accessible name of the reload action.
    pub reload: Cow<'static, str>,
    /// Row icon tooltips and the high-definition badge.
    pub favorite: Cow<'static, str>,
    pub protected: Cow<'static, str>,
    pub hd_badge: Cow<'static, str>,
    pub high_definition: Cow<'static, str>,
}

impl ChannelSidebarLabels {
    /// Resolve the complete label set using the currently selected locale.
    #[must_use]
    pub fn current() -> Self {
        Self::for_locale(&rust_i18n::locale(), cfg!(target_os = "macos"))
    }

    fn for_locale(locale: &str, macos: bool) -> Self {
        let shortcut = if macos {
            Cow::Borrowed(MACOS_SEARCH_SHORTCUT)
        } else {
            rust_i18n::t!("channel_sidebar.search_shortcut", locale = locale)
        };
        Self {
            lineup: rust_i18n::t!("channel_sidebar.lineup", locale = locale),
            loading: rust_i18n::t!("channel_sidebar.loading", locale = locale),
            search_placeholder: rust_i18n::t!(
                "channel_sidebar.search_placeholder",
                locale = locale,
                shortcut = shortcut
            ),
            search_tooltip: rust_i18n::t!("channel_sidebar.search_tooltip", locale = locale),
            search: rust_i18n::t!("channel_sidebar.search", locale = locale),
            favorites_only: rust_i18n::t!("channel_sidebar.favorites_only", locale = locale),
            reload: rust_i18n::t!("channel_sidebar.reload", locale = locale),
            favorite: rust_i18n::t!("channel_sidebar.favorite", locale = locale),
            protected: rust_i18n::t!("channel_sidebar.protected", locale = locale),
            hd_badge: rust_i18n::t!("channel_sidebar.hd_badge", locale = locale),
            high_definition: rust_i18n::t!("channel_sidebar.high_definition", locale = locale),
        }
    }
}

/// What a channel row shows besides its number and name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ChannelRowDetails {
    pub favorite: bool,
    pub protected: bool,
    pub high_definition: bool,
}

/// A channel row's accessible name and tooltip: its number, its name, and
/// each detail it shows, in the catalog's order and punctuation.
#[must_use]
pub fn row_label(number: &str, name: &str, details: ChannelRowDetails) -> Cow<'static, str> {
    row_label_in(&rust_i18n::locale(), number, name, details)
}

fn row_label_in(
    locale: &str,
    number: &str,
    name: &str,
    details: ChannelRowDetails,
) -> Cow<'static, str> {
    let words = [
        (details.favorite, "channel_sidebar.favorite_detail"),
        (details.protected, "channel_sidebar.protected_detail"),
        (
            details.high_definition,
            "channel_sidebar.high_definition_detail",
        ),
    ]
    .into_iter()
    .filter(|(shown, _)| *shown)
    .map(|(_, key)| rust_i18n::t!(key, locale = locale))
    .collect::<Vec<_>>();
    if words.is_empty() {
        return rust_i18n::t!(
            "channel_sidebar.row",
            locale = locale,
            number = number,
            name = name
        );
    }
    let separator = rust_i18n::t!("channel_sidebar.detail_separator", locale = locale);
    rust_i18n::t!(
        "channel_sidebar.row_with_details",
        locale = locale,
        number = number,
        name = name,
        details = words.join(&*separator)
    )
}

/// Title and description of the channel pane while it shows no rows: no
/// device is selected, its lineup is loading, failed, or ready and empty.
#[must_use]
pub fn lineup_status(status: SelectedLineupStatus) -> (Cow<'static, str>, Cow<'static, str>) {
    lineup_status_in(&rust_i18n::locale(), status)
}

fn lineup_status_in(
    locale: &str,
    status: SelectedLineupStatus,
) -> (Cow<'static, str>, Cow<'static, str>) {
    let text = |key: &'static str| -> Cow<'static, str> { rust_i18n::t!(key, locale = locale) };
    let (title, description) = match status {
        SelectedLineupStatus::Unselected => (
            "channel_sidebar.unselected_title",
            "channel_sidebar.unselected",
        ),
        SelectedLineupStatus::Loading => (
            "channel_sidebar.loading_title",
            "channel_sidebar.loading_status",
        ),
        SelectedLineupStatus::Ready => ("channel_sidebar.empty_title", "channel_sidebar.empty"),
        SelectedLineupStatus::Failed(failure) => (
            "channel_sidebar.failed_title",
            match failure {
                LineupFailure::NoSupportedLocator => "channel_sidebar.no_locator",
                LineupFailure::Unreachable => "channel_sidebar.unreachable",
                LineupFailure::IdentityMismatch => "channel_sidebar.identity_mismatch",
                LineupFailure::InvalidMetadata => "channel_sidebar.invalid_metadata",
                LineupFailure::InvalidLineup => "channel_sidebar.invalid_lineup",
                LineupFailure::Internal => "channel_sidebar.internal",
            },
        ),
    };
    (text(title), text(description))
}

/// Why the search and favorites filters leave no channel row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoMatch {
    /// No favorite channel matches the search text.
    FavoriteSearch,
    /// Favorites only, and the device has no favorite channels.
    NoFavorites,
    /// No channel number or name matches the search text.
    Search,
}

/// Title and description of the channel pane when filters hide every row.
#[must_use]
pub fn no_match_status(reason: NoMatch) -> (Cow<'static, str>, Cow<'static, str>) {
    no_match_status_in(&rust_i18n::locale(), reason)
}

fn no_match_status_in(locale: &str, reason: NoMatch) -> (Cow<'static, str>, Cow<'static, str>) {
    let description = match reason {
        NoMatch::FavoriteSearch => "channel_sidebar.no_favorite_match",
        NoMatch::NoFavorites => "channel_sidebar.no_favorites",
        NoMatch::Search => "channel_sidebar.no_match",
    };
    (
        rust_i18n::t!("channel_sidebar.no_match_title", locale = locale),
        rust_i18n::t!(description, locale = locale),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localization::SUPPORTED_LOCALES;

    const EVERY_DETAIL: ChannelRowDetails = ChannelRowDetails {
        favorite: true,
        protected: true,
        high_definition: true,
    };

    fn every_status() -> Vec<SelectedLineupStatus> {
        let mut statuses = vec![
            SelectedLineupStatus::Unselected,
            SelectedLineupStatus::Loading,
            SelectedLineupStatus::Ready,
        ];
        statuses.extend(
            [
                LineupFailure::NoSupportedLocator,
                LineupFailure::Unreachable,
                LineupFailure::IdentityMismatch,
                LineupFailure::InvalidMetadata,
                LineupFailure::InvalidLineup,
                LineupFailure::Internal,
            ]
            .map(SelectedLineupStatus::Failed),
        );
        statuses
    }

    #[test]
    fn row_labels_follow_the_catalog_template_in_english() {
        assert_eq!(
            row_label_in("en", "7.1", "News", ChannelRowDetails::default()),
            "7.1, News"
        );
        assert_eq!(
            row_label_in(
                "en",
                "7.1",
                "News",
                ChannelRowDetails {
                    favorite: true,
                    high_definition: true,
                    ..ChannelRowDetails::default()
                }
            ),
            "7.1, News, favorite, high definition"
        );
        assert_eq!(
            row_label_in("en", "8.1", "News", EVERY_DETAIL),
            "8.1, News, favorite, protected, high definition"
        );
        assert_eq!(
            row_label_in("ja", "8.1", "News", EVERY_DETAIL),
            "8.1、News、お気に入り、保護、ハイビジョン"
        );
    }

    /// Every locale names each shown detail once, in order, and keeps the
    /// lineup's number and name literal, even when they look like markup or
    /// catalog placeholders.
    #[test]
    fn row_labels_keep_lineup_text_literal_and_name_each_detail_once() {
        let name = "<b>%{details}</b> & %{name}";
        for locale in SUPPORTED_LOCALES {
            let words = [
                "channel_sidebar.favorite_detail",
                "channel_sidebar.protected_detail",
                "channel_sidebar.high_definition_detail",
            ]
            .map(|key| rust_i18n::t!(key, locale = locale));
            assert!(words.iter().all(|word| !word.is_empty()), "{locale}");
            assert!(words[0] != words[1] && words[1] != words[2], "{locale}");

            let plain = row_label_in(locale, "7.1", name, ChannelRowDetails::default());
            assert_eq!(plain.matches(name).count(), 1, "{locale}");
            assert!(plain.starts_with("7.1"), "{locale}");
            assert!(
                words.iter().all(|word| !plain.contains(&**word)),
                "{locale}"
            );

            let full = row_label_in(locale, "7.1", name, EVERY_DETAIL);
            assert_eq!(full.matches(name).count(), 1, "{locale}");
            let positions = words
                .iter()
                .map(|word| full.rfind(&**word).expect("every detail is named"))
                .collect::<Vec<_>>();
            assert!(
                positions.windows(2).all(|pair| pair[0] < pair[1]),
                "{locale}"
            );

            let protected_only = ChannelRowDetails {
                protected: true,
                ..ChannelRowDetails::default()
            };
            let label = row_label_in(locale, "8.1", "Test", protected_only);
            assert!(label.contains(&*words[1]) && !label.contains(&*words[0]));
            assert!(!label.contains("%{"), "{locale}");
        }
    }

    #[test]
    fn the_search_placeholder_names_each_platforms_shortcut() {
        assert_eq!(
            ChannelSidebarLabels::for_locale("en", false).search_placeholder,
            "Search channels (Ctrl+F)"
        );
        assert_eq!(
            ChannelSidebarLabels::for_locale("en", true).search_placeholder,
            "Search channels (⌘F)"
        );
        assert_eq!(
            ChannelSidebarLabels::for_locale("de", false).search_placeholder,
            "Kanäle suchen (Strg+F)"
        );
        for locale in SUPPORTED_LOCALES {
            let other = ChannelSidebarLabels::for_locale(locale, false);
            let macos = ChannelSidebarLabels::for_locale(locale, true);
            assert!(other.search_placeholder.contains("+F"), "{locale}");
            assert!(macos.search_placeholder.contains("⌘F"), "{locale}");
            assert!(!macos.search_placeholder.contains("+F"), "{locale}");
            for text in [
                &other.lineup,
                &other.loading,
                &other.search_tooltip,
                &other.search,
                &other.favorites_only,
                &other.reload,
                &other.favorite,
                &other.protected,
                &other.hd_badge,
                &other.high_definition,
            ] {
                assert!(!text.is_empty() && !text.starts_with("channel_sidebar."));
            }
        }
        let current = ChannelSidebarLabels::current();
        assert!(
            current
                .search_placeholder
                .contains(if cfg!(target_os = "macos") {
                    "⌘F"
                } else {
                    "+F"
                })
        );
    }

    /// The reload action's name is the one the unavailable-channel failure
    /// tells the user to choose.
    #[test]
    fn the_reload_label_matches_the_failure_copy_that_names_it() {
        for locale in SUPPORTED_LOCALES {
            let reload = ChannelSidebarLabels::for_locale(locale, false).reload;
            let failure = rust_i18n::t!("failure.channel_description", locale = locale);
            assert!(
                failure.to_lowercase().contains(&reload.to_lowercase()),
                "{locale}: {reload}"
            );
        }
    }

    #[test]
    fn every_empty_and_filtered_state_has_translated_copy() {
        for locale in SUPPORTED_LOCALES {
            for status in every_status() {
                let (title, description) = lineup_status_in(locale, status);
                for text in [&title, &description] {
                    assert!(!text.is_empty() && !text.starts_with("channel_sidebar."));
                }
            }
            let failures = every_status()[3..]
                .iter()
                .map(|status| lineup_status_in(locale, *status).1)
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(failures.len(), 6, "{locale}: distinct failure copy");
            for reason in [
                NoMatch::FavoriteSearch,
                NoMatch::NoFavorites,
                NoMatch::Search,
            ] {
                let (title, description) = no_match_status_in(locale, reason);
                assert!(!title.starts_with("channel_sidebar."), "{locale}");
                assert!(!description.starts_with("channel_sidebar."), "{locale}");
            }
        }
        assert_eq!(
            lineup_status_in(
                "en",
                SelectedLineupStatus::Failed(LineupFailure::IdentityMismatch)
            ),
            (
                Cow::Borrowed("Channels could not be loaded"),
                Cow::Borrowed("The responder did not match the selected HDHomeRun device.")
            )
        );
        assert_eq!(
            no_match_status_in("en", NoMatch::NoFavorites).1,
            "The selected device has no favorite channels."
        );
        // The current-locale entry points agree with the explicit ones.
        let locale = rust_i18n::locale();
        assert_eq!(
            lineup_status(SelectedLineupStatus::Loading),
            lineup_status_in(&locale, SelectedLineupStatus::Loading)
        );
        assert_eq!(
            no_match_status(NoMatch::Search),
            no_match_status_in(&locale, NoMatch::Search)
        );
        assert_eq!(
            row_label("1", "A", EVERY_DETAIL),
            row_label_in(&locale, "1", "A", EVERY_DETAIL)
        );
    }
}

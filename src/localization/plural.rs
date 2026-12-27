//! Plural forms for counted presentation text.
//!
//! rust-i18n 4 interpolates `%{count}` but never chooses a plural form, so a
//! counted message is a catalog map with one entry per CLDR cardinal
//! category its language uses (`one`, `few`, `many`, `other`), and this
//! module picks the entry for an integer count. Those category names are
//! reserved as the last segment of a catalog key; catalog tests check that
//! every locale carries exactly the categories it needs.
//!
//! The rules are CLDR's integer rules for the shipped catalogs. CLDR's `many`
//! for exact millions in French, Spanish, Italian, and Portuguese is left out:
//! Balun's counts (tuners, addresses, request budgets) stay far below it.

use std::borrow::Cow;

/// A CLDR cardinal plural category used by a shipped catalog.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PluralCategory {
    One,
    Few,
    Many,
    Other,
}

impl PluralCategory {
    /// The catalog key segment naming this category's form.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::One => "one",
            Self::Few => "few",
            Self::Many => "many",
            Self::Other => "other",
        }
    }
}

use PluralCategory::{Few, Many, One, Other};

/// The categories `locale`'s catalog carries for every counted message.
///
/// Polish and Russian keep `other` although integer counts never select it:
/// it is CLDR's fractional form and the universal fallback. A locale without
/// a catalog follows English, as its text does.
#[must_use]
pub fn categories(locale: &str) -> &'static [PluralCategory] {
    match locale {
        "pl" | "ru" => &[One, Few, Many, Other],
        "ja" | "ko" | "zh-CN" | "zh-TW" => &[Other],
        _ => &[One, Other],
    }
}

/// The CLDR plural category of the integer `count` in `locale`.
#[must_use]
pub fn category(locale: &str, count: u64) -> PluralCategory {
    let last_digit = count % 10;
    let last_two_digits = count % 100;
    match locale {
        "ja" | "ko" | "zh-CN" | "zh-TW" => Other,
        // French and Brazilian Portuguese use the singular for zero too.
        "fr" | "pt-BR" if count <= 1 => One,
        "fr" | "pt-BR" => Other,
        "pl" if count == 1 => One,
        "pl" | "ru" if (2..=4).contains(&last_digit) && !(12..=14).contains(&last_two_digits) => {
            Few
        }
        "pl" => Many,
        "ru" if last_digit == 1 && last_two_digits != 11 => One,
        "ru" => Many,
        // English, German, Spanish, Italian, Dutch, and English fallback.
        _ if count == 1 => One,
        _ => Other,
    }
}

/// The form of counted catalog message `message` for `count` in `locale`,
/// with `%{count}` replaced by the decimal count.
///
/// A missing form falls back to the locale's `other` form, then to English
/// as every lookup does. The count is the only value interpolated.
#[must_use]
pub fn counted(locale: &str, message: &str, count: u64) -> Cow<'static, str> {
    let form = |category: PluralCategory| {
        crate::_rust_i18n_try_translate(locale, format!("{message}.{}", category.name()))
    };
    match form(category(locale, count)).or_else(|| form(Other)) {
        Some(template) => Cow::Owned(rust_i18n::replace_patterns(
            &template,
            &["count"],
            &[count.to_string()],
        )),
        None => Cow::Owned(message.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localization::SUPPORTED_LOCALES;

    fn assert_categories(locale: &str, expected: &[(u64, PluralCategory)]) {
        for &(count, expected) in expected {
            assert_eq!(category(locale, count), expected, "{locale}: {count}");
        }
    }

    #[test]
    fn one_other_languages_use_the_singular_only_for_one() {
        for locale in ["en", "de", "es", "it", "nl", "unsupported"] {
            assert_categories(
                locale,
                &[
                    (0, Other),
                    (1, One),
                    (2, Other),
                    (11, Other),
                    (21, Other),
                    (101, Other),
                    (u64::MAX, Other),
                ],
            );
        }
    }

    #[test]
    fn french_and_brazilian_portuguese_use_the_singular_for_zero_and_one() {
        for locale in ["fr", "pt-BR"] {
            assert_categories(
                locale,
                &[(0, One), (1, One), (2, Other), (21, Other), (1_000, Other)],
            );
        }
    }

    #[test]
    fn polish_distinguishes_one_few_and_many() {
        assert_categories(
            "pl",
            &[
                (0, Many),
                (1, One),
                (2, Few),
                (4, Few),
                (5, Many),
                (11, Many),
                (12, Many),
                (14, Many),
                (21, Many),
                (22, Few),
                (24, Few),
                (25, Many),
                (101, Many),
                (102, Few),
                (112, Many),
                (1_000, Many),
            ],
        );
    }

    #[test]
    fn russian_distinguishes_one_few_and_many_by_final_digits() {
        assert_categories(
            "ru",
            &[
                (0, Many),
                (1, One),
                (2, Few),
                (4, Few),
                (5, Many),
                (11, Many),
                (12, Many),
                (14, Many),
                (21, One),
                (22, Few),
                (25, Many),
                (101, One),
                (111, Many),
                (112, Many),
                (122, Few),
                (1_001, One),
            ],
        );
    }

    #[test]
    fn east_asian_languages_have_one_form() {
        for locale in ["ja", "ko", "zh-CN", "zh-TW"] {
            assert_categories(
                locale,
                &[(0, Other), (1, Other), (2, Other), (5, Other), (21, Other)],
            );
        }
    }

    /// Selection never asks for a form its catalog does not carry, and every
    /// carried form except Polish and Russian fractions is reachable.
    #[test]
    fn selection_stays_within_each_locales_catalog_forms() {
        for locale in SUPPORTED_LOCALES.into_iter().chain(["unsupported"]) {
            let carried = categories(locale);
            assert!(carried.contains(&Other), "{locale}");
            let selected = (0..=1_000)
                .chain([u64::MAX - 1, u64::MAX])
                .map(|count| category(locale, count))
                .collect::<std::collections::BTreeSet<_>>();
            assert!(selected.iter().all(|category| carried.contains(category)));
            let fractional_only = usize::from(matches!(locale, "pl" | "ru"));
            assert_eq!(selected.len() + fractional_only, carried.len(), "{locale}");
        }
    }

    #[test]
    fn counted_messages_choose_the_form_and_interpolate_the_count_once() {
        let message = "device_sidebar.tuner_count";
        for (locale, count, expected) in [
            ("en", 1, "1 tuner"),
            ("en", 4, "4 tuners"),
            ("de", 2, "2 Tuner"),
            ("fr", 0, "0 tuner"),
            ("pl", 1, "1 tuner"),
            ("pl", 3, "3 tunery"),
            ("pl", 5, "5 tunerów"),
            ("pl", 22, "22 tunery"),
            ("ru", 1, "1 тюнер"),
            ("ru", 2, "2 тюнера"),
            ("ru", 6, "6 тюнеров"),
            ("ru", 21, "21 тюнер"),
            ("unsupported", 2, "2 tuners"),
        ] {
            assert_eq!(counted(locale, message, count), expected, "{locale}");
        }
        for locale in SUPPORTED_LOCALES {
            for count in [0, 1, 2, 3, 5, 11, 21, 22, 1_020] {
                for message in [
                    "device_sidebar.tuner_count",
                    "device_sidebar.address_count",
                    "subnet_search.at_most_requests",
                ] {
                    let text = counted(locale, message, count);
                    assert_eq!(text.matches(&count.to_string()).count(), 1, "{locale}");
                    assert!(!text.contains("%{") && !text.contains(message), "{locale}");
                }
            }
        }
    }

    #[test]
    fn a_missing_message_reads_as_its_key() {
        assert_eq!(counted("de", "missing.message", 2), "missing.message");
    }
}

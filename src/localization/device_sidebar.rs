//! Device-sidebar presentation.
//!
//! Counts use the plural form of the selected language. Device names and
//! addresses come from admitted discovery state and are never translated.

use std::borrow::Cow;

use super::plural;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localization::SUPPORTED_LOCALES;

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
}

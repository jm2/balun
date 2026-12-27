//! Channel up/down copy.
//!
//! The actions' keyboard shortcuts use GTK's language-independent syntax and
//! stay in the UI; only the names users hear and read are translated here.

use std::borrow::Cow;

/// Tooltips and accessible names of the channel up/down controls.
pub struct ChannelSwitchingLabels {
    /// Step to the next channel down the visible lineup.
    pub next: Cow<'static, str>,
    /// Step to the previous channel up the visible lineup.
    pub previous: Cow<'static, str>,
}

impl ChannelSwitchingLabels {
    /// Resolve the labels for the startup locale.
    #[must_use]
    pub fn current() -> Self {
        Self::for_locale(&rust_i18n::locale())
    }

    fn for_locale(locale: &str) -> Self {
        Self {
            next: rust_i18n::t!("channel_switching.next", locale = locale),
            previous: rust_i18n::t!("channel_switching.previous", locale = locale),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localization::SUPPORTED_LOCALES;

    #[test]
    fn channel_switching_labels_are_distinct_in_every_locale() {
        let english = ChannelSwitchingLabels::for_locale("en");
        assert_eq!(english.next, "Next channel");
        assert_eq!(english.previous, "Previous channel");
        for locale in SUPPORTED_LOCALES {
            let labels = ChannelSwitchingLabels::for_locale(locale);
            assert!(!labels.next.is_empty(), "{locale}");
            assert!(!labels.previous.is_empty(), "{locale}");
            assert_ne!(labels.next, labels.previous, "{locale}");
            if locale != "en" {
                assert_ne!(labels.next, english.next, "{locale} is translated");
            }
        }
    }
}

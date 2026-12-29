//! Keyboard shortcuts as each desktop platform spells them.
//!
//! GTK 4 reads `<Primary>` as Control on every platform, macOS included, and
//! its macOS backend reports the Command key as Meta. A shortcut that should
//! use Command on macOS and Control elsewhere therefore names `<Meta>` or
//! `<Control>` itself, and this module makes that choice for the window.
//!
//! Accessible key shortcuts use the WAI-ARIA `aria-keyshortcuts` syntax, which
//! is language-independent: alternatives are separated by spaces, and Command
//! is `Meta`.

use gtk::gdk::ModifierType;

/// Which platform's keyboard conventions the window follows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Platform {
    /// Command shortcuts use Command, and Control+Command+F and Command+Return
    /// also toggle fullscreen, since macOS usually keeps F11 for itself.
    MacOs,
    /// Linux, Windows, and Android: command shortcuts use Control.
    Other,
}

impl Platform {
    /// The platform this build runs on.
    pub(crate) const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else {
        Self::Other
    };

    /// The modifier of command shortcuts: Command (reported as Meta) on
    /// macOS, Control elsewhere.
    pub(crate) const fn command_modifier(self) -> ModifierType {
        match self {
            Self::MacOs => ModifierType::META_MASK,
            Self::Other => ModifierType::CONTROL_MASK,
        }
    }

    /// The accelerators of `app.quit`. GTK's macOS startup also binds
    /// Command+Q; naming it here keeps the binding from depending on that.
    pub(crate) const fn quit_accelerators(self) -> &'static [&'static str] {
        match self {
            Self::MacOs => &["<Meta>q"],
            Self::Other => &["<Control>q"],
        }
    }

    /// The channel search entry's accessible key shortcut.
    pub(crate) const fn search_accessible_shortcut(self) -> &'static str {
        match self {
            Self::MacOs => "Meta+f",
            Self::Other => "Control+f",
        }
    }

    /// The Refresh button's accessible key shortcuts.
    pub(crate) const fn refresh_accessible_shortcuts(self) -> &'static str {
        match self {
            Self::MacOs => "F5 Meta+r",
            Self::Other => "F5 Control+r",
        }
    }

    /// The fullscreen button's accessible key shortcuts; Escape also leaves
    /// fullscreen.
    pub(crate) const fn fullscreen_accessible_shortcuts(self, fullscreen: bool) -> &'static str {
        match (self, fullscreen) {
            (Self::MacOs, false) => "F11 Control+Meta+f Meta+Enter",
            (Self::MacOs, true) => "F11 Escape Control+Meta+f Meta+Enter",
            (Self::Other, false) => "F11",
            (Self::Other, true) => "F11 Escape",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_shortcuts_use_command_on_macos_and_control_elsewhere() {
        assert_eq!(
            Platform::CURRENT,
            if cfg!(target_os = "macos") {
                Platform::MacOs
            } else {
                Platform::Other
            }
        );
        assert_eq!(Platform::MacOs.command_modifier(), ModifierType::META_MASK);
        assert_eq!(
            Platform::Other.command_modifier(),
            ModifierType::CONTROL_MASK
        );
        assert_eq!(Platform::MacOs.quit_accelerators(), ["<Meta>q"]);
        assert_eq!(Platform::Other.quit_accelerators(), ["<Control>q"]);
        assert_eq!(Platform::MacOs.search_accessible_shortcut(), "Meta+f");
        assert_eq!(Platform::Other.search_accessible_shortcut(), "Control+f");
        assert_eq!(Platform::MacOs.refresh_accessible_shortcuts(), "F5 Meta+r");
        assert_eq!(
            Platform::Other.refresh_accessible_shortcuts(),
            "F5 Control+r"
        );
    }

    #[test]
    fn fullscreen_shortcuts_add_the_macos_conventions() {
        assert_eq!(
            Platform::Other.fullscreen_accessible_shortcuts(false),
            "F11"
        );
        assert_eq!(
            Platform::Other.fullscreen_accessible_shortcuts(true),
            "F11 Escape"
        );
        assert_eq!(
            Platform::MacOs.fullscreen_accessible_shortcuts(false),
            "F11 Control+Meta+f Meta+Enter"
        );
        assert_eq!(
            Platform::MacOs.fullscreen_accessible_shortcuts(true),
            "F11 Escape Control+Meta+f Meta+Enter"
        );
        // No accelerator names GTK's `<Primary>`, which is Control on macOS too.
        for platform in [Platform::MacOs, Platform::Other] {
            for accelerator in platform.quit_accelerators() {
                assert!(!accelerator.to_ascii_lowercase().contains("<primary>"));
            }
        }
    }
}

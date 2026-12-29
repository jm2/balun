//! Desktop-entry and AppStream translations, kept in step with the catalogs.
//!
//! The `desktop_entry` catalog group is the single source of the desktop
//! entry's `GenericName`, `Comment`, and `Keywords` and of the AppStream
//! `summary` and component `description` in every shipped locale. These tests
//! regenerate the localized parts of both files from the catalogs and require
//! the committed files to match; set `BALUN_UPDATE_DESKTOP_METADATA=1` to
//! rewrite the files instead. `Name` is the brand and is not translated, and
//! release notes and screenshot captions stay English.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::localization::SUPPORTED_LOCALES;

const DESKTOP_ENTRY: &str = "data/io.github.jm2.Balun.desktop";
const METAINFO: &str = "data/io.github.jm2.Balun.metainfo.xml";
const UPDATE: &str = "BALUN_UPDATE_DESKTOP_METADATA";

/// Each localized desktop-entry key and the catalog entry it comes from.
const DESKTOP_KEYS: [(&str, &str); 3] = [
    ("GenericName", "generic_name"),
    ("Comment", "summary"),
    ("Keywords", "keywords"),
];

/// The AppStream description's feature list, in order.
const FEATURES: [&str; 4] = [
    "feature_discovery",
    "feature_lineups",
    "feature_playback",
    "feature_privacy",
];

type Catalogs = BTreeMap<String, BTreeMap<String, String>>;

fn catalogs() -> Catalogs {
    rust_i18n_support::try_load_locales(
        concat!(env!("CARGO_MANIFEST_DIR"), "/locales"),
        |_| false,
        true,
    )
    .expect("read all translation catalogs")
    .into_iter()
    .map(|(locale, messages)| (locale, messages.into_iter().collect()))
    .collect()
}

fn text<'a>(catalogs: &'a Catalogs, locale: &str, key: &str) -> &'a str {
    &catalogs[locale][&format!("desktop_entry.{key}")]
}

/// Translated locales in catalog order, with their freedesktop/gettext tags.
fn translations() -> impl Iterator<Item = (&'static str, String)> {
    SUPPORTED_LOCALES
        .into_iter()
        .filter(|locale| *locale != "en")
        .map(|locale| (locale, locale.replace('-', "_")))
}

fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The desktop entry with its translated lines regenerated after each base key.
fn render_desktop_entry(committed: &str, catalogs: &Catalogs) -> String {
    let mut rendered = String::new();
    for line in committed.lines() {
        let key = line.split_once('=').map_or(line, |(key, _)| key);
        let base = key.split_once('[').map_or(key, |(base, _)| base);
        assert!(base != "Name" || key == base, "Name is the brand: {line}");
        let Some((_, entry)) = DESKTOP_KEYS.iter().find(|(name, _)| *name == base) else {
            rendered.push_str(line);
            rendered.push('\n');
            continue;
        };
        if key != base {
            continue;
        }
        rendered.push_str(&format!("{base}={}\n", text(catalogs, "en", entry)));
        for (locale, tag) in translations() {
            rendered.push_str(&format!(
                "{base}[{tag}]={}\n",
                text(catalogs, locale, entry)
            ));
        }
    }
    rendered
}

/// The metainfo with its summary and component description regenerated.
fn render_metainfo(committed: &str, catalogs: &Catalogs) -> String {
    let lines: Vec<&str> = committed.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.starts_with("  <summary"))
        .expect("metainfo has a component summary");
    let end = lines
        .iter()
        .position(|line| *line == "  </description>")
        .expect("metainfo has a component description");
    assert!(start < end);

    let localized = |indent: &str, element: &str, key: &str| {
        let mut block = format!(
            "{indent}<{element}>{}</{element}>\n",
            escape_xml(text(catalogs, "en", key))
        );
        for (locale, tag) in translations() {
            block.push_str(&format!(
                "{indent}<{element} xml:lang=\"{tag}\">{}</{element}>\n",
                escape_xml(text(catalogs, locale, key))
            ));
        }
        block
    };
    let mut rendered = String::new();
    for line in &lines[..start] {
        rendered.push_str(line);
        rendered.push('\n');
    }
    rendered.push_str(&localized("  ", "summary", "summary"));
    rendered.push_str("\n  <description>\n");
    rendered.push_str(&localized("    ", "p", "description"));
    rendered.push_str("    <ul>\n");
    for feature in FEATURES {
        rendered.push_str(&localized("      ", "li", feature));
    }
    rendered.push_str("    </ul>\n  </description>\n");
    for line in &lines[end + 1..] {
        rendered.push_str(line);
        rendered.push('\n');
    }
    rendered
}

/// Compare a generated file with the committed one, or rewrite it on request.
fn check(relative: &str, render: impl Fn(&str, &Catalogs) -> String) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative);
    let committed = std::fs::read_to_string(&path).expect("read desktop metadata");
    let rendered = render(&committed, &catalogs());
    if std::env::var_os(UPDATE).is_some() {
        if rendered != committed {
            std::fs::write(&path, &rendered).expect("rewrite desktop metadata");
        }
        return;
    }
    assert!(
        rendered == committed,
        "{relative} is out of step with the desktop_entry catalogs; run \
         `{UPDATE}=1 cargo test --locked --lib localization::desktop_entry` and review the diff"
    );
}

#[test]
fn desktop_entry_matches_the_catalogs() {
    check(DESKTOP_ENTRY, render_desktop_entry);
}

#[test]
fn metainfo_matches_the_catalogs() {
    check(METAINFO, render_metainfo);
}

#[test]
fn desktop_metadata_values_suit_their_formats() {
    let catalogs = catalogs();
    for locale in SUPPORTED_LOCALES {
        let keys = catalogs[locale]
            .keys()
            .filter_map(|key| key.strip_prefix("desktop_entry."))
            .collect::<Vec<_>>();
        let mut expected = ["generic_name", "summary", "keywords", "description"].to_vec();
        expected.extend(FEATURES);
        expected.sort_unstable();
        let mut keys = keys;
        keys.sort_unstable();
        assert_eq!(keys, expected, "{locale}");

        for key in &expected {
            let value = text(&catalogs, locale, key);
            // One unescaped desktop-entry or XML text line, without placeholders.
            assert_eq!(value, value.trim(), "{locale}: {key}");
            assert!(
                !value.chars().any(char::is_control) && !value.contains(['\\', '%']),
                "{locale}: {key}"
            );
        }
        for key in ["generic_name", "summary"] {
            let value = text(&catalogs, locale, key);
            assert!(
                !value.contains(';') && !value.ends_with(['.', '。']),
                "{locale}"
            );
        }
        assert_ne!(
            text(&catalogs, locale, "generic_name"),
            text(&catalogs, locale, "summary")
        );
        for feature in FEATURES {
            let value = text(&catalogs, locale, feature);
            assert!(!value.ends_with(['.', '。']), "{locale}: {feature}");
        }

        let keywords = text(&catalogs, locale, "keywords");
        let items = keywords
            .strip_suffix(';')
            .expect("keywords end with a semicolon")
            .split(';')
            .collect::<Vec<_>>();
        assert!(items.contains(&"HDHomeRun"), "{locale}");
        for (index, item) in items.iter().enumerate() {
            assert!(
                !item.is_empty() && item.trim() == *item,
                "{locale}: {item:?}"
            );
            assert!(!items[..index].contains(item), "{locale}: {item}");
        }
        if locale != "en" {
            for key in expected.iter().filter(|key| **key != "keywords") {
                assert_ne!(
                    text(&catalogs, locale, key),
                    text(&catalogs, "en", key),
                    "{locale}: {key}"
                );
            }
        }
    }
}

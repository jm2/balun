//! `balun-discover` follows the OS language for help and errors, quietly uses
//! English otherwise, and keeps its exit statuses. Every case here fails
//! argument parsing or prints help, so nothing is sent on the network.

#![cfg(target_os = "linux")]

use std::process::{Command, Output};

/// Run the real binary with only `LANG` deciding its language.
fn discover(lang: Option<&str>, arguments: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_balun-discover"));
    command
        .args(arguments)
        .env_remove("LANGUAGE")
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env_remove("LANG")
        .env_remove("RUST_LOG");
    if let Some(lang) = lang {
        command.env("LANG", lang);
    }
    command.output().expect("run balun-discover")
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).expect("UTF-8 output")
}

const SYNOPSIS: &str = "  balun-discover\n  balun-discover [--inspect] --local\n";

#[test]
fn help_follows_lang_and_falls_back_to_english_quietly() {
    for (lang, heading) in [
        (Some("de_DE.UTF-8"), "Verwendung:"),
        (Some("ja_JP.UTF-8"), "使い方："),
        (Some("xx_YY.UTF-8"), "Usage:"),
        (Some("C.UTF-8"), "Usage:"),
        (None, "Usage:"),
    ] {
        let output = discover(lang, &["--help"]);
        assert_eq!(output.status.code(), Some(0), "{lang:?}");
        assert!(
            output.stderr.is_empty(),
            "{lang:?}: {}",
            text(&output.stderr)
        );
        let stdout = text(&output.stdout);
        assert!(
            stdout.starts_with(&format!("{heading}\n{SYNOPSIS}")),
            "{lang:?}: {stdout}"
        );
        assert!(stdout.ends_with('\n'));
    }
}

#[test]
fn usage_errors_are_translated_and_exit_with_status_one() {
    let output = discover(Some("de_DE.UTF-8"), &["--bogus"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(
        stderr.starts_with("Fehler: unbekannte Option \"--bogus\"\n\nVerwendung:\n"),
        "{stderr}"
    );

    let output = discover(None, &["--bogus"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stderr).starts_with("Error: unknown option \"--bogus\"\n\nUsage:\n"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn rejected_values_are_quoted_inside_translated_errors() {
    let output = discover(Some("fr_FR.UTF-8"), &["--approved-range", "10.7.8.1/24"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        text(&output.stderr),
        "Erreur : plage approuvée non valide \"10.7.8.1/24\" : saisissez l’adresse réseau \
         sans bits d’hôte ni autre graphie\n"
    );

    let output = discover(Some("en_US.UTF-8"), &["--target", "localhost"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr),
        "Error: invalid targeted address \"localhost\": enter an address without a hostname, \
         URL, CIDR range, or port\n"
    );
}

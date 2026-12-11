//! LIVE slice 5, AC-55: the example env file and the recipe comments say what ADR 0002 says.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::Path;

fn repo_file(name: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::read_to_string(root.join(name)).unwrap()
}

/// The comment block directly above the recipe whose header line starts with `header`.
fn recipe_comment(justfile: &str, header: &str) -> String {
    let lines: Vec<&str> = justfile.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.starts_with(header))
        .unwrap_or_else(|| panic!("no recipe {header}"));
    lines[..at]
        .iter()
        .rev()
        .take_while(|l| l.starts_with('#'))
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn secret_docs_say_files_not_keychain_ac55() {
    let env_example = repo_file(".env.example");
    let justfile = repo_file("justfile");
    for (file, text) in [(".env.example", &env_example), ("justfile", &justfile)] {
        assert!(
            !text.to_lowercase().contains("keychain"),
            "{file} still mentions the Keychain"
        );
    }
    // Each of the three places names the directory itself.
    for (place, text) in [
        (".env.example", env_example.clone()),
        ("run comment", recipe_comment(&justfile, "run:")),
        (
            "secret recipe comment",
            recipe_comment(&justfile, "set-secret "),
        ),
    ] {
        assert!(
            text.contains("secrets/"),
            "{place} does not say secrets/: {text}"
        );
    }
    let comment = recipe_comment(&justfile, "set-secret ");
    assert!(comment.contains("HUMAN-ONLY"), "{comment}");
    assert!(comment.contains("0600"), "{comment}");
    // The name still reaches the binary as one quoted argument.
    let body = justfile
        .lines()
        .skip_while(|l| !l.starts_with("set-secret "))
        .nth(1)
        .unwrap();
    assert!(body.trim_end().ends_with("set-secret \"$1\""), "{body}");
}

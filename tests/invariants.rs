//! The repo invariants, pinned.
//!
//! The v0.1 surface is closed: Rust only, two dependencies, one schema, one
//! CLI.  `AGENTS.md` says so in prose, and prose drifts.  These tests make
//! the three rules mechanical, so a change to any of them is a decision that
//! somebody has to make on the record — not a side effect of a bug fix.
//!
//! The pins are deliberately coarse: a dependency name, a table name, a
//! command name.  A pin that broke on a moved line would train people to
//! delete the pin instead of the change.

use std::path::Path;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The direct dependencies: `rusqlite` (bundled) and `serde_json`, and
/// nothing else.  A third one belongs in `docs/003-decisions.md`.
#[test]
fn the_dependencies_are_the_two_that_were_approved() {
    let manifest = std::fs::read_to_string(root().join("Cargo.toml")).unwrap();
    let mut deps: Vec<String> = Vec::new();
    let mut other_sections: Vec<String> = Vec::new();
    let mut section = String::new();
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line.trim_matches(['[', ']']).to_string();
            if section != "dependencies" {
                other_sections.push(section.clone());
            }
            continue;
        }
        if section == "dependencies" {
            if let Some(name) = line.split('=').next().map(|s| s.trim()) {
                if !name.is_empty() {
                    deps.push(name.to_string());
                }
            }
        }
    }
    deps.sort();
    assert_eq!(
        deps,
        vec!["rusqlite".to_string(), "serde_json".to_string()],
        "the dependency set changed: every new dependency is a decision that \
         belongs in docs/003-decisions.md"
    );
    assert!(
        !other_sections
            .iter()
            .any(|s| s == "dev-dependencies" || s == "build-dependencies"),
        "a dev or build dependency appeared: {other_sections:?}"
    );
}

/// The schema: the tables of the v0.1 store, and the version that says which
/// shape they are.  A new table is a schema change, and a schema change
/// needs a version and a decision.
#[test]
fn the_schema_is_the_v0_1_shape() {
    let store = std::fs::read_to_string(root().join("src/store.rs")).unwrap();
    let mut tables: Vec<String> = Vec::new();
    let mut at = 0;
    while let Some(found) = store[at..].find("CREATE TABLE IF NOT EXISTS ") {
        let start = at + found + "CREATE TABLE IF NOT EXISTS ".len();
        let end = store[start..]
            .find('(')
            .map(|p| start + p)
            .unwrap_or(store.len());
        tables.push(store[start..end].trim().to_string());
        at = end;
    }
    tables.sort();
    assert_eq!(
        tables,
        vec![
            "assignment".to_string(),
            "blob".to_string(),
            "block".to_string(),
            "decision".to_string(),
            "effect".to_string(),
            "eval".to_string(),
            "event".to_string(),
            "input".to_string(),
            "kv".to_string(),
            "memory".to_string(),
            "message".to_string(),
            "meta".to_string(),
            "problem".to_string(),
            "reply".to_string(),
            "report".to_string(),
            "session".to_string(),
            "subscription".to_string(),
            "thread".to_string(),
            "ticket".to_string(),
            "trigger".to_string(),
        ],
        "the schema changed: a new table needs a schema version and a \
         decision in docs/003-decisions.md"
    );
    assert!(
        store.contains("pub const SCHEMA_VERSION: i64 = 1;"),
        "the schema version changed: the doctor compares it with the binary, \
         so a new shape needs a new version"
    );
}

/// The CLI: the v0.1 surface is closed, so a new command is a decision.
#[test]
fn the_cli_surface_is_closed() {
    let cli = std::fs::read_to_string(root().join("src/cli.rs")).unwrap();
    // The dispatch is one match on the first argument.
    let start = cli
        .find("match cmd.as_str()")
        .expect("the CLI dispatches on the first argument");
    let dispatch = &cli[start..];
    let mut commands: Vec<String> = Vec::new();
    for line in dispatch.lines() {
        // The match block ends with the arm block's closing brace.
        if line == "    }" {
            break;
        }
        let line = line.trim();
        if !line.starts_with('"') {
            continue;
        }
        // Every quoted alternative of the arm is part of the surface.
        let mut rest = line;
        while let Some(end) = rest.find('"') {
            let after = &rest[end + 1..];
            let Some(close) = after.find('"') else {
                break;
            };
            commands.push(after[..close].to_string());
            rest = &after[close + 1..];
            if !rest.trim_start().starts_with('|') {
                break;
            }
        }
    }
    commands.sort();
    assert_eq!(
        commands,
        vec![
            "--help".to_string(),
            "--version".to_string(),
            "-V".to_string(),
            "-h".to_string(),
            "aar".to_string(),
            "ask".to_string(),
            "brain".to_string(),
            "config".to_string(),
            "doctor".to_string(),
            "eval".to_string(),
            "forget".to_string(),
            "handoff".to_string(),
            "help".to_string(),
            "init".to_string(),
            "nap".to_string(),
            "note".to_string(),
            "poll".to_string(),
            "recall".to_string(),
            "serve".to_string(),
            "status".to_string(),
            "tickets".to_string(),
            "trigger".to_string(),
            "version".to_string(),
            "wake".to_string(),
            "zoom".to_string(),
        ],
        "the CLI surface changed: the v0.1 surface is closed, so a new \
         command is a decision, not a side effect"
    );
}

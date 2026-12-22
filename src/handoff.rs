//! The handoff: a comprehensive, machine-generated resume file.
//!
//! It is written from real state (git, TODO, gate log, file mtimes, the
//! store), never from the agent's memory.  `rushd handoff --check` is the hard
//! gate: it fails when the handoff is stale while work is open.

use crate::store::R;
use crate::util;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const HANDOFF: &str = "HANDOFF.md";

/// Sections the handoff must carry.  The gate checks for these, so a handoff
/// that lost its structure fails the gate instead of silently guiding wrong.
pub const SECTIONS: [&str; 8] = [
    "## Objective",
    "## What works",
    "## What is broken",
    "## Failing command",
    "## Next three actions",
    "## Files touched",
    "## Decisions",
    "## Invariants at risk",
];

#[derive(Debug, Clone)]
pub struct Facts {
    pub at: String,
    pub branch: String,
    pub head: String,
    pub dirty: Vec<String>,
    pub open_todo: Vec<String>,
    pub done_todo: Vec<String>,
    pub gate_tail: Vec<String>,
    pub newest_source: Option<(String, u128)>,
    pub invariants: Vec<String>,
    pub docs: Vec<String>,
    pub store: Option<String>,
    pub no_git: bool,
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

fn mtime(path: &Path) -> Option<u128> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(dur.as_secs() as u128 * 1_000_000_000 + dur.subsec_nanos() as u128)
}

/// Files whose change invalidates a handoff.
fn tracked_files(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.is_file() {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    for dir in ["src", "docs", "scripts", "tests"] {
        walk(&root.join(dir), &mut out);
    }
    for name in [
        "Cargo.toml",
        "Cargo.lock",
        "Makefile",
        "AGENTS.md",
        "TODO.md",
    ] {
        let p = root.join(name);
        if p.is_file() {
            out.push(p);
        }
    }
    out
}

pub fn gather(root: &Path) -> Facts {
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let no_git = branch.is_none();
    let branch = branch.unwrap_or_else(|| "no-git".into());
    let head = git(root, &["log", "--oneline", "-5"]).unwrap_or_else(|| "(no commits)".into());
    let dirty = git(root, &["status", "--porcelain"])
        .map(|s| s.lines().take(40).map(|l| l.to_string()).collect())
        .unwrap_or_default();

    let (open_todo, done_todo) = match read(&root.join("TODO.md")) {
        Some(text) => {
            let mut open = Vec::new();
            let mut done = Vec::new();
            for line in text.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("- [ ]") {
                    open.push(rest.trim().to_string());
                } else if let Some(rest) = t.strip_prefix("- [x]") {
                    done.push(rest.trim().to_string());
                }
            }
            (open, done)
        }
        None => (Vec::new(), Vec::new()),
    };

    let gate_tail = read(&root.join("target/gate.log"))
        .map(|t| {
            t.lines()
                .rev()
                .take(40)
                .map(|l| l.to_string())
                .collect::<Vec<String>>()
                .into_iter()
                .rev()
                .collect()
        })
        .unwrap_or_default();

    let mut newest: Option<(String, u128)> = None;
    for f in tracked_files(root) {
        if let Some(t) = mtime(&f) {
            let name = f
                .strip_prefix(root)
                .unwrap_or(&f)
                .to_string_lossy()
                .to_string();
            if newest.as_ref().map(|(_, best)| t > *best).unwrap_or(true) {
                newest = Some((name, t));
            }
        }
    }

    let invariants = read(&root.join("docs/001-architecture.md"))
        .map(|text| {
            text.lines()
                .filter_map(|l| {
                    let t = l.trim();
                    if t.starts_with("| I") {
                        let cells: Vec<&str> = t.split('|').map(|c| c.trim()).collect();
                        if cells.len() > 2 {
                            Some(format!("{} {}", cells[1], cells[2]))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let docs = {
        let mut v: Vec<String> = std::fs::read_dir(root.join("docs"))
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().is_file())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    };

    let store = crate::config::db_path();
    let store = if store.exists() {
        match crate::store::open(&store).map(|c| crate::doctor::run(&c)) {
            Ok(Ok(report)) => Some(report.render().trim_end().to_string()),
            _ => Some("(store exists but unreadable)".into()),
        }
    } else {
        None
    };

    Facts {
        at: util::now(),
        branch,
        head,
        dirty,
        open_todo,
        done_todo,
        gate_tail,
        newest_source: newest,
        invariants,
        docs,
        store,
        no_git,
    }
}

pub fn render(f: &Facts) -> String {
    let mut out = String::new();
    out.push_str("# HANDOFF — Rushd\n\n");
    out.push_str(&format!(
        "Generated: {} · branch: {}\n\n",
        f.at,
        if f.no_git {
            "no-git (repository not initialised)".to_string()
        } else {
            f.branch.clone()
        }
    ));

    out.push_str("## Objective\n\n");
    out.push_str("Build Rushd v0.1: a Rust, harness-agnostic personal agent kernel.\n");
    out.push_str("Permanent memory (aligned summary tree), event-driven triggers, Router/Worker\n");
    out.push_str("split, durable effects, watchdog. All gates green. No feature creep.\n\n");

    out.push_str("## What works\n\n");
    if f.gate_tail.is_empty() {
        out.push_str("- No gate log yet. Run: make check\n");
    } else {
        out.push_str("Last gate output (tail of target/gate.log):\n\n```\n");
        for line in &f.gate_tail {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("```\n\n");
    }
    if !f.done_todo.is_empty() {
        out.push_str("Recently completed:\n");
        for d in f.done_todo.iter().rev().take(10) {
            out.push_str(&format!("- {}\n", d));
        }
        out.push('\n');
    }
    out.push_str(&format!(
        "Docs: {}\n\n",
        if f.docs.is_empty() {
            "(none)".to_string()
        } else {
            f.docs.join(", ")
        }
    ));

    out.push_str("## What is broken\n\n");
    if f.open_todo.is_empty() {
        out.push_str("- Nothing open in TODO.md.\n");
    } else {
        for o in &f.open_todo {
            out.push_str(&format!("- {}\n", o));
        }
    }
    if let Some(store) = &f.store {
        out.push_str("\nStore invariants (rushd doctor):\n\n```\n");
        for line in store.lines() {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("```\n");
    } else {
        out.push_str("\n- No store yet at ~/.rushd/rushd.db. Run: rushd init\n");
    }
    out.push('\n');

    out.push_str("## Failing command\n\n");
    out.push_str("```\nmake check\n```\n");
    out.push_str("`make check` runs build, clippy, tests, `rushd eval all`,\n");
    out.push_str("`rushd doctor --strict`, and `rushd handoff --check`. It fails when\n");
    out.push_str("TODO has open items and this file is older than the newest source file.\n\n");

    out.push_str("## Next three actions\n\n");
    let actions: Vec<String> = if f.open_todo.is_empty() {
        vec![
            "make check — confirm the gates are green.".into(),
            "rushd eval all — prove the kernel still works.".into(),
            "rushd aar — write the lesson for the next session.".into(),
        ]
    } else {
        f.open_todo.iter().take(3).cloned().collect()
    };
    for (i, a) in actions.iter().enumerate() {
        out.push_str(&format!("{}. {}\n", i + 1, a));
    }
    out.push('\n');

    out.push_str("## Files touched\n\n");
    if f.dirty.is_empty() {
        out.push_str("- Working tree clean.\n");
    } else {
        for d in &f.dirty {
            out.push_str(&format!("- {}\n", d));
        }
    }
    if let Some((name, _)) = &f.newest_source {
        out.push_str(&format!("\nNewest tracked source file: {}\n", name));
    }
    out.push('\n');

    out.push_str("## Decisions\n\n");
    out.push_str("- Rust only. rusqlite (bundled) + serde_json are the only dependencies.\n");
    out.push_str("- One SQLite store; every external effect is a row committed with the\n");
    out.push_str("  state that decided it. Restart-safe by construction.\n");
    out.push_str("- Memory is an append-only log + aligned pow-2 summary tree + budgeted\n");
    out.push_str("  cover, split into scopes. Compression runs as an effect, never inline.\n");
    out.push_str("- Router gate is deterministic by default; only inferred input reaches\n");
    out.push_str("  a model. Explicit requests skip assessment.\n");
    out.push_str("- v0.1 surface closed. Improvement happens through memory and the eval gate.\n");
    out.push_str("- Compaction protocol: at 60% context, write this handoff, then compact.\n");
    out.push_str("  The harness plugin runs `rushd handoff` and triggers compaction; the\n");
    out.push_str("  gate fails when the handoff is stale.\n\n");

    out.push_str("## Invariants at risk\n\n");
    if f.invariants.is_empty() {
        out.push_str("- (docs/001-architecture.md has no invariant table)\n");
    } else {
        out.push_str("Full list: docs/001-architecture.md\n\n");
        for i in &f.invariants {
            out.push_str(&format!("- {}\n", i));
        }
    }
    out.push('\n');

    out.push_str("## Recent history\n\n```\n");
    for line in f.head.lines() {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("```\n\n");

    out.push_str("## Resume\n\n```\n");
    out.push_str("cat HANDOFF.md && make check\n");
    out.push_str("```\n");
    out.push_str("Continue from \"Next three actions\". Do not re-derive the design.\n");
    out
}

pub fn write(root: &Path) -> R<(String, PathBuf)> {
    let facts = gather(root);
    let text = render(&facts);
    let path = root.join(HANDOFF);
    // The handoff names tickets, files and decisions: owner-only.
    crate::store::write_private(&path, text.as_bytes())?;
    Ok((text, path))
}

#[derive(Debug, Clone)]
pub struct Check {
    pub ok: bool,
    pub reasons: Vec<String>,
}

/// The hard gate.  A handoff is stale when it is older than the newest tracked
/// source file, or when it lost a required section.
pub fn check(root: &Path) -> Check {
    let mut reasons = Vec::new();
    let path = root.join(HANDOFF);
    let text = match read(&path) {
        Some(t) => t,
        None => {
            reasons.push(format!("{} is missing", HANDOFF));
            return Check { ok: false, reasons };
        }
    };
    for section in SECTIONS {
        if !text.contains(section) {
            reasons.push(format!("{} lacks `{}`", HANDOFF, section));
        }
    }
    let facts = gather(root);
    if !facts.open_todo.is_empty() {
        let handoff_time = mtime(&path).unwrap_or(0);
        if let Some((name, source_time)) = &facts.newest_source {
            if *source_time > handoff_time {
                reasons.push(format!(
                    "{} is older than {} ({} vs {})",
                    HANDOFF, name, handoff_time, source_time
                ));
            }
        }
    }
    Check {
        ok: reasons.is_empty(),
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let p =
            std::env::temp_dir().join(format!("rushd-handoff-{}-{}", std::process::id(), nanos));
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::create_dir_all(p.join("docs")).unwrap();
        std::fs::write(p.join("TODO.md"), "- [ ] one\n- [x] two\n").unwrap();
        std::fs::write(
            p.join("docs/001-architecture.md"),
            "| I1 | memory append-only |\n",
        )
        .unwrap();
        p
    }

    #[test]
    fn writes_every_section() {
        let p = tmp();
        let (text, path) = write(&p).unwrap();
        for s in SECTIONS {
            assert!(text.contains(s), "missing {}", s);
        }
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn stale_handoff_fails_the_gate() {
        let p = tmp();
        write(&p).unwrap();
        assert!(check(&p).ok, "{:?}", check(&p).reasons);
        // A newer source file invalidates the handoff.
        std::thread::sleep(std::time::Duration::from_secs(1));
        std::fs::write(p.join("src/new.rs"), "fn main() {}").unwrap();
        let c = check(&p);
        assert!(!c.ok, "{:?}", c.reasons);
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn a_nested_source_file_invalidates_the_handoff() {
        let p = tmp();
        write(&p).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        std::fs::create_dir_all(p.join("tests/deep")).unwrap();
        std::fs::write(p.join("tests/deep/new.rs"), "fn main() {}").unwrap();
        let c = check(&p);
        assert!(!c.ok, "{:?}", c.reasons);
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn missing_handoff_fails_the_gate() {
        let p = tmp();
        assert!(!check(&p).ok);
        let _ = std::fs::remove_dir_all(&p);
    }
}

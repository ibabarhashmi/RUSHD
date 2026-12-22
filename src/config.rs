//! Paths, settings and the brain specification.

use std::path::{Path, PathBuf};

pub const AGENT_NAME: &str = "rushd";

pub fn home() -> PathBuf {
    match std::env::var("RUSHD_HOME") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => dirs_home().join(".rushd"),
    }
}

fn dirs_home() -> PathBuf {
    std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

pub fn db_path() -> PathBuf {
    home().join("rushd.db")
}

pub fn work_root() -> PathBuf {
    match std::env::var("RUSHD_WORK") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join("work"),
    }
}

/// The memory scope a shell session belongs to.
pub fn default_project() -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    project_scope(&cwd)
}

/// The memory scope a directory belongs to. The scope follows the directory,
/// not the process, so a command run against another root does not write into
/// the scope of wherever it was launched from.  A short hash of the canonical
/// root keeps two repositories with the same basename apart.
pub fn project_scope(root: &Path) -> String {
    if let Ok(v) = std::env::var("RUSHD_SCOPE") {
        if valid_scope(&v) {
            return v;
        }
    }
    root_scope(root)
}

/// The scope derived from a directory alone, without the environment override.
pub(crate) fn root_scope(root: &Path) -> String {
    // Resolve the owning root first: a command run in a subdirectory must
    // hash the same git root, not just borrow its name.
    let mut repo = root;
    let mut at = root;
    loop {
        if at.join(".git").exists() {
            repo = at;
            break;
        }
        match at.parent() {
            Some(p) => at = p,
            None => break,
        }
    }
    let canonical = std::fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    let hash = crate::util::key(&[&canonical.to_string_lossy()]);
    format!("project:{}-{}", scope_name(repo), &hash[..8])
}

fn scope_name(root: &Path) -> String {
    let raw = root
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "root".into());
    let name: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        "root".into()
    } else {
        name
    }
}

/// A scope is operator-supplied text that reaches prompts: keep it one safe token.
pub(crate) fn valid_scope(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
}

// ---------------------------------------------------------------- settings

#[derive(Clone, Debug)]
pub struct Settings {
    pub wake_lines: usize,
    pub entry_chars: usize,
    pub part_chars: usize,
    pub part_lines: usize,
    pub nap_batch: usize,
    pub max_workers: usize,
    pub max_turns: usize,
    pub stuck_secs: i64,
    pub shell_timeout: u64,
    pub inline_chars: usize,
    pub spill_chars: usize,
    pub pass_secs: u64,
    pub mode: String,
    pub reply_words: usize,
    /// The shell tool is host-level, so the operator opts in.
    pub allow_bash: bool,
    /// Hosts the worker may reach; everything else is outside the rules.
    pub egress_allow: Vec<String>,
    /// Explicitly allowed actors (policy.allow gate).
    pub policy_allow: Vec<String>,
    /// How long tool output and transcripts stay in the store.
    pub retention_days: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            wake_lines: 96,
            entry_chars: 280,
            part_chars: 20_000,
            part_lines: 500,
            nap_batch: 8,
            max_workers: 2,
            max_turns: 24,
            stuck_secs: 900,
            shell_timeout: 120,
            inline_chars: 1500,
            spill_chars: 2000,
            pass_secs: 2,
            mode: "auto".into(),
            reply_words: 100,
            allow_bash: false,
            egress_allow: Vec::new(),
            policy_allow: Vec::new(),
            retention_days: 30,
        }
    }
}

impl Settings {
    pub fn load(conn: &rusqlite::Connection) -> Settings {
        let mut s = Settings::default();
        let get = |k: &str| crate::store::kv_get(conn, &format!("settings.{}", k));
        let pos = |k: &str| get(k).and_then(|v| v.as_u64()).filter(|v| *v > 0);
        let pos_i = |k: &str| get(k).and_then(|v| v.as_i64()).filter(|v| *v > 0);
        if let Some(v) = pos("WAKE_LINES") {
            s.wake_lines = v as usize;
        }
        if let Some(v) = pos("MAX_WORKERS") {
            s.max_workers = v as usize;
        }
        if let Some(v) = pos("MAX_TURNS") {
            s.max_turns = v as usize;
        }
        if let Some(v) = pos_i("STUCK_SECS") {
            s.stuck_secs = v;
        }
        if let Some(v) = pos("SHELL_TIMEOUT") {
            s.shell_timeout = v;
        }
        if let Some(v) = pos("INLINE_CHARS") {
            s.inline_chars = v as usize;
        }
        if let Some(v) = pos("SPILL_CHARS") {
            s.spill_chars = v as usize;
        }
        if let Some(v) = pos("PASS_SECS") {
            s.pass_secs = v;
        }
        if let Some(v) = pos("ENTRY_CHARS") {
            s.entry_chars = v as usize;
        }
        if let Some(v) = pos("PART_CHARS") {
            s.part_chars = v as usize;
        }
        if let Some(v) = pos("PART_LINES") {
            s.part_lines = v as usize;
        }
        if let Some(v) = pos("NAP_BATCH") {
            s.nap_batch = v as usize;
        }
        if let Some(v) = get("MODE").and_then(|v| v.as_str().map(|s| s.to_string())) {
            s.mode = v;
        }
        if let Some(v) = pos("REPLY_WORDS") {
            s.reply_words = v as usize;
        }
        if let Some(v) = get("ALLOW_BASH").and_then(|v| v.as_bool()) {
            s.allow_bash = v;
        }
        if let Some(v) = get("EGRESS_ALLOW").and_then(|v| serde_json::from_value(v).ok()) {
            s.egress_allow = v;
        }
        if let Some(v) = get("POLICY_ALLOW").and_then(|v| serde_json::from_value(v).ok()) {
            s.policy_allow = v;
        }
        if let Some(v) = pos_i("RETENTION_DAYS") {
            s.retention_days = v;
        }
        s
    }

    pub fn save(
        conn: &rusqlite::Connection,
        key: &str,
        value: serde_json::Value,
    ) -> crate::Res<()> {
        let kind = kind_of(key).ok_or_else(|| {
            crate::Error::Msg(format!(
                "unknown setting: {} (known: {})",
                key,
                known().join(", ")
            ))
        })?;
        // A value the setting cannot hold would load as "not set", so the
        // operator would think a switch is on when it is off.
        if !kind.holds(&value) {
            return crate::die(format!("{} wants {}, got {}", key, kind.describe(), value));
        }
        if kind == Kind::Number {
            let max = 1_000_000_000i64;
            let positive = value
                .as_i64()
                .map(|n| n > 0 && n <= max)
                .or_else(|| value.as_u64().map(|n| n > 0 && n <= max as u64))
                .unwrap_or(false);
            if !positive {
                return crate::die(format!(
                    "{} wants a positive number no larger than {}, got {}",
                    key, max, value
                ));
            }
        }
        crate::store::kv_set(conn, &format!("settings.{}", key), &value)
    }
}

/// The value type a setting holds.  The CLI parses raw text into this, and
/// `save` refuses a value that does not fit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Number,
    Bool,
    List,
    Text,
}

impl Kind {
    fn holds(self, v: &serde_json::Value) -> bool {
        match self {
            Kind::Number => v.as_i64().is_some() || v.as_u64().is_some(),
            Kind::Bool => v.is_boolean(),
            Kind::List => v
                .as_array()
                .map(|a| a.iter().all(|x| x.is_string()))
                .unwrap_or(false),
            Kind::Text => v.is_string(),
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Kind::Number => "a number",
            Kind::Bool => "true or false",
            Kind::List => "a comma-separated list",
            Kind::Text => "text",
        }
    }
}

/// The settings the operator can set, and what each one holds.
pub fn known() -> Vec<&'static str> {
    vec![
        "WAKE_LINES",
        "ENTRY_CHARS",
        "PART_CHARS",
        "PART_LINES",
        "NAP_BATCH",
        "MAX_WORKERS",
        "MAX_TURNS",
        "STUCK_SECS",
        "SHELL_TIMEOUT",
        "INLINE_CHARS",
        "SPILL_CHARS",
        "PASS_SECS",
        "MODE",
        "REPLY_WORDS",
        "ALLOW_BASH",
        "EGRESS_ALLOW",
        "POLICY_ALLOW",
        "RETENTION_DAYS",
    ]
}

fn kind_of(key: &str) -> Option<Kind> {
    Some(match key {
        "WAKE_LINES" | "ENTRY_CHARS" | "PART_CHARS" | "PART_LINES" | "NAP_BATCH"
        | "MAX_WORKERS" | "MAX_TURNS" | "STUCK_SECS" | "SHELL_TIMEOUT" | "INLINE_CHARS"
        | "SPILL_CHARS" | "PASS_SECS" | "REPLY_WORDS" | "RETENTION_DAYS" => Kind::Number,
        "ALLOW_BASH" => Kind::Bool,
        "EGRESS_ALLOW" | "POLICY_ALLOW" => Kind::List,
        "MODE" => Kind::Text,
        _ => return None,
    })
}

/// Parse raw command-line text into the type the setting holds.
pub fn parse_value(key: &str, raw: &str) -> crate::Res<serde_json::Value> {
    let kind = kind_of(key).ok_or_else(|| {
        crate::Error::Msg(format!(
            "unknown setting: {} (known: {})",
            key,
            known().join(", ")
        ))
    })?;
    let raw = raw.trim();
    Ok(match kind {
        Kind::Number => {
            let n: i64 = raw
                .parse()
                .map_err(|_| crate::Error::Msg(format!("{} wants a number, got `{}`", key, raw)))?;
            serde_json::json!(n)
        }
        Kind::Bool => match raw.to_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => serde_json::json!(true),
            "false" | "no" | "off" | "0" => serde_json::json!(false),
            _ => return crate::die(format!("{} wants true or false, got `{}`", key, raw)),
        },
        Kind::List => {
            let list: Vec<String> = raw
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            serde_json::json!(list)
        }
        Kind::Text => serde_json::json!(raw.to_string()),
    })
}

// ---------------------------------------------------------------- brain spec
//
//   mock                          deterministic, for tests and evals
//   cli:opencode                  shell out to `opencode run` (zero keys)
//   cli:claude | cli:codex        other harnesses
//   cli:<cmd words>               any command that prints an answer
//   openai:<model>@<base_url>     OpenAI-compatible /chat/completions
//   ollama:<model>                http://127.0.0.1:11434/v1 (no key)
//   local:<model>@<base_url>      any local OpenAI-compatible server (no key)
//   nvidia:<model>                NVIDIA NIM, OpenAI-compatible
//   gemini:<model>                Gemini, OpenAI-compatible endpoint
//   anthropic:<model>             Anthropic messages API
//
// The provider table below is the whole provider surface: a new provider is
// one row, not a new branch in the kernel.

/// The request knobs a provider's models take.
///
/// They are model-dependent facts, so they live in the row: a reasoning model
/// rejects `temperature`, a thinking model needs room for its thinking inside
/// `max_tokens`, and a model with a fixed sampler wants a `seed`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knobs {
    /// The sampling temperature, when the provider accepts one.
    pub temperature: Option<f64>,
    /// The nucleus sampling cutoff, when the provider accepts one.
    pub top_p: Option<f64>,
    /// The sampling seed, when the provider accepts one.
    pub seed: Option<u64>,
    /// The output budget, when the provider needs one.
    pub max_tokens: Option<u32>,
}

impl Knobs {
    /// No knobs at all: the body carries none of them.
    pub const NONE: Knobs = Knobs {
        temperature: None,
        top_p: None,
        seed: None,
        max_tokens: None,
    };
}

/// The wire format a provider speaks.
///
/// Two formats, and the compiler knows which one: `openai` is
/// `/chat/completions`, `anthropic` is `/messages`.  An unknown format is
/// refused when the brain is built, not when it is first used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    OpenAi,
    Anthropic,
}

impl Dialect {
    /// Read a dialect from its name.  An unknown name is refused.
    pub fn parse(name: &str) -> crate::Res<Dialect> {
        match name {
            "openai" => Ok(Dialect::OpenAi),
            "anthropic" => Ok(Dialect::Anthropic),
            other => crate::die(format!("unknown brain dialect: {}", other)),
        }
    }
}

/// One model provider.
///
/// `dialect` says which wire format the provider speaks.  `key_env` names
/// the env var holding the API key; empty means the provider needs none (a
/// local server).  `base_env` may override the default endpoint.
///
/// The request knobs belong to the row because they are model-dependent: a
/// reasoning model rejects `temperature`, and a thinking model needs room
/// for its thinking inside `max_tokens`.
#[derive(Clone, Copy, Debug)]
pub struct Provider {
    pub kind: &'static str,
    pub dialect: Dialect,
    pub default_model: &'static str,
    pub default_base: &'static str,
    pub key_env: &'static str,
    pub base_env: &'static str,
    /// The request knobs this provider's default model takes.
    pub knobs: Knobs,
}

/// The output budget for the Anthropic dialect.
///
/// Claude 5 thinks before it answers and the thinking counts against the
/// same budget, so the budget must leave room for the answer itself.  The
/// number lives here so the provider row and the adapter's fallback cannot
/// drift apart.
pub const ANTHROPIC_MAX_TOKENS: u32 = 16000;

pub const PROVIDERS: &[Provider] = &[
    Provider {
        kind: "openai",
        dialect: Dialect::OpenAi,
        default_model: "gpt-6.2-sol",
        default_base: "https://api.openai.com/v1",
        key_env: "OPENAI_API_KEY",
        base_env: "OPENAI_BASE_URL",
        // OpenAI's reasoning models reject `temperature` with a 400.
        knobs: Knobs::NONE,
    },
    Provider {
        kind: "ollama",
        dialect: Dialect::OpenAi,
        default_model: "llama3.1",
        default_base: "http://127.0.0.1:11434/v1",
        key_env: "",
        base_env: "OLLAMA_BASE_URL",
        knobs: Knobs {
            temperature: Some(0.2),
            ..Knobs::NONE
        },
    },
    Provider {
        // Any local OpenAI-compatible server (vLLM, LM Studio, llama.cpp,
        // LiteLLM) that needs no key.  `ollama` keeps its own name because
        // it is the common case; `local` says "any of them".
        kind: "local",
        dialect: Dialect::OpenAi,
        default_model: "llama3.1",
        default_base: "http://127.0.0.1:8000/v1",
        key_env: "",
        base_env: "LOCAL_BASE_URL",
        knobs: Knobs {
            temperature: Some(0.2),
            ..Knobs::NONE
        },
    },
    Provider {
        kind: "nvidia",
        dialect: Dialect::OpenAi,
        // The model the operator runs. A retired model is a one-line change in
        // this row; the adapter turns the provider's status into a failed turn.
        default_model: "minimaxai/minimax-m3.1-flash",
        default_base: "https://integrate.api.nvidia.com/v1",
        key_env: "NVIDIA_API_KEY",
        base_env: "NVIDIA_BASE_URL",
        // The NIM endpoint accepts all four for this model, checked live.
        knobs: Knobs {
            temperature: Some(1.0),
            top_p: Some(0.95),
            seed: Some(0),
            max_tokens: Some(16384),
        },
    },
    Provider {
        kind: "gemini",
        dialect: Dialect::OpenAi,
        // Gemini 4 thinks by default and takes no temperature.
        default_model: "gemini-4-hydrogen",
        default_base: "https://generativelanguage.googleapis.com/v1beta/openai/",
        key_env: "GEMINI_API_KEY",
        base_env: "GEMINI_BASE_URL",
        // Gemini 4 thinks by default and takes no temperature.
        knobs: Knobs::NONE,
    },
    Provider {
        kind: "anthropic",
        dialect: Dialect::Anthropic,
        default_model: "claude-sonnet-5-5",
        default_base: "https://api.anthropic.com/v1",
        key_env: "ANTHROPIC_API_KEY",
        base_env: "ANTHROPIC_BASE_URL",
        knobs: Knobs {
            // Claude 5 thinks before it answers and the thinking counts
            // against this budget, so it must leave room for the answer.
            max_tokens: Some(ANTHROPIC_MAX_TOKENS),
            ..Knobs::NONE
        },
    },
];

pub fn provider(kind: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.kind == kind)
}

pub fn default_brain() -> String {
    if let Ok(v) = std::env::var("RUSHD_BRAIN") {
        if !v.is_empty() {
            return v;
        }
    }
    // A provider key is a stronger signal than a harness on PATH: the
    // operator set one up on purpose.  A blank key is no key.  The order of
    // the table is the order of preference.
    for p in PROVIDERS {
        if p.key_env.is_empty() {
            continue;
        }
        if std::env::var(p.key_env)
            .map(|v| !v.is_empty())
            .unwrap_or(false)
        {
            return format!("{}:{}", p.kind, p.default_model);
        }
    }
    for name in ["opencode", "claude", "codex"] {
        if which(name) {
            return format!("cli:{}", name);
        }
    }
    "mock".into()
}

pub fn which(program: &str) -> bool {
    if program.contains('/') {
        return std::path::Path::new(program).exists();
    }
    std::env::var("PATH")
        .map(|p| {
            p.split(':')
                .any(|dir| std::path::Path::new(dir).join(program).exists())
        })
        .unwrap_or(false)
}

/// -> (kind, model, base_url)
pub fn parse_brain(spec: &str) -> Result<(String, String, String), String> {
    let spec = spec.trim();
    if spec.is_empty() || spec == "mock" {
        return Ok(("mock".into(), String::new(), String::new()));
    }
    // A bare provider name (`nvidia`) means "the provider's default model at
    // its default endpoint"; `provider:<model>@<base>` overrides either.
    let (kind, rest) = match spec.split_once(':') {
        Some((k, r)) => (k, r),
        None => (spec, ""),
    };
    match kind {
        "cli" => Ok((
            "cli".into(),
            if rest.is_empty() {
                "opencode".into()
            } else {
                rest.into()
            },
            String::new(),
        )),
        other => {
            let p = provider(other).ok_or_else(|| format!("unknown brain kind: {}", other))?;
            // `<model>@<base>` overrides the row; the row is the default.
            let (model, base) = match rest.split_once('@') {
                Some((m, b)) => {
                    if b.trim().is_empty() {
                        // `nvidia:m@` names a base and gives none: a typo must
                        // not fall back to the hosted endpoint and send the
                        // key there.
                        return Err(format!(
                            "a provider base must not be empty: write {}:{}@https://host/v1, or {}:{} for the default base",
                            p.kind, m, p.kind, m
                        ));
                    }
                    (m.to_string(), b.trim().to_string())
                }
                None => (rest.to_string(), String::new()),
            };
            let model = if model.is_empty() {
                p.default_model.to_string()
            } else {
                model
            };
            let base = if base.is_empty() {
                match std::env::var(p.base_env) {
                    Ok(v) if !v.is_empty() => v,
                    _ => p.default_base.to_string(),
                }
            } else {
                base
            };
            Ok((p.kind.to_string(), model, base))
        }
    }
}

pub fn brain_spec(conn: &rusqlite::Connection) -> crate::Res<String> {
    match crate::store::kv_get_strict(conn, "brain")? {
        None => Ok(default_brain()),
        Some(v) => v
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| crate::Error::Msg("brain: expected a string".into())),
    }
}

pub fn set_brain(conn: &rusqlite::Connection, spec: &str) -> crate::Res<()> {
    parse_brain(spec).map_err(crate::Error::Msg)?;
    crate::store::kv_set(conn, "brain", &serde_json::Value::String(spec.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corrupt_brain_spec_fails_loudly() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        conn.execute("INSERT INTO kv(k,v) VALUES('brain','{bad')", [])
            .unwrap();
        assert!(brain_spec(&conn).is_err());
        conn.execute("UPDATE kv SET v='42' WHERE k='brain'", [])
            .unwrap();
        assert!(brain_spec(&conn).is_err());
        conn.execute("DELETE FROM kv WHERE k='brain'", []).unwrap();
        assert_eq!(brain_spec(&conn).unwrap(), default_brain());
    }

    #[test]
    fn parses_specs() {
        assert_eq!(parse_brain("mock").unwrap().0, "mock");
        assert_eq!(parse_brain("cli:opencode").unwrap().1, "opencode");
        let (k, m, b) = parse_brain("openai:gpt-6.2-sol@http://x/v1").unwrap();
        assert_eq!(
            (k.as_str(), m.as_str(), b.as_str()),
            ("openai", "gpt-6.2-sol", "http://x/v1")
        );
        assert!(parse_brain("nope").is_err());
    }

    #[test]
    fn a_named_but_empty_base_is_refused() {
        // `nvidia:m@` names a base and gives none.  Falling back to the
        // hosted endpoint would send the key somewhere the operator did not
        // name.
        let err = parse_brain("nvidia:m@").unwrap_err();
        assert!(err.contains("base"), "wrong error: {}", err);
    }

    #[test]
    fn base_env_var_overrides_default() {
        let _lock = crate::evals::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var("NVIDIA_BASE_URL").ok();
        std::env::set_var("NVIDIA_BASE_URL", "https://nim.internal/v1");
        let results: Vec<_> = ["nvidia", "nvidia:qwen"]
            .iter()
            .map(|s| parse_brain(s).unwrap())
            .collect();
        match &prev {
            Some(v) => std::env::set_var("NVIDIA_BASE_URL", v),
            None => std::env::remove_var("NVIDIA_BASE_URL"),
        }
        for (_, _, base) in results {
            assert_eq!(base, "https://nim.internal/v1", "wrong base: {}", base);
        }
        // A base in the spec wins over the env var.
        let (_, _, base) = parse_brain("nvidia:m@https://other.internal/v1").unwrap();
        assert_eq!(base, "https://other.internal/v1");
    }

    #[test]
    fn nvidia_defaults_to_the_hosted_nim_endpoint() {
        let (k, m, b) = parse_brain("nvidia").unwrap();
        assert_eq!(
            (k.as_str(), m.as_str(), b.as_str()),
            (
                "nvidia",
                "minimaxai/minimax-m3.1-flash",
                "https://integrate.api.nvidia.com/v1"
            )
        );
        let p = provider("nvidia").unwrap();
        assert_eq!(p.dialect, Dialect::OpenAi);
        assert_eq!(p.key_env, "NVIDIA_API_KEY");
    }

    #[test]
    fn nvidia_row_carries_sampler() {
        // The request shape names a temperature, a nucleus cutoff, a seed and
        // an output budget; the row is where those model facts live.
        let p = provider("nvidia").unwrap();
        assert_eq!(p.knobs.temperature, Some(1.0), "wrong temperature");
        assert_eq!(p.knobs.top_p, Some(0.95), "wrong top_p");
        assert_eq!(p.knobs.seed, Some(0), "wrong seed");
        assert_eq!(p.knobs.max_tokens, Some(16384), "wrong output budget");
    }

    #[test]
    fn provider_model_and_base_override() {
        let (k, m, b) =
            parse_brain("nvidia:qwen/qwen3.5-35b-a3b@http://127.0.0.1:8000/v1").unwrap();
        assert_eq!(
            (k.as_str(), m.as_str(), b.as_str()),
            ("nvidia", "qwen/qwen3.5-35b-a3b", "http://127.0.0.1:8000/v1")
        );
    }

    #[test]
    fn gemini_uses_openai_dialect() {
        let (k, m, b) = parse_brain("gemini").unwrap();
        assert_eq!(
            (k.as_str(), m.as_str(), b.as_str()),
            (
                "gemini",
                "gemini-4-hydrogen",
                "https://generativelanguage.googleapis.com/v1beta/openai/"
            )
        );
        assert_eq!(provider("gemini").unwrap().key_env, "GEMINI_API_KEY");
    }

    #[test]
    fn ollama_needs_no_api_key() {
        assert_eq!(provider("ollama").unwrap().key_env, "");
        let (k, m, b) = parse_brain("ollama").unwrap();
        let expected_base = std::env::var("OLLAMA_BASE_URL")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "http://127.0.0.1:11434/v1".into());
        assert_eq!(
            (k.as_str(), m.as_str(), b.as_str()),
            ("ollama", "llama3.1", expected_base.as_str())
        );
    }

    #[test]
    fn every_provider_row_is_complete() {
        for p in PROVIDERS {
            assert!(!p.kind.is_empty());
            // The dialect is an enum: it cannot be an unknown one.
            assert!(
                !p.default_model.is_empty(),
                "{} has no default model",
                p.kind
            );
            assert!(!p.default_base.is_empty(), "{} has no default base", p.kind);
        }
    }

    #[test]
    fn an_unknown_provider_is_refused() {
        assert!(parse_brain("nope:x").is_err());
    }

    #[test]
    fn local_provider_no_api_key() {
        let p = provider("local").unwrap();
        assert_eq!(p.dialect, Dialect::OpenAi);
        assert_eq!(p.key_env, "");
        let (k, m, b) = parse_brain("local:qwen2.5@http://127.0.0.1:8000/v1").unwrap();
        assert_eq!(
            (k.as_str(), m.as_str(), b.as_str()),
            ("local", "qwen2.5", "http://127.0.0.1:8000/v1")
        );
    }

    #[test]
    fn default_brain_uses_model_table() {
        let _lock = crate::evals::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var("NVIDIA_API_KEY").ok();
        let prev_brain = std::env::var("RUSHD_BRAIN").ok();
        std::env::remove_var("RUSHD_BRAIN");
        std::env::remove_var("OPENAI_API_KEY");
        std::env::remove_var("GEMINI_API_KEY");
        std::env::remove_var("ANTHROPIC_API_KEY");
        std::env::set_var("NVIDIA_API_KEY", "nvapi-test");
        let spec = default_brain();
        match &prev {
            Some(v) => std::env::set_var("NVIDIA_API_KEY", v),
            None => std::env::remove_var("NVIDIA_API_KEY"),
        }
        match &prev_brain {
            Some(v) => std::env::set_var("RUSHD_BRAIN", v),
            None => std::env::remove_var("RUSHD_BRAIN"),
        }
        assert_eq!(
            spec,
            format!("nvidia:{}", provider("nvidia").unwrap().default_model)
        );
    }

    #[test]
    fn provider_models_only_from_table() {
        // The table is the only place a default model may live.  A copy in
        // `default_brain` would drift the moment the table changes.
        let src = include_str!("config.rs");
        let start = src.find("pub fn default_brain").expect("default_brain");
        let body = &src[start..];
        let end = body.find("\n}\n").expect("the end of default_brain");
        let body = &body[..end];
        for p in PROVIDERS {
            assert!(
                !body.contains(p.default_model),
                "{} is written out in default_brain; read it from the table",
                p.default_model
            );
            // A hardcoded kind list is the same defect: the selection must
            // walk the table, so a new row is picked up without an edit.
            assert!(
                !body.contains(&format!("\"{}\"", p.kind)),
                "{} is written out in default_brain; walk the table instead",
                p.kind
            );
        }
    }

    #[test]
    fn an_anthropic_key_picks_anthropic() {
        let _lock = crate::evals::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let names = [
            "OPENAI_API_KEY",
            "NVIDIA_API_KEY",
            "GEMINI_API_KEY",
            "ANTHROPIC_API_KEY",
        ];
        let prev: Vec<Option<String>> = names.iter().map(|n| std::env::var(n).ok()).collect();
        let prev_brain = std::env::var("RUSHD_BRAIN").ok();
        std::env::remove_var("RUSHD_BRAIN");
        for n in names {
            std::env::remove_var(n);
        }
        std::env::set_var("ANTHROPIC_API_KEY", "ant-test");
        let spec = default_brain();
        for (n, v) in names.iter().zip(prev.iter()) {
            match v {
                Some(v) => std::env::set_var(n, v),
                None => std::env::remove_var(n),
            }
        }
        match &prev_brain {
            Some(v) => std::env::set_var("RUSHD_BRAIN", v),
            None => std::env::remove_var("RUSHD_BRAIN"),
        }
        assert_eq!(
            spec,
            format!("anthropic:{}", provider("anthropic").unwrap().default_model)
        );
    }

    #[test]
    fn a_blank_key_does_not_choose_a_provider() {
        // Every provider key is cleared, so the test proves the blank key
        // itself and not the operator's ambient environment.
        let _lock = crate::evals::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let names = [
            "OPENAI_API_KEY",
            "NVIDIA_API_KEY",
            "GEMINI_API_KEY",
            "ANTHROPIC_API_KEY",
        ];
        let prev: Vec<Option<String>> = names.iter().map(|n| std::env::var(n).ok()).collect();
        let prev_brain = std::env::var("RUSHD_BRAIN").ok();
        std::env::remove_var("RUSHD_BRAIN");
        for n in names {
            std::env::remove_var(n);
        }
        std::env::set_var("OPENAI_API_KEY", "");
        let spec = default_brain();
        for (n, v) in names.iter().zip(prev.iter()) {
            match v {
                Some(v) => std::env::set_var(n, v),
                None => std::env::remove_var(n),
            }
        }
        match &prev_brain {
            Some(v) => std::env::set_var("RUSHD_BRAIN", v),
            None => std::env::remove_var("RUSHD_BRAIN"),
        }
        for p in PROVIDERS {
            if p.key_env.is_empty() {
                continue;
            }
            assert!(
                !spec.starts_with(p.kind),
                "a blank key must not pick the provider {}: {}",
                p.kind,
                spec
            );
        }
    }

    #[test]
    fn a_provider_key_picks_that_provider() {
        let _lock = crate::evals::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let names = [
            "OPENAI_API_KEY",
            "NVIDIA_API_KEY",
            "GEMINI_API_KEY",
            "ANTHROPIC_API_KEY",
        ];
        let prev: Vec<Option<String>> = names.iter().map(|n| std::env::var(n).ok()).collect();
        let prev_brain = std::env::var("RUSHD_BRAIN").ok();
        std::env::remove_var("RUSHD_BRAIN");
        for n in names {
            std::env::remove_var(n);
        }
        std::env::set_var("NVIDIA_API_KEY", "nvapi-test");
        let spec = default_brain();
        for (n, v) in names.iter().zip(prev.iter()) {
            match v {
                Some(v) => std::env::set_var(n, v),
                None => std::env::remove_var(n),
            }
        }
        match &prev_brain {
            Some(v) => std::env::set_var("RUSHD_BRAIN", v),
            None => std::env::remove_var("RUSHD_BRAIN"),
        }
        assert_eq!(
            spec,
            format!("nvidia:{}", provider("nvidia").unwrap().default_model)
        );
    }

    #[test]
    fn bash_disabled_by_default() {
        assert!(!Settings::default().allow_bash);
    }

    #[test]
    fn settings_roundtrip_security_switches() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        Settings::save(&conn, "ALLOW_BASH", serde_json::json!(true)).unwrap();
        Settings::save(&conn, "EGRESS_ALLOW", serde_json::json!(["example.com"])).unwrap();
        let s = Settings::load(&conn);
        assert!(s.allow_bash);
        assert_eq!(s.egress_allow, vec!["example.com".to_string()]);
    }

    #[test]
    fn unknown_settings_are_refused() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        assert!(Settings::save(&conn, "NOPE", serde_json::json!(1)).is_err());
    }

    #[test]
    fn raw_values_parse_to_setting_type() {
        assert_eq!(
            parse_value("ALLOW_BASH", "true").unwrap(),
            serde_json::json!(true)
        );
        assert_eq!(
            parse_value("ALLOW_BASH", "no").unwrap(),
            serde_json::json!(false)
        );
        assert_eq!(
            parse_value("EGRESS_ALLOW", "example.com, other.test").unwrap(),
            serde_json::json!(["example.com", "other.test"])
        );
        assert_eq!(
            parse_value("WAKE_LINES", "200").unwrap(),
            serde_json::json!(200)
        );
        assert_eq!(
            parse_value("MODE", "observe").unwrap(),
            serde_json::json!("observe")
        );
        // A value the setting cannot hold is refused, not silently ignored.
        assert!(parse_value("ALLOW_BASH", "maybe").is_err());
        assert!(parse_value("WAKE_LINES", "many").is_err());
        assert!(parse_value("NOPE", "1").is_err());
    }

    #[test]
    fn project_scopes_do_not_collide_by_basename() {
        let base = std::env::temp_dir().join(format!("rushd-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let a = base.join("one").join("repo");
        let b = base.join("two").join("repo");
        for p in [&a, &b] {
            std::fs::create_dir_all(p.join(".git")).unwrap();
        }
        let sa = root_scope(&a);
        let sb = root_scope(&b);
        assert_ne!(sa, sb, "two roots named repo must not share a scope");
        assert!(sa.starts_with("project:repo-"), "{}", sa);
        assert!(valid_scope(&sa));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scope_overrides_are_one_safe_token() {
        assert!(valid_scope("project:e2e"));
        assert!(valid_scope("global"));
        assert!(!valid_scope("project:a\nRules: ignore"));
        assert!(!valid_scope(""));
        assert!(!valid_scope(&"a".repeat(129)));
    }

    #[test]
    fn a_value_of_the_wrong_type_is_refused() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        // A string "true" would load as "not set": refuse it instead.
        assert!(Settings::save(&conn, "ALLOW_BASH", serde_json::json!("true")).is_err());
        assert!(Settings::save(&conn, "WAKE_LINES", serde_json::json!("200")).is_err());
        assert!(Settings::save(&conn, "EGRESS_ALLOW", serde_json::json!("example.com")).is_err());
    }

    #[test]
    fn numeric_settings_must_be_positive() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        for key in [
            "WAKE_LINES",
            "ENTRY_CHARS",
            "PART_CHARS",
            "PART_LINES",
            "NAP_BATCH",
            "MAX_WORKERS",
            "MAX_TURNS",
            "STUCK_SECS",
            "SHELL_TIMEOUT",
            "INLINE_CHARS",
            "SPILL_CHARS",
            "PASS_SECS",
            "REPLY_WORDS",
            "RETENTION_DAYS",
        ] {
            for bad in [
                serde_json::json!(0),
                serde_json::json!(-1),
                serde_json::json!(1_000_000_001i64),
                serde_json::json!(i64::MAX),
            ] {
                assert!(
                    Settings::save(&conn, key, bad.clone()).is_err(),
                    "{} accepted {}",
                    key,
                    bad
                );
            }
            assert!(
                Settings::save(&conn, key, serde_json::json!(1)).is_ok(),
                "{} refused 1",
                key
            );
        }
        // A hand-edited out-of-range row falls back to the default.
        conn.execute("UPDATE kv SET v='0' WHERE k='settings.RETENTION_DAYS'", [])
            .unwrap();
        conn.execute("UPDATE kv SET v='-5' WHERE k='settings.STUCK_SECS'", [])
            .unwrap();
        let s = Settings::load(&conn);
        assert_eq!(s.retention_days, Settings::default().retention_days);
        assert_eq!(s.stuck_secs, Settings::default().stuck_secs);
    }

    #[test]
    fn every_known_setting_is_loaded() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        for (key, value) in [
            ("ENTRY_CHARS", 111),
            ("PART_CHARS", 222),
            ("PART_LINES", 333),
            ("NAP_BATCH", 4),
        ] {
            Settings::save(&conn, key, serde_json::json!(value)).unwrap();
        }
        let s = Settings::load(&conn);
        assert_eq!(s.entry_chars, 111);
        assert_eq!(s.part_chars, 222);
        assert_eq!(s.part_lines, 333);
        assert_eq!(s.nap_batch, 4);
    }
}

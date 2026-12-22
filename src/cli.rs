//! The `rushd` command.  Small surface, closed set: every command maps to one
//! kernel operation.  No command invents behaviour the kernel lacks.

use crate::config::{self, Settings};
use crate::doctor;
use crate::evals;
use crate::kernel;
use crate::loops;
use crate::memory;
use crate::server;
use crate::sources;
use crate::store::{self, R};
use crate::util;
use rusqlite::Connection;
use serde_json::json;

pub const USAGE: &str = r#"rushd — a personal agent kernel

Usage: rushd <command> [args]

Memory
  init                          create the store and the work directory
  wake [part] [T] [--scope S]  read the memory
  note <text> [--scope S]      record one line (max 280 bytes)
  recall <pattern> [--scope S] search the memory
  zoom <a-b> [--scope S]       open a summary node
  nap [scope] | nap <a-b> "<line>" [--scope S]
                                compress pending summaries
  forget <a-b> [--scope S]     drop a summary and rebuild it

Work
  ask <text>                   take work on the cli thread and run it now
  trigger <text> [--source S --thread T --actor A]
  poll --file PATH | --url URL [--thread T]
  tickets                      list open tickets
  status                       store summary
  serve [--http ADDR]          run the kernel loop (and the HTTP door)

Brain and settings
  brain                        show the brain specification
  brain set <spec>             mock | cli:opencode | openai | ollama | local | nvidia | gemini | anthropic
                               spec: <provider>[:<model>[@<base>]]
                               local:qwen2.5@http://127.0.0.1:8000/v1   local server, no key
  brain test                   ask the brain for one step
  config                       show settings
  config <KEY> <VALUE>         set one setting (numbers, true/false, lists)

Checks
  doctor [--strict]            check the invariants
  eval [all|memory|kernel|effects|e2e|crash|adversarial|live]
  aar                          after action review; writes AAR.md and LESSONS.md

Handoff (compaction protocol)
  handoff                      write HANDOFF.md from real state
  handoff --check              gate: fail when the handoff is stale
"#;

pub fn run(args: &[String]) -> R<i32> {
    let mut args = args.to_vec();
    if args.is_empty() {
        print!("{}", USAGE);
        return Ok(0);
    }
    let cmd = args.remove(0);
    match cmd.as_str() {
        "help" | "--help" | "-h" => {
            print!("{}", USAGE);
            Ok(0)
        }
        "version" | "--version" | "-V" => {
            println!("rushd {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        "init" => cmd_init(),
        "wake" => cmd_wake(&args),
        "note" => cmd_note(&args),
        "recall" => cmd_recall(&args),
        "zoom" => cmd_zoom(&args),
        "nap" => cmd_nap(&args),
        "forget" => cmd_forget(&args),
        "config" => cmd_config(&args),
        "brain" => cmd_brain(&args),
        "ask" => cmd_ask(&args),
        "trigger" => cmd_trigger(&args),
        "poll" => cmd_poll(&args),
        "tickets" => cmd_tickets(),
        "status" => cmd_status(),
        "serve" => cmd_serve(&args),
        "doctor" => cmd_doctor(&args),
        "eval" => cmd_eval(&args),
        "aar" => cmd_aar(),
        "handoff" => cmd_handoff(&args),
        other => crate::die(format!("unknown command `{}`. Run: rushd help", other)),
    }
}

// ---------------------------------------------------------------- helpers

struct Opts {
    positional: Vec<String>,
    flags: Vec<(String, String)>,
}

fn parse_opts(args: &[String], value_flags: &[&str], bool_flags: &[&str]) -> R<Opts> {
    let mut positional = Vec::new();
    let mut flags = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(name) = a.strip_prefix("--") {
            if value_flags.contains(&name) {
                let Some(value) = args.get(i + 1) else {
                    return crate::die(format!("option --{} needs a value", name));
                };
                if value.starts_with("--") {
                    return crate::die(format!("option --{} needs a value", name));
                }
                flags.push((name.to_string(), value.clone()));
                i += 2;
                continue;
            }
            if bool_flags.contains(&name) {
                flags.push((name.to_string(), "true".into()));
            } else {
                return crate::die(format!("unknown option --{}", name));
            }
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    Ok(Opts { positional, flags })
}

impl Opts {
    fn get(&self, name: &str) -> Option<&str> {
        self.flags
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|(k, _)| k == name)
    }
    fn scope(&self) -> R<String> {
        let scope = self
            .get("scope")
            .map(|s| s.to_string())
            .unwrap_or_else(config::default_project);
        if !config::valid_scope(&scope) {
            return crate::die(format!(
                "invalid scope `{}`: use one token of letters, digits, '.', '_', '-' or ':'",
                scope
            ));
        }
        Ok(scope)
    }
}

fn open() -> R<Connection> {
    store::open(&config::db_path())
}

fn rest(args: &[String]) -> String {
    args.join(" ").trim().to_string()
}

// ---------------------------------------------------------------- commands

fn cmd_init() -> R<i32> {
    let home = config::home();
    std::fs::create_dir_all(&home)?;
    let work = config::work_root();
    std::fs::create_dir_all(&work)?;
    // The work root holds what the worker writes: owner-only, like the store.
    store::restrict(&work)?;
    let conn = open()?;
    let brain = config::brain_spec(&conn)?;
    println!("rushd home: {}", home.display());
    println!("store:      {}", config::db_path().display());
    println!("work:       {}", config::work_root().display());
    println!("brain:      {}", brain);
    println!();
    println!("Next: rushd ask \"rushd make a health endpoint\"");
    Ok(0)
}

fn cmd_wake(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["scope"], &[])?;
    let part: usize = match o.positional.first() {
        Some(s) => s
            .parse()
            .map_err(|_| crate::Error::Msg(format!("wake part `{}` is not a number", s)))?,
        None => 1,
    };
    let snapshot: Option<i64> = match o.positional.get(1) {
        Some(s) => Some(
            s.parse()
                .map_err(|_| crate::Error::Msg(format!("wake snapshot `{}` is not a number", s)))?,
        ),
        None => None,
    };
    let scope = o.scope()?;
    let conn = open()?;
    let budget = Settings::load(&conn).wake_lines;
    print!("{}", memory::wake(&conn, &scope, budget, part, snapshot)?);
    Ok(0)
}

fn cmd_note(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["scope"], &[])?;
    let text = rest(&o.positional);
    if text.is_empty() {
        return crate::die("note needs text: rushd note \"<one line>\"");
    }
    let mut conn = open()?;
    let scope = o.scope()?;
    let seq = store::with_tx(&mut conn, |tx| {
        let seq = memory::append(tx, &scope, &util::today(), &text)?;
        crate::effects::enqueue(tx, "compress", &scope, json!({"scope": scope}), 1)?;
        Ok(seq)
    })?;
    println!("noted #{} in {}", seq, scope);
    Ok(0)
}

fn cmd_recall(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["scope"], &[])?;
    let pattern = rest(&o.positional);
    if pattern.is_empty() {
        return crate::die("recall needs a pattern");
    }
    let conn = open()?;
    let scope = o.scope()?;
    print!("{}", memory::recall(&conn, &scope, &pattern, 8000)?);
    Ok(0)
}

fn cmd_zoom(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["scope"], &[])?;
    let id = o.positional.first().cloned().unwrap_or_default();
    let (lo, hi) = memory::parse_block(&id)?;
    let conn = open()?;
    let scope = o.scope()?;
    print!("{}", memory::zoom(&conn, &scope, lo, hi)?);
    Ok(0)
}

fn cmd_nap(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["scope"], &[])?;
    if let Some(first) = o.positional.first() {
        let block_id = first
            .split_once('-')
            .is_some_and(|(a, b)| a.parse::<i64>().is_ok() && b.parse::<i64>().is_ok());
        if block_id {
            let (lo, hi) = memory::parse_block(first)?;
            let line = o.positional[1..].join(" ").trim().to_string();
            if line.is_empty() {
                return crate::die("nap needs a summary line: rushd nap <a-b> \"<line>\"");
            }
            let scope = o.scope()?;
            let conn = open()?;
            if !memory::block_put(&conn, &scope, lo, hi, &line)? {
                return crate::die(format!(
                    "{} is not the next block to compress in {}: run `rushd wake`",
                    first, scope
                ));
            }
            println!("compressed #{} in {}", first, scope);
            return Ok(0);
        }
        if o.get("scope").is_some() {
            return crate::die(
                "give the scope once, either as `--scope S` or as the positional scope",
            );
        }
    }
    let scope = match o.positional.first() {
        Some(s) => s.clone(),
        None => o.scope()?,
    };
    if !config::valid_scope(&scope) {
        return crate::die(format!(
            "invalid scope `{}`: use one token of letters, digits, '.', '_', '-' or ':'",
            scope
        ));
    }
    let mut conn = open()?;
    let done = loops::compress(&mut conn, &scope, 64)?;
    println!("compressed {} block(s) in {}", done, scope);
    Ok(0)
}

fn cmd_forget(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["scope"], &[])?;
    let id = o.positional.first().cloned().unwrap_or_default();
    let (lo, hi) = memory::parse_block(&id)?;
    let conn = open()?;
    let scope = o.scope()?;
    println!("{}", memory::forget(&conn, &scope, lo, hi)?);
    Ok(0)
}

fn cmd_config(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &[], &[])?;
    let conn = open()?;
    if o.positional.is_empty() {
        let s = Settings::load(&conn);
        println!("brain:        {}", config::brain_spec(&conn)?);
        println!("wake_lines:   {}", s.wake_lines);
        println!("entry_chars:  {}", s.entry_chars);
        println!("part_chars:   {}", s.part_chars);
        println!("part_lines:   {}", s.part_lines);
        println!("nap_batch:    {}", s.nap_batch);
        println!("max_workers:  {}", s.max_workers);
        println!("max_turns:    {}", s.max_turns);
        println!("stuck_secs:   {}", s.stuck_secs);
        println!("shell_time:   {}", s.shell_timeout);
        println!("inline_chars: {}", s.inline_chars);
        println!("spill_chars:  {}", s.spill_chars);
        println!("pass_secs:    {}", s.pass_secs);
        println!("mode:         {}", s.mode);
        println!("reply_words:  {}", s.reply_words);
        println!("allow_bash:   {}", s.allow_bash);
        println!("egress_allow: {}", s.egress_allow.join(","));
        println!("policy_allow: {}", s.policy_allow.join(","));
        println!("retention_days: {}", s.retention_days);
        println!("home:         {}", config::home().display());
        return Ok(0);
    }
    let key = o.positional[0].clone();
    let value = rest(&o.positional[1..]);
    let parsed = config::parse_value(&key, &value)?;
    Settings::save(&conn, &key, parsed)?;
    println!("{} = {}", key, value);
    Ok(0)
}

fn cmd_brain(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &[], &[])?;
    let conn = open()?;
    if o.positional.first().map(|s| s.as_str()) == Some("set") {
        let spec = o.positional.get(1).cloned().unwrap_or_default();
        if spec.is_empty() {
            return crate::die("brain set needs a specification");
        }
        config::set_brain(&conn, &spec)?;
        println!("brain = {}", spec);
        return Ok(0);
    }
    if o.positional.first().map(|s| s.as_str()) == Some("test") {
        let spec = config::brain_spec(&conn)?;
        let b = crate::brain::from_spec(&spec)?;
        let step = b.step(
            "Answer with one JSON object: \
{\"thought\":\"...\",\"tool\":\"finish\",\"args\":{\"kind\":\"ready\",\"text\":\"...\"}}",
            &[crate::brain::Msg::user("Reply with the single word ok.")],
            &[],
        )?;
        println!("brain: {}", b.name());
        println!("tool:  {}", step.tool);
        println!("args:  {}", step.args);
        return Ok(0);
    }
    println!("{}", config::brain_spec(&conn)?);
    Ok(0)
}

fn cmd_ask(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["thread"], &[])?;
    let text = rest(&o.positional);
    if text.is_empty() {
        return crate::die("ask needs text");
    }
    let thread = o.get("thread").unwrap_or("cli:main").to_string();
    let mut conn = open()?;
    let r = kernel::receive(
        &mut conn,
        "cli",
        &thread,
        "person",
        &text,
        &util::now(),
        json!({}),
    )?;
    if r.duplicate {
        println!("duplicate trigger {}", r.id);
        return Ok(0);
    }
    if let Some(eval) = &r.eval {
        println!("queued for assessment: {}", eval);
        loops::drain(&mut conn, 8, true)?;
        // The assessor may accept the candidate and start a ticket; show it
        // exactly like a direct request instead of hiding the result.
        use rusqlite::OptionalExtension;
        let ticket: Option<String> = conn
            .query_row(
                "SELECT id FROM ticket WHERE origin=?1",
                rusqlite::params![&r.id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(ticket) = ticket else {
            return Ok(0);
        };
        println!("ticket {}", kernel::short_ticket(&ticket));
        loops::drain(&mut conn, 32, true)?;
        return report_ticket(&conn, &ticket);
    }
    let ticket = match (&r.decision, r.fanned.first()) {
        (Some(ticket), _) => {
            println!("ticket {}", kernel::short_ticket(ticket));
            ticket.clone()
        }
        (None, Some(ticket)) => {
            // A follow-up on a thread with an open ticket continues that
            // ticket.  The operator must be told which one: otherwise the
            // detail they added looks lost.
            println!("continuing ticket {}", kernel::short_ticket(ticket));
            ticket.clone()
        }
        (None, None) => {
            println!("no ticket: the trigger was not a request");
            return Ok(0);
        }
    };
    loops::drain(&mut conn, 32, true)?;
    report_ticket(&conn, &ticket)
}

fn report_ticket(conn: &Connection, ticket: &str) -> R<i32> {
    let replies: Vec<(String, String)> = {
        let mut st =
            conn.prepare("SELECT purpose, text FROM reply WHERE ticket=?1 ORDER BY rowid")?;
        let rows = st.query_map([ticket], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (purpose, text) in replies {
        println!("[{}] {}", purpose, text);
    }
    let t = kernel::ticket(conn, ticket)?;
    println!("stage: {}", t.stage);
    Ok(0)
}

fn cmd_trigger(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["source", "thread", "actor"], &[])?;
    let text = rest(&o.positional);
    if text.is_empty() {
        return crate::die("trigger needs text");
    }
    let source = o.get("source").unwrap_or("cli").to_string();
    let thread = o.get("thread").unwrap_or("cli:main").to_string();
    let actor = o.get("actor").unwrap_or("person").to_string();
    let mut conn = open()?;
    let r = kernel::receive(
        &mut conn,
        &source,
        &thread,
        &actor,
        &text,
        &util::now(),
        json!({}),
    )?;
    println!(
        "trigger {} · duplicated={} · fanned={} · eval={:?} · ticket={:?}",
        r.id,
        r.duplicate,
        r.fanned.len(),
        r.eval,
        r.decision
    );
    println!("{}", work_hint(&conn)?);
    Ok(0)
}

/// Where the queued work will run.  The trigger is recorded, but the work
/// only runs when a daemon is running: the operator must be told which one.
///
/// The pid row is read strictly: a corrupt row is a store problem, and D17
/// says it fails loudly instead of being papered over with a guess.
fn work_hint(conn: &Connection) -> R<String> {
    Ok(match store::kv_get_i64_strict(conn, "instance.pid")? {
        Some(pid) if util::pid_alive(pid) => {
            format!("work: queued; the daemon (pid {}) will run it", pid)
        }
        _ => "work: queued; no daemon is running, so it waits until one starts (run rushd serve)"
            .to_string(),
    })
}

fn cmd_poll(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["file", "url", "thread"], &[])?;
    if o.get("file").is_some() && o.get("url").is_some() {
        return crate::die("poll takes one of --file PATH or --url URL, not both");
    }
    let thread = o.get("thread").unwrap_or("poll").to_string();
    let mut conn = open()?;
    let got = if let Some(path) = o.get("file") {
        sources::poll_file(&mut conn, path, &thread)?
    } else if let Some(url) = o.get("url") {
        sources::poll_http(&mut conn, url, &thread)?
    } else {
        return crate::die("poll needs --file PATH or --url URL");
    };
    println!("{} trigger(s)", got.len());
    for r in got {
        println!("  {} · ticket={:?} eval={:?}", r.id, r.decision, r.eval);
    }
    println!("{}", work_hint(&conn)?);
    Ok(0)
}

fn cmd_tickets() -> R<i32> {
    let conn = open()?;
    let tickets = kernel::open_tickets(&conn)?;
    if tickets.is_empty() {
        println!("no open tickets");
        return Ok(0);
    }
    for t in tickets {
        println!(
            "{}  {:<12} {:<14} {}",
            kernel::short_ticket(&t.id),
            t.stage,
            t.state,
            t.title
        );
    }
    Ok(0)
}

fn cmd_status() -> R<i32> {
    let conn = open()?;
    // One way to read a count, and a count that cannot be read is an error:
    // the status an operator reads must not invent a zero.
    let count = |sql: &str| -> R<i64> { store::count(&conn, sql) };
    let (due, running, failed) = crate::effects::counts(&conn)?;
    println!("home:      {}", config::home().display());
    println!("brain:     {}", config::brain_spec(&conn)?);
    println!("triggers:  {}", count("SELECT COUNT(*) FROM trigger")?);
    println!(
        "tickets:   {} open / {} ended",
        count("SELECT COUNT(*) FROM ticket WHERE state='open'")?,
        count("SELECT COUNT(*) FROM ticket WHERE state='ended'")?
    );
    // The outcomes of the ended tickets: a ticket that was stopped must read
    // as "stopped", not only as gone.
    let outcomes: Vec<(String, i64)> = {
        let mut st = conn.prepare(
            "SELECT COALESCE(outcome,'none'), COUNT(*) FROM ticket
             WHERE state='ended' GROUP BY COALESCE(outcome,'none') ORDER BY 1",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if outcomes.is_empty() {
        println!("outcomes:  none");
    } else {
        println!("outcomes:");
        for (outcome, n) in outcomes {
            println!("  {} {}", outcome, n);
        }
    }
    // The assessor's decisions: a trigger that produced no ticket still has
    // an answer.
    let decisions: Vec<(String, i64)> = {
        let mut st = conn
            .prepare("SELECT outcome, COUNT(*) FROM decision GROUP BY outcome ORDER BY outcome")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if decisions.is_empty() {
        println!("decisions: none");
    } else {
        println!("decisions:");
        for (outcome, n) in decisions {
            println!("  {} {}", outcome, n);
        }
    }
    println!("reports:   {}", count("SELECT COUNT(*) FROM report")?);
    println!("memories:  {}", count("SELECT COUNT(*) FROM memory")?);
    println!("effects:   {due} due / {running} running / {failed} failed");
    let problems = store::problems(&conn)?;
    if problems.is_empty() {
        println!("problems:  none");
    } else {
        println!("problems:");
        for (code, r, text, at) in problems {
            println!("  {} {} ({}) {}", code, r, at, util::clip(&text, 160));
        }
    }
    Ok(0)
}

fn cmd_serve(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &["http"], &[])?;
    let mut conn = open()?;
    if let Some(addr) = o.get("http") {
        // The HTTP door needs the store open for its own threads.
        drop(conn);
        server::serve(addr)?;
        return Ok(0);
    }
    loops::serve(&mut conn)?;
    Ok(0)
}

fn cmd_doctor(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &[], &["strict"])?;
    let conn = open()?;
    let report = doctor::run(&conn)?;
    print!("{}", report.render());
    let ok = if o.has("strict") {
        report.strict_ok()
    } else {
        report.ok()
    };
    Ok(if ok { 0 } else { 1 })
}

fn cmd_eval(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &[], &[])?;
    let name = o
        .positional
        .first()
        .cloned()
        .unwrap_or_else(|| "all".to_string());
    let outcomes = if name == "all" {
        evals::all()
    } else {
        let mut v = vec![evals::run_named(&name)];
        // A named gate is not a clean bill of health: the doctor runs too.
        if name != "doctor" {
            v.push(evals::run_named("doctor"));
        }
        v
    };
    let mut ok = true;
    for out in &outcomes {
        let mark = if out.skipped {
            "skip"
        } else if out.ok {
            "ok  "
        } else {
            "FAIL"
        };
        println!(
            "{}  {:<12} {}",
            mark,
            out.name,
            util::clip(&out.detail, 200)
        );
        if !out.ok {
            ok = false;
        }
    }
    Ok(if ok { 0 } else { 1 })
}

fn cmd_aar() -> R<i32> {
    let conn = open()?;
    let (text, s) = crate::aar::write(&conn)?;
    print!("{}", text);
    println!(
        "\nwrote AAR.md; {} new lesson(s), {} already known, {} gauge(s) rendered",
        s.new, s.repeated, s.gauges
    );
    Ok(0)
}

fn cmd_handoff(args: &[String]) -> R<i32> {
    let o = parse_opts(args, &[], &["check"])?;
    let root = std::env::current_dir()?;
    if o.has("check") {
        let c = crate::handoff::check(&root);
        if c.ok {
            println!("handoff: fresh");
            return Ok(0);
        }
        for r in &c.reasons {
            eprintln!("handoff: {}", r);
        }
        return Ok(1);
    }
    let (text, path) = crate::handoff::write(&root)?;
    println!(
        "handoff: wrote {} ({} lines)",
        path.display(),
        text.lines().count()
    );
    Ok(0)
}

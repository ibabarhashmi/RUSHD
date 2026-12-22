//! The loops: worker, effect handlers, passes, watchdog, serve.

use crate::brain::{self, Msg};
use crate::config::{self, Settings};
use crate::effects::{self, Effect};
use crate::kernel;
use crate::memory;
use crate::prompts;
use crate::store::{self, R};
use crate::tools::{self, Ctx};
use crate::util;
use rusqlite::Connection;
use serde_json::json;
use std::time::Duration;

// ---------------------------------------------------------------- worker

/// What the worker is told when its answer names no tool.
const NO_TOOL: &str = "your answer named no tool. Answer with one JSON object: \
{\"thought\":\"one short sentence\",\"tool\":\"<tool name>\",\"args\":{...}}";

/// What the worker is told when its report names no kind.
const NO_KIND: &str = "your report named no kind. Use one of: ready, blocked, failed, \
dropped, waiting, progress.";

/// One assignment: a fresh context, the ticket's directory, a bounded tool
/// loop, and exactly one report at the end.
pub fn run_worker(
    conn: &mut Connection,
    ticket: &str,
    assignment: &str,
    brain_spec: &str,
) -> R<()> {
    let t = kernel::ticket(conn, ticket)?;
    if t.dir.trim().is_empty() {
        return crate::die(format!("ticket {} has no working directory", ticket));
    }
    let settings = Settings::load(conn);
    let dir = std::path::PathBuf::from(&t.dir);
    std::fs::create_dir_all(&dir)?;
    crate::store::restrict(&dir)?;
    kernel::start_assignment(conn, assignment)?;
    kernel::set_assignment_pid(conn, assignment, std::process::id() as i64)?;

    let session = format!("wrk_{}", kernel::short_ticket(ticket));
    conn.execute(
        "INSERT OR IGNORE INTO session(id,role,ticket,model,created_at) VALUES(?1,'worker',?2,?3,?4)",
        rusqlite::params![session, ticket, brain_spec, util::now()],
    )?;

    let system = prompts::worker_system(conn, ticket)?;
    let inputs = kernel::unread_inputs(conn, ticket)?;
    let mut msgs: Vec<Msg> = Vec::new();
    msgs.push(Msg::user(prompts::worker_brief(conn, ticket, &inputs)?));
    let input_ids: Vec<String> = inputs.iter().map(|(id, _, _)| id.clone()).collect();

    let specs = tools::specs();
    let scope = t.scope.clone();
    let brain = brain::from_spec(brain_spec)?;

    let mut turns = 0usize;
    let mut finished = false;
    let mut cancelled = false;
    while turns < settings.max_turns {
        turns += 1;
        // The person may have withdrawn the mandate while we worked.  A
        // cancelled ticket gets no more tools and no report.
        if kernel::ticket(conn, ticket)?.state != "open" {
            cancelled = true;
            break;
        }
        // The heartbeat says "alive": it is refreshed before and after the
        // brain call, so a slow model is not mistaken for a dead worker.
        kernel::heartbeat(conn, assignment)?;
        let step = match brain.step(&system, &msgs, &specs) {
            Ok(s) => s,
            Err(e) => {
                // A provider failure is not the worker's fault: report it as a
                // failed turn so the watchdog can decide to retry.
                kernel::report(
                    conn,
                    ticket,
                    assignment,
                    kernel::ReportKind::Failed,
                    &format!("brain error: {}", e),
                    None,
                    &input_ids,
                )?;
                return Ok(());
            }
        };
        kernel::heartbeat(conn, assignment)?;
        let observation: String;
        let call = json!({"tool": step.tool, "args": step.args, "thought": step.thought});
        conn.execute(
            "INSERT INTO message(session,role,content,at) VALUES(?1,'assistant',?2,?3)",
            rusqlite::params![session, call.to_string(), util::now()],
        )?;
        if step.tool == "finish" {
            match tools::finish_args(&step.args) {
                Some((kind, text, question)) => {
                    kernel::report(
                        conn,
                        ticket,
                        assignment,
                        kind,
                        &text,
                        question.as_deref(),
                        &input_ids,
                    )?;
                    finished = true;
                    break;
                }
                // A report with no kind is not a report: the work is not over,
                // and the worker still has turns to answer again.
                None => {
                    observation = NO_KIND.to_string();
                }
            }
        } else if step.tool.is_empty() {
            // The answer named no tool: it is malformed, not a finish.
            observation = NO_TOOL.to_string();
        } else {
            // The ticket may have been stopped while the model was thinking.
            if kernel::ticket(conn, ticket)?.state != "open" {
                cancelled = true;
                break;
            }
            let ctx = Ctx {
                conn: &*conn,
                ticket: ticket.to_string(),
                dir: dir.clone(),
                scope: scope.clone(),
                settings: settings.clone(),
            };
            observation = match tools::run(&ctx, &step.tool, &step.args) {
                Ok(out) => out,
                Err(e) => format!("error: {}", e),
            };
        }
        let spilled = prompts::inline_or_spill(conn, &settings, &observation)?;
        conn.execute(
            "INSERT INTO message(session,role,content,at) VALUES(?1,'tool',?2,?3)",
            rusqlite::params![session, spilled, util::now()],
        )?;
        msgs.push(Msg::assistant(call.to_string()));
        msgs.push(Msg::tool(spilled));
        kernel::mark_inputs_read(conn, &input_ids)?;
        kernel::heartbeat(conn, assignment)?;
    }
    if !finished && !cancelled {
        kernel::report(
            conn,
            ticket,
            assignment,
            kernel::ReportKind::Failed,
            &format!("turn budget exhausted after {} turns; no finish", turns),
            Some("Should this continue with a bigger budget, or stop?"),
            &input_ids,
        )?;
    }
    if cancelled {
        conn.execute(
            "UPDATE assignment SET state='ended', ended_at=?2
             WHERE id=?1 AND state<>'ended'",
            rusqlite::params![assignment, util::now()],
        )?;
    }
    conn.execute(
        "UPDATE session SET turns=turns+?2 WHERE id=?1",
        rusqlite::params![session, turns as i64],
    )?;
    Ok(())
}

// ---------------------------------------------------------------- handlers

pub fn handle(conn: &mut Connection, e: &Effect, inline_launch: bool) -> R<()> {
    match e.kind.as_str() {
        "launch" => {
            let ticket = e.payload["ticket"].as_str().unwrap_or("").to_string();
            let assignment = e.payload["assignment"].as_str().unwrap_or("").to_string();
            if ticket.is_empty() || assignment.is_empty() {
                return crate::die("launch effect without ticket/assignment");
            }
            let settings = Settings::load(conn);
            // A duplicate launch for an assignment that is already being worked
            // must not run the work twice.
            if kernel::assignment_state(conn, &assignment).as_deref() == Some("running")
                && kernel::assignment_age(conn, &assignment)? < settings.stuck_secs
            {
                return Ok(());
            }
            // An assignment that was closed (the ticket was stopped, or the
            // assignment was replaced) must not be revived.
            if kernel::assignment_state(conn, &assignment).as_deref() != Some("pending") {
                return Ok(());
            }
            let running: i64 = conn.query_row(
                "SELECT COUNT(*) FROM assignment WHERE state='running'",
                [],
                |r| r.get(0),
            )?;
            if running >= settings.max_workers as i64 && !inline_launch {
                effects::defer(conn, e.id, 2)?;
                return Ok(());
            }
            if inline_launch {
                let spec = config::brain_spec(conn)?;
                run_worker(conn, &ticket, &assignment, &spec)?;
            } else {
                // Mark it running before the thread starts, so the watchdog and
                // the slot count see it.
                kernel::start_assignment(conn, &assignment)?;
                let spec = config::brain_spec(conn)?;
                let ticket2 = ticket.clone();
                let assignment2 = assignment.clone();
                std::thread::spawn(move || match store::open_default() {
                    Ok(mut c) => {
                        if let Err(err) = run_worker(&mut c, &ticket2, &assignment2, &spec) {
                            if let Err(rep) = kernel::report(
                                &mut c,
                                &ticket2,
                                &assignment2,
                                kernel::ReportKind::Failed,
                                &format!("worker crashed: {}", err),
                                None,
                                &[],
                            ) {
                                eprintln!(
                                    "rushd: worker {} crashed ({}); report failed: {}",
                                    assignment2, err, rep
                                );
                            }
                        }
                    }
                    Err(err) => eprintln!("rushd: worker could not open the store: {}", err),
                });
            }
        }
        "reply" => {
            let id = e.payload["reply"].as_str().unwrap_or("");
            if id.is_empty() {
                return Ok(());
            }
            let row: Option<(String, String, String, String, String)> = conn
                .query_row(
                    "SELECT COALESCE(ticket,''), purpose, channel, text, state FROM reply WHERE id=?1",
                    rusqlite::params![id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                        ))
                    },
                )
                .ok();
            let Some((ticket, purpose, channel, text, state)) = row else {
                return Ok(());
            };
            if state == "sent" {
                // Already delivered: a reply is sent once.
                return Ok(());
            }
            let settings = Settings::load(conn);
            let text = prompts::cap_reply(&text, settings.reply_words);
            let text = cap_bytes(&text, REPLY_CAP_BYTES);
            let line = format!(
                "{}\t{}\t{}\t{}\t{}\t{}\n",
                util::now(),
                id,
                purpose,
                channel,
                ticket,
                one_field(&text),
            );
            let path = config::home().join("outbox.log");
            // The reply id is in the line, so a crash between the write and
            // the mark cannot deliver the same reply twice.
            if !outbox_has(&path, id)? {
                use std::io::Write;
                let mut opts = std::fs::OpenOptions::new();
                opts.create(true).append(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                let mut f = opts.open(&path)?;
                crate::store::restrict(&path)?;
                f.write_all(line.as_bytes())?;
                f.flush()?;
            }
            kernel::mark_reply_sent(conn, id)?;
        }
        "assess" => {
            let eval = e.payload["eval"].as_str().unwrap_or("");
            if eval.is_empty() {
                return Ok(());
            }
            let spec = config::brain_spec(conn)?;
            let b = brain::from_spec(&spec)?;
            let prompt = prompts::assessment_prompt(conn, eval)?;
            let step = b.step(
                "You are Rushd's assessor. One JSON object.",
                &[Msg::user(prompt)],
                &[],
            )?;
            let outcome = step
                .args
                .get("outcome")
                .and_then(|v| v.as_str())
                .unwrap_or("ignore");
            let scope = step.args.get("scope").and_then(|v| v.as_str());
            let reason = step
                .args
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("assessed");
            kernel::decide(conn, eval, outcome, scope, reason)?;
        }
        "compress" => {
            let scope = e.payload["scope"].as_str().unwrap_or("global").to_string();
            compress(conn, &scope, Settings::load(conn).nap_batch)?;
        }
        "watch" => {
            // Runtime watch: the light checks only.  The startup repairs
            // would close assignments that are still running.
            watchdog_light(conn)?;
        }
        other => return crate::die(format!("unknown effect kind: {}", other)),
    }
    Ok(())
}

/// Compress up to `max` pending blocks.  The model writes the summary; the
/// kernel only asks and stores.  Without a real brain, a deterministic fallback
/// keeps the tree complete so `wake` never blocks.
pub fn compress(conn: &mut Connection, scope: &str, max: usize) -> R<usize> {
    let spec = config::brain_spec(conn)?;
    let entry_chars = Settings::load(conn).entry_chars;
    let b = brain::from_spec(&spec)?;
    let real = b.name() != "mock";
    let mut done = 0;
    for _ in 0..max {
        let Some(prompt) = memory::next_nap(conn, scope)? else {
            break;
        };
        let line = if real {
            let step = b.step(
                "You compress memories. One JSON object.",
                &[Msg::user(prompt.clone())],
                &[],
            )?;
            step.args
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        } else {
            fallback_summary(&prompt)
        };
        let line = memory::fit_entry(line.trim(), entry_chars);
        if line.is_empty() {
            break;
        }
        // The prompt names the block; take it from there so a model answer can
        // never pick a different one.
        let Some(block) = block_from_prompt(&prompt) else {
            break;
        };
        if memory::block_put(conn, scope, block.0, block.1, &line)? {
            done += 1;
        } else {
            break;
        }
    }
    Ok(done)
}

fn block_from_prompt(prompt: &str) -> Option<(i64, i64)> {
    let line = prompt.lines().next()?;
    let start = line.find('#')?;
    let rest = &line[start + 1..];
    let end = rest.find(' ')?;
    memory::parse_block(&rest[..end]).ok()
}

fn fallback_summary(prompt: &str) -> String {
    // Deterministic stand-in: the first informative line of the block.  Real
    // summaries need a real brain; this keeps the invariant (a complete tree)
    // without pretending to be one.
    let mut parts: Vec<String> = Vec::new();
    for line in prompt.lines().skip(1) {
        let line = line.trim();
        if line.starts_with('#') {
            parts.push(line.to_string());
        }
        if parts.join(" | ").len() > 200 {
            break;
        }
    }
    util::clip(&parts.join(" | "), 240)
}

// ---------------------------------------------------------------- passes

/// Run the due effects once, oldest first.  Effects can create effects (a
/// worker report queues a reply, a note queues a compression), so the drain
/// repeats until the queue stops producing work.  Returns how many ran.
pub fn drain(conn: &mut Connection, max: usize, inline_launch: bool) -> R<usize> {
    let mut ran = 0;
    for _ in 0..16 {
        let due = effects::due(conn, max)?;
        if due.is_empty() {
            break;
        }
        for e in due {
            // Another drainer may have taken this row between the read and
            // the claim; only the winner executes it.
            if !effects::claim(conn, e.id)? {
                continue;
            }
            match handle(conn, &e, inline_launch) {
                Ok(()) => {
                    if effects::complete(conn, e.id)? {
                        // The fault that wrote this row is over: the effect works
                        // now, so the row must not hold the release gate red.
                        store::clear_problem(conn, "effect", &format!("{}:{}", e.kind, e.key))?;
                        ran += 1;
                    }
                }
                Err(err) => {
                    let transient = is_transient(&err);
                    effects::fail(conn, e.id, &err.to_string(), transient)?;
                    if !transient {
                        // One row per distinct fault: an effect that keeps
                        // failing must not fill the table once per pass.
                        store::problem_once(
                            conn,
                            "effect",
                            &format!("{}:{}", e.kind, e.key),
                            &err.to_string(),
                        )?;
                    }
                }
            }
        }
    }
    Ok(ran)
}

fn is_transient(err: &crate::Error) -> bool {
    match err {
        crate::Error::Db(e) => matches!(
            e.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ),
        crate::Error::Io(e) => matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::WouldBlock
                | std::io::ErrorKind::Interrupted
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
        ),
        _ => {
            let s = err.to_string().to_lowercase();
            // The provider adapter has already retried its 429/5xx answers.
            // Only those answers, and a dropped status, ask for another pass;
            // a missing binary or a bad configuration is permanent.
            s.starts_with("brain http: the provider answered 429")
                || s.starts_with("brain http: the provider answered 5")
                || s.starts_with("brain http: the provider sent no status")
        }
    }
}

/// How many bytes one reply line may carry.
pub const REPLY_CAP_BYTES: usize = 8_000;

/// Keep one field on one line: a tab would break the outbox format.
fn one_field(text: &str) -> String {
    text.replace(['\t', '\r', '\n'], " ")
}

/// Cap a reply by bytes, not only by words.
fn cap_bytes(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_string();
    }
    let mut cut = cap;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &text[..cut])
}

/// Has this reply already been written to the outbox?
fn outbox_has(path: &std::path::Path, id: &str) -> R<bool> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(false);
    };
    Ok(text.lines().any(|l| l.split('\t').nth(1) == Some(id)))
}

/// One pass: start queued evals, run due effects, then a light watchdog.
pub fn pass(conn: &mut Connection, inline_launch: bool) -> R<(usize, usize)> {
    // The watch comes first: it is cheap, and a slow effect (a compression
    // that asks the provider) must not delay the report of a worker that went
    // quiet.  The operator hears about a stuck worker in one pass, not after
    // the next provider call.
    watchdog_light(conn)?;
    let started = kernel::evaluate_due(conn)?;
    let ran = drain(conn, 16, inline_launch)?;
    Ok((started, ran))
}

pub fn serve(conn: &mut Connection) -> R<()> {
    watchdog_startup(conn)?;
    let _token = crate::server::ensure_token()?;
    eprintln!(
        "rushd: token in {} (header `x-rushd-token`)",
        crate::server::token_path().display()
    );
    loop {
        let settings = Settings::load(conn);
        if let Err(e) = pass_and_record(conn) {
            eprintln!("rushd: pass: {e}");
        }
        std::thread::sleep(Duration::from_secs(settings.pass_secs));
    }
}

/// Run one pass and record its outcome.
///
/// Every daemon records the outcome the same way, so a failed pass cannot be
/// dropped by one of them: the fault row is what the release gate sees.
pub(crate) fn pass_and_record(conn: &mut Connection) -> R<()> {
    let outcome = pass(conn, false);
    record_pass(conn, outcome)
}

/// Record the outcome of a pass.
///
/// A failed pass writes one row per distinct fault, so a pass that keeps
/// failing does not fill the table once per pass.  A pass that works clears
/// the rows it wrote: a fault that is over must not hold the release gate
/// red, and a fault that comes back writes a fresh row.
fn record_pass(conn: &mut Connection, outcome: R<(usize, usize)>) -> R<()> {
    match outcome {
        Ok(_) => store::clear_problems(conn, "pass")?,
        Err(e) => store::problem_once(conn, "pass", "runtime", &e.to_string())?,
    }
    Ok(())
}

// ---------------------------------------------------------------- watchdog

/// Claim the store for this process.  A second live instance must not
/// requeue the first instance's running effects: that would run the work
/// twice.
pub fn claim_instance(conn: &mut Connection) -> R<bool> {
    // Read, liveness check and write are one immediate transaction: two
    // daemons starting after a crash must not both see the old dead pid and
    // both claim the store.
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let holder: Option<i64> = store::kv_get_i64_strict(&tx, "instance.pid")?;
    let me = std::process::id() as i64;
    if let Some(pid) = holder {
        if pid <= 0 {
            // The row is an integer, so the strict read cannot tell it is
            // wrong; the value can.  A pid that cannot be a process id is a
            // corrupt row: overwriting it would make the corruption disappear
            // and let a second instance claim the store.
            return Err(crate::Error::Msg(format!(
                "instance.pid holds {pid}, which is not a process id: the row is corrupt; make \
                 sure no other instance is running, then delete the row"
            )));
        }
        if pid != me && util::pid_alive(pid) {
            return Ok(false);
        }
    }
    store::kv_set(&tx, "instance.pid", &json!(me))?;
    tx.commit()?;
    Ok(true)
}

/// Startup repairs: nothing that was running when the host died is silently
/// lost.
///
/// This runs at process start only.  When another live instance holds the
/// store, the repairs are skipped: its work is not dead.
pub fn watchdog_startup(conn: &mut Connection) -> R<Vec<String>> {
    let mut actions = Vec::new();
    if !claim_instance(conn)? {
        // One store, one writer.  A daemon that cannot claim the store must
        // not run passes beside the instance that owns it: two writers on one
        // store run the work twice.
        return Err(crate::Error::Msg(
            "another instance holds the store; this daemon refuses to start: one store, one writer"
                .to_string(),
        ));
    }
    let n = effects::requeue_running(conn)?;
    if n > 0 {
        actions.push(format!("requeued {} interrupted effects", n));
    }
    let running = kernel::running_assignments(conn)?;
    for (assignment, ticket, _pid, _) in running {
        // The host died while this assignment ran: the work is interrupted,
        // not finished.  Give an open ticket a fresh assignment and queue it.
        conn.execute(
            "UPDATE assignment SET state='ended', ended_at=?2 WHERE id=?1",
            rusqlite::params![assignment, util::now()],
        )?;
        let open: Option<String> = {
            use rusqlite::OptionalExtension;
            conn.query_row(
                "SELECT state FROM ticket WHERE id=?1",
                rusqlite::params![&ticket],
                |r| r.get(0),
            )
            .optional()?
        };
        if open.as_deref() == Some("open") {
            kernel::ensure_assignment(conn, &ticket)?;
            actions.push(format!(
                "resumed assignment for {}",
                kernel::short_ticket(&ticket)
            ));
        } else {
            actions.push(format!(
                "closed interrupted assignment for {} ticket {}",
                open.as_deref().unwrap_or("missing"),
                kernel::short_ticket(&ticket)
            ));
        }
    }
    // The store must not grow without bound: old tool output and transcripts
    // are working memory, not the permanent log.
    let (blobs, messages) = store::retention(conn, Settings::load(conn).retention_days)?;
    if blobs + messages > 0 {
        actions.push(format!(
            "retention dropped {} blobs and {} old messages",
            blobs, messages
        ));
    }
    for a in &actions {
        store::emit(conn, "watchdog.repair", None, json!({"action": a}))?;
    }
    Ok(actions)
}

/// Every pass: cheap checks only.  The expensive triage is `rushd doctor`.
pub fn watchdog_light(conn: &mut Connection) -> R<()> {
    let settings = Settings::load(conn);
    // A running assignment that has gone quiet for too long is not making
    // progress.  The heartbeat (the assignment's `started_at`, refreshed each
    // turn) is the liveness signal: a worker thread shares the process id.
    for (assignment, ticket, _pid, _started) in kernel::running_assignments(conn)? {
        let age = kernel::assignment_age(conn, &assignment)?;
        if age > settings.stuck_secs {
            let why = format!("no sign of life for {}s", age);
            kernel::report(
                conn,
                &ticket,
                &assignment,
                kernel::ReportKind::Failed,
                &format!("watchdog: {} ({})", why, assignment),
                Some("Should this be retried?"),
                &[],
            )?;
            // One row per ticket: a ticket that stalls again refreshes the
            // row it already has, so the table cannot grow at the incident
            // rate and the open-problem count measures the faults, not the
            // clock.
            store::problem_once(conn, "stuck", &ticket, &why)?;
            store::emit(conn, "watchdog.repair", Some(&ticket), json!({"why": why}))?;
        }
    }
    // A fault that is over must not hold the release gate red.  The
    // watchdog's own report ends the assignment it flagged, so "no running
    // assignment" is not proof that the fault is over: the ticket is still
    // waiting for the person.  The fault is over when the ticket ended, or
    // when a new worker shows a sign of life.
    let progressing: Vec<String> = kernel::running_assignments(conn)?
        .into_iter()
        .filter_map(|(assignment, ticket, _pid, _started)| {
            let age = kernel::assignment_age(conn, &assignment).ok()?;
            (age <= settings.stuck_secs).then_some(ticket)
        })
        .collect();
    for (code, reference, _text, _at) in store::problems(conn)? {
        if code != "stuck" {
            continue;
        }
        // A new worker that shows a sign of life: the fault is over.
        if progressing.contains(&reference) {
            store::clear_problem(conn, "stuck", &reference)?;
            continue;
        }
        // The ticket is still open: nobody has answered it yet, so the fault
        // stands and the gate stays red.
        let open: Option<String> = conn
            .query_row(
                "SELECT state FROM ticket WHERE id=?1",
                rusqlite::params![&reference],
                |r| r.get(0),
            )
            .ok();
        if open.as_deref() == Some("open") {
            continue;
        }
        store::clear_problem(conn, "stuck", &reference)?;
    }
    // Compression backlog: keep the tree from falling behind the log.
    let scopes: Vec<String> = {
        let mut st = conn.prepare("SELECT DISTINCT scope FROM memory")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for scope in scopes {
        let t = memory::len(conn, &scope)?;
        let pending = memory::pending_count(conn, &scope, t)?;
        if pending > 0 {
            let live: i64 = conn.query_row(
                "SELECT COUNT(*) FROM effect
                 WHERE kind='compress' AND key=?1 AND state IN ('due','running')",
                rusqlite::params![&scope],
                |r| r.get(0),
            )?;
            if live == 0 {
                effects::enqueue(conn, "compress", &scope, json!({"scope": scope}), 0)?;
            }
        }
    }
    // Retention runs once a day: the store must not grow without bound, but
    // the check itself must not cost a write on every pass.
    //
    // The stamp says when retention last ran.  An unreadable stamp does not
    // mean "retention is off": it means "we do not know", so retention runs
    // now and the stamp is rewritten.  The event records the repair.
    //
    // The stamp is rewritten first: if the work below fails, the next pass
    // must not repeat the repair for ever.
    // strict-read: handled: the stamp is repaired below; the error is not retried
    let (last, force) = match store::kv_get_i64_strict(conn, "retention.last") {
        Ok(v) => (v.unwrap_or(0), false),
        Err(e) => {
            // The stamp and its record are one transaction: a crash between
            // them must not leave the repair without a record.
            let why = e.to_string();
            store::with_tx(conn, |tx| {
                store::kv_set(tx, "retention.last", &json!(util::unix_now()))?;
                store::emit(tx, "watchdog.retention.repaired", None, json!({"why": why}))?;
                Ok(())
            })?;
            (0, true)
        }
    };
    let due = force
        || match util::unix_now().checked_sub(last) {
            Some(delta) => !(0..=86_400).contains(&delta),
            None => true,
        };
    if due {
        let (blobs, messages) = store::retention(conn, settings.retention_days)?;
        store::kv_set(conn, "retention.last", &json!(util::unix_now()))?;
        if blobs + messages > 0 {
            store::emit(
                conn,
                "watchdog.retention",
                None,
                json!({"blobs": blobs, "messages": messages}),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        conn
    }

    /// The rows a query counts, in one line: an assertion reads as one line.
    fn rows(conn: &Connection, sql: &str) -> i64 {
        crate::store::count(conn, sql).unwrap()
    }

    #[test]
    fn a_recovered_pass_clears_its_fault_row() {
        // A fault that is over must not hold the release gate red, and a
        // fault that comes back must write a fresh row.
        let mut conn = mem();
        record_pass(
            &mut conn,
            Err(crate::Error::Msg("the disk is full".to_string())),
        )
        .unwrap();
        let open = rows(&conn, "SELECT COUNT(*) FROM problem WHERE cleared=0");
        assert_eq!(open, 1, "the failed pass leaves the fault open");
        record_pass(
            &mut conn,
            Err(crate::Error::Msg("the disk is full".to_string())),
        )
        .unwrap();
        let total = rows(&conn, "SELECT COUNT(*) FROM problem");
        assert_eq!(total, 1, "the same fault is one row");
        record_pass(&mut conn, Ok((0, 0))).unwrap();
        let open = rows(&conn, "SELECT COUNT(*) FROM problem WHERE cleared=0");
        assert_eq!(open, 0, "a pass that works clears the fault");
        record_pass(
            &mut conn,
            Err(crate::Error::Msg("the disk is full".to_string())),
        )
        .unwrap();
        let open = rows(&conn, "SELECT COUNT(*) FROM problem WHERE cleared=0");
        assert_eq!(open, 1, "the fault that comes back is open again");
    }

    #[test]
    fn a_stuck_fault_is_cleared_when_the_assignment_is_gone() {
        // A fault that is over must not hold the release gate red: an
        // assignment that is no longer running cannot be stuck, so its row is
        // cleared.
        let mut conn = mem();
        store::problem_once(&mut conn, "stuck", "ticket-a", "no sign of life").unwrap();
        watchdog_light(&mut conn).unwrap();
        let open = rows(&conn, "SELECT COUNT(*) FROM problem WHERE cleared=0");
        assert_eq!(open, 0, "the fault is over");
    }

    /// A ticket and a worker that went quiet: the assignment is old, the
    /// ticket is still open, and nobody has answered it.
    fn a_quiet_worker(conn: &Connection) {
        conn.execute(
            "INSERT INTO ticket(id,title,state,stage,mandate,origin,thread,scope,created_at)
             VALUES('tkt_quiet','the work','open','working','do it','trg_1','cli:main',
                    'project:e2e','2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO assignment(id,ticket,state,pid,started_at)
             VALUES('asg_quiet','tkt_quiet','running',1,?1)",
            rusqlite::params![crate::util::iso(crate::util::unix_now() - 2_000)],
        )
        .unwrap();
    }

    #[test]
    fn transient_errors_are_classified_narrowly() {
        assert!(is_transient(&crate::Error::Msg(
            "brain http: the provider answered 503: busy".into()
        )));
        assert!(is_transient(&crate::Error::Msg(
            "brain http: the provider answered 429: wait".into()
        )));
        assert!(!is_transient(&crate::Error::Msg(
            "brain `missing` not runnable: no such file".into()
        )));
        assert!(!is_transient(&crate::Error::Msg(
            "file has 500 bytes and a bad connection string".into()
        )));
    }

    #[test]
    fn a_malformed_report_is_an_observation_and_the_worker_continues() {
        // The model answered a report with no kind.  The kernel must not
        // read that as "waiting": the work is not over, and the worker has
        // turns left to answer again.
        let _lock = crate::evals::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var("RUSHD_MOCK_STEPS").ok();
        std::env::set_var(
            "RUSHD_MOCK_STEPS",
            r#"[{"tool":"finish","args":{"text":"no kind here"}},{"tool":"finish","args":{"kind":"ready","text":"did it"}}]"#,
        );
        let dir = std::env::temp_dir().join(format!("rushd-bad-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut conn = mem();
        conn.execute(
            "INSERT INTO ticket(id,title,state,stage,mandate,origin,thread,scope,dir,created_at)
             VALUES('tkt_bad','the work','open','working','do it','trg_1','cli:main',
                    'project:e2e',?1,'2026-01-01T00:00:00Z')",
            rusqlite::params![dir.to_string_lossy()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO assignment(id,ticket,state,pid,started_at)
             VALUES('asg_bad','tkt_bad','pending',NULL,NULL)",
            [],
        )
        .unwrap();
        let result = run_worker(&mut conn, "tkt_bad", "asg_bad", "mock");
        match &prev {
            Some(v) => std::env::set_var("RUSHD_MOCK_STEPS", v),
            None => std::env::remove_var("RUSHD_MOCK_STEPS"),
        }
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();

        let kinds: Vec<String> = conn
            .prepare("SELECT kind FROM report WHERE ticket='tkt_bad'")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            kinds,
            vec!["ready".to_string()],
            "the malformed answer must not become a report; the worker answers again"
        );
        let said: String = conn
            .query_row(
                "SELECT COALESCE(GROUP_CONCAT(content,' '),'') FROM message WHERE role='tool'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            said.contains("kind"),
            "the worker must be told what was wrong: {}",
            said
        );
    }

    #[test]
    fn a_stuck_fault_survives_the_watchdogs_own_report() {
        // The watchdog reports the quiet worker and ends its assignment.  The
        // fault must stay: the ticket is still open and the person has not
        // answered it, so the operator must keep seeing the fault.
        let mut conn = mem();
        a_quiet_worker(&conn);
        watchdog_light(&mut conn).unwrap();
        let open = rows(
            &conn,
            "SELECT COUNT(*) FROM problem WHERE cleared=0 AND code='stuck'",
        );
        assert_eq!(open, 1, "the fault must stand until the person answers");
        // The next pass must not clear it either.
        watchdog_light(&mut conn).unwrap();
        let open = rows(
            &conn,
            "SELECT COUNT(*) FROM problem WHERE cleared=0 AND code='stuck'",
        );
        assert_eq!(open, 1, "the fault must stand across passes");
    }

    #[test]
    fn a_new_worker_clears_the_stuck_fault() {
        // The person answered and a new worker took over: the fault is over.
        let mut conn = mem();
        a_quiet_worker(&conn);
        watchdog_light(&mut conn).unwrap();
        assert_eq!(
            rows(
                &conn,
                "SELECT COUNT(*) FROM problem WHERE cleared=0 AND code='stuck'"
            ),
            1,
            "the fault is written"
        );
        conn.execute(
            "INSERT INTO assignment(id,ticket,state,pid,started_at)
             VALUES('asg_new','tkt_quiet','running',1,?1)",
            rusqlite::params![crate::util::now()],
        )
        .unwrap();
        watchdog_light(&mut conn).unwrap();
        let open = rows(
            &conn,
            "SELECT COUNT(*) FROM problem WHERE cleared=0 AND code='stuck'",
        );
        assert_eq!(
            open, 0,
            "a worker that shows a sign of life clears the fault"
        );
    }

    #[test]
    fn an_ended_ticket_clears_the_stuck_fault() {
        // The ticket ended: nobody waits for it any more.
        let mut conn = mem();
        a_quiet_worker(&conn);
        watchdog_light(&mut conn).unwrap();
        conn.execute(
            "UPDATE ticket SET state='ended', outcome='stopped' WHERE id='tkt_quiet'",
            [],
        )
        .unwrap();
        watchdog_light(&mut conn).unwrap();
        let open = rows(
            &conn,
            "SELECT COUNT(*) FROM problem WHERE cleared=0 AND code='stuck'",
        );
        assert_eq!(open, 0, "an ended ticket cannot be stuck");
    }

    #[test]
    fn a_pid_that_cannot_be_a_process_id_stops_the_claim() {
        // The row is an integer, so the strict read succeeds, but the value
        // cannot be a process id: the row is corrupt.  Overwriting it would
        // make the corruption disappear and let a second instance claim the
        // store, so the claim fails and names the key.
        let mut conn = mem();
        store::kv_set(&conn, "instance.pid", &json!(-1)).unwrap();
        let err = claim_instance(&mut conn).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("instance.pid"),
            "the error must name the key: {msg}"
        );
    }

    #[test]
    fn a_second_instance_refuses_to_start() {
        // One store, one writer: a daemon that cannot claim the store must
        // not run passes beside the instance that owns it.
        let mut conn = mem();
        let mut holder = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("a live process to hold the store");
        store::kv_set(&conn, "instance.pid", &json!(holder.id() as i64)).unwrap();
        let err = watchdog_startup(&mut conn).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("another instance"),
            "the error must say why: {msg}"
        );
        let _ = holder.kill();
        let _ = holder.wait();
    }

    #[test]
    fn a_malformed_instance_pid_stops_the_claim_instead_of_ignoring_it() {
        // Ignoring a broken pid could let a second instance requeue the first
        // instance's running effects: the work would run twice.
        let mut conn = mem();
        store::kv_set(&conn, "instance.pid", &json!("not-a-number")).unwrap();
        let err = claim_instance(&mut conn).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("instance.pid"),
            "the error must name the key: {msg}"
        );
    }

    #[test]
    fn a_malformed_retention_stamp_runs_retention_instead_of_wedging_the_watchdog() {
        // The stamp says when retention last ran.  An unreadable stamp does
        // not mean "retention is off": it means "we do not know", so retention
        // runs now and the stamp is rewritten.
        let mut conn = mem();
        let old = crate::util::iso(crate::util::unix_now() - 400 * 86_400);
        conn.execute(
            "INSERT INTO message(session,role,content,at) VALUES('s','user','x',?1)",
            rusqlite::params![old],
        )
        .unwrap();
        store::kv_set(&conn, "retention.last", &json!("not-a-number")).unwrap();
        watchdog_light(&mut conn).unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM message", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0, "retention must run when the stamp is unreadable");
        let stamp = store::kv_get_i64_strict(&conn, "retention.last").unwrap();
        assert!(
            stamp.unwrap_or(0) > 0,
            "the stamp must be rewritten with a valid value"
        );
    }

    #[test]
    fn a_malformed_retention_stamp_records_the_repair() {
        // The repair must be visible: the event names what was repaired and
        // why.  Without it the row is fixed silently and the operator never
        // learns that the store was damaged.
        let mut conn = mem();
        store::kv_set(&conn, "retention.last", &json!("not-a-number")).unwrap();
        watchdog_light(&mut conn).unwrap();
        let events: Vec<String> = conn
            .prepare("SELECT data FROM event WHERE kind='watchdog.retention.repaired'")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            events.len(),
            1,
            "the repair must be recorded exactly once: {events:?}"
        );
        assert!(
            events[0].contains("retention.last"),
            "the event must name the key: {}",
            events[0]
        );
    }

    #[test]
    fn a_malformed_retention_stamp_is_repaired_once() {
        // The repair must not repeat every pass: a stamp that stays broken
        // would write an event and a problem row for ever.
        let mut conn = mem();
        store::kv_set(&conn, "retention.last", &json!("not-a-number")).unwrap();
        watchdog_light(&mut conn).unwrap();
        watchdog_light(&mut conn).unwrap();
        let events: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM event WHERE kind='watchdog.retention.repaired'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(events, 1, "the repair must not repeat every pass");
    }
}

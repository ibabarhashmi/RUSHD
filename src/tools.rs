//! The worker's tool set. Small, explicit, and safe about the ticket directory.

use crate::brain::ToolSpec;
use crate::config::Settings;
use crate::store::R;
use crate::util;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How many bytes one `read` may pull into memory.
pub const READ_CAP_BYTES: u64 = 512 * 1024;
/// How many bytes one `write` may put on disk.
pub const WRITE_CAP_BYTES: usize = 1_000_000;

/// Replace the first occurrence of `old` with `new` in the file at `path`.
/// Streams the file so a large file never sits in memory.
fn edit_file(path: &Path, old: &str, new: &str) -> R<()> {
    use std::io::{BufReader, BufWriter, Read, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    if old.is_empty() {
        return crate::die("edit: `old` must not be empty");
    }
    let src = std::fs::File::open(path)
        .map_err(|e| crate::Error::Msg(format!("edit {}: {}", path.display(), e)))?;
    let perms = src
        .metadata()
        .map_err(|e| crate::Error::Msg(format!("edit {}: {}", path.display(), e)))?
        .permissions();
    let mut reader = BufReader::new(src);
    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "edit.tmp".into());
    tmp_name.push(format!(
        ".tmp.{}.{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp_path = path.with_file_name(tmp_name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let dst = opts
        .open(&tmp_path)
        .map_err(|e| crate::Error::Msg(format!("edit temp {}: {}", tmp_path.display(), e)))?;
    let mut writer = BufWriter::new(dst);
    let old_bytes = old.as_bytes();
    let mut window: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    let mut found = false;
    let result: R<()> = (|| {
        loop {
            let n = reader.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            if found {
                writer.write_all(&chunk[..n])?;
                continue;
            }
            window.extend_from_slice(&chunk[..n]);
            if let Some(pos) = window.windows(old_bytes.len()).position(|w| w == old_bytes) {
                writer.write_all(&window[..pos])?;
                writer.write_all(new.as_bytes())?;
                writer.write_all(&window[pos + old_bytes.len()..])?;
                window.clear();
                found = true;
            } else {
                // Keep only the bytes that could start a match across chunks.
                let keep = old_bytes.len().saturating_sub(1);
                if window.len() > keep {
                    let flush = window.len() - keep;
                    writer.write_all(&window[..flush])?;
                    window.drain(..flush);
                }
            }
        }
        if !found {
            return crate::die(format!(
                "edit: `{}` not found in {}",
                util::clip(old, 80),
                path.display()
            ));
        }
        writer.write_all(&window)?;
        writer.flush()?;
        Ok(())
    })();
    if let Err(e) = result {
        drop(writer);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    drop(writer);
    if let Err(e) = std::fs::set_permissions(&tmp_path, perms) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e.into());
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e.into());
    }
    Ok(())
}

pub struct Ctx<'a> {
    pub conn: &'a rusqlite::Connection,
    pub ticket: String,
    pub dir: PathBuf,
    pub scope: String,
    pub settings: Settings,
}

pub fn specs() -> Vec<ToolSpec> {
    let t = |name: &str, desc: &str, args: &str| ToolSpec {
        name: name.into(),
        desc: desc.into(),
        args: args.into(),
    };
    vec![
        t(
            "bash",
            "run a shell command in the ticket directory",
            r#"{"cmd":"string","timeout_secs":120}"#,
        ),
        t(
            "read",
            "read a text file",
            r#"{"path":"string","offset":0,"limit":2000}"#,
        ),
        t(
            "write",
            "create or overwrite a text file",
            r#"{"path":"string","content":"string"}"#,
        ),
        t(
            "edit",
            "replace one exact string in a file",
            r#"{"path":"string","old":"string","new":"string"}"#,
        ),
        t(
            "glob",
            "list files matching a glob",
            r#"{"pattern":"**/*.rs"}"#,
        ),
        t(
            "grep",
            "search file contents",
            r#"{"pattern":"string","path":"."}"#,
        ),
        t("http", "fetch a URL with GET", r#"{"url":"string"}"#),
        t(
            "note",
            "record one memory line for this ticket",
            r#"{"text":"string"}"#,
        ),
        t(
            "recall",
            "search this ticket's memories",
            r#"{"pattern":"string"}"#,
        ),
        t(
            "blob",
            "read spilled tool output by ref",
            r#"{"ref":"string"}"#,
        ),
        t(
            "finish",
            "end the turn with a report",
            r#"{"kind":"ready|blocked|failed|dropped|waiting|progress","text":"string","question":"string|null"}"#,
        ),
    ]
}

pub fn run(ctx: &Ctx, tool: &str, args: &Value) -> R<String> {
    match tool {
        "bash" => {
            if !ctx.settings.allow_bash {
                return crate::die("bash is disabled by the operator (ALLOW_BASH=false)");
            }
            let cmd = str_arg(args, "cmd")?;
            // The model may ask for less time, never for more.
            let asked = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(ctx.settings.shell_timeout);
            let timeout = asked.min(ctx.settings.shell_timeout);
            ctx.conn.execute(
                "INSERT INTO event(at,kind,ref,data) VALUES(?1,'tool.bash',?2,?3)",
                rusqlite::params![
                    crate::util::now(),
                    ctx.ticket,
                    serde_json::json!({"cmd": crate::util::clip(&cmd, 2000), "timeout_secs": timeout})
                    .to_string()
                ],
            )?;
            let (code, out) = shell(&cmd, &ctx.dir, timeout)?;
            Ok(format!("exit {}\n{}", code, util::clip(&out, 40_000)))
        }
        "read" => {
            let path = safe_path(&ctx.dir, &str_arg(args, "path")?)?;
            let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(2000) as usize;
            // Read at most a window of bytes, not the whole file.
            let file = std::fs::File::open(&path)
                .map_err(|e| crate::Error::Msg(format!("read {}: {}", path.display(), e)))?;
            let mut text = Vec::new();
            {
                use std::io::Read;
                let mut limited = file.take(READ_CAP_BYTES);
                limited.read_to_end(&mut text)?;
            }
            // The cap can split a multibyte character: show the bytes we kept
            // instead of failing the whole read as invalid UTF-8.
            let text = String::from_utf8_lossy(&text);
            let lines: Vec<&str> = text.lines().skip(offset).take(limit).collect();
            Ok(format!(
                "{} ({} lines)\n{}",
                path.display(),
                lines.len(),
                lines.join("\n")
            ))
        }
        "write" => {
            let path = safe_path(&ctx.dir, &str_arg(args, "path")?)?;
            let content = str_arg(args, "content")?;
            if content.len() > WRITE_CAP_BYTES {
                return crate::die(format!(
                    "write: {} bytes is over the {} byte cap",
                    content.len(),
                    WRITE_CAP_BYTES
                ));
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, &content)?;
            Ok(format!(
                "wrote {} bytes to {}",
                content.len(),
                path.display()
            ))
        }
        "edit" => {
            let path = safe_path(&ctx.dir, &str_arg(args, "path")?)?;
            let old = str_arg(args, "old")?;
            let new = str_arg(args, "new")?;
            edit_file(&path, &old, &new)?;
            Ok(format!("edited {}", path.display()))
        }
        "glob" => {
            let pattern = str_arg(args, "pattern")?;
            let mut hits = Vec::new();
            walk(&ctx.dir, &ctx.dir, 0, &mut |rel| {
                let name = rel
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let rel_s = rel.to_string_lossy().replace('\\', "/");
                if util::glob_match(&pattern, &rel_s)
                    || (!pattern.contains('/') && util::glob_match(&pattern, &name))
                {
                    hits.push(rel_s);
                }
            });
            hits.sort();
            hits.truncate(400);
            Ok(if hits.is_empty() {
                "no files".into()
            } else {
                hits.join("\n")
            })
        }
        "grep" => {
            let pattern = str_arg(args, "pattern")?;
            let base = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            let root = safe_path(&ctx.dir, base)?;
            let mut out = Vec::new();
            let start = if root.is_dir() {
                root.clone()
            } else {
                root.parent().unwrap_or(&ctx.dir).to_path_buf()
            };
            let dir = ctx.dir.clone();
            let mut check = |p: &Path| {
                if out.len() >= 200 {
                    return;
                }
                let Ok(meta) = std::fs::metadata(p) else {
                    return;
                };
                if meta.len() > 2_000_000 {
                    return;
                }
                if let Ok(text) = std::fs::read_to_string(p) {
                    for (i, line) in text.lines().enumerate() {
                        if util::loose_match(&pattern, line) {
                            out.push(format!(
                                "{}:{}: {}",
                                p.strip_prefix(&dir).unwrap_or(p).display(),
                                i + 1,
                                util::clip(line.trim(), 300)
                            ));
                            if out.len() >= 200 {
                                return;
                            }
                        }
                    }
                }
            };
            if root.is_file() {
                check(&root);
            } else {
                let base = start.clone();
                walk(&start, &start, 0, &mut |rel| check(&base.join(rel)));
            }
            Ok(if out.is_empty() {
                "no match".into()
            } else {
                out.join("\n")
            })
        }
        "http" => {
            let url = str_arg(args, "url")?;
            let pin = crate::egress::check_and_pin(&url, &ctx.settings)?;
            let mut cmd = Command::new("curl");
            for p in crate::config::PROVIDERS {
                cmd.env_remove(p.key_env);
            }
            for name in [
                "RUSHD_TOKEN",
                "RUSHD_BRAIN_CMD",
                "CURL_HOME",
                "http_proxy",
                "https_proxy",
                "all_proxy",
                "no_proxy",
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "NO_PROXY",
            ] {
                cmd.env_remove(name);
            }
            cmd.args([
                "-q",
                "-sS",
                "--proto",
                "=http,https",
                "--proto-redir",
                "=http,https",
                "--max-redirs",
                "0",
                "--max-filesize",
                "5242880",
                "--connect-timeout",
                "5",
                "--max-time",
                "30",
            ]);
            if let Some(pin) = &pin {
                cmd.args(["--resolve", pin]);
            }
            let out = cmd.arg(&url).output()?;
            if !out.status.success() {
                return crate::die(format!(
                    "http failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            Ok(util::clip(&String::from_utf8_lossy(&out.stdout), 40_000))
        }
        "note" => {
            let text = str_arg(args, "text")?;
            let scope = format!("ticket:{}", ctx.ticket);
            // Through the kernel, so the note also queues the compression.
            crate::kernel::note(ctx.conn, &scope, &text)?;
            Ok(format!("noted in {}", scope))
        }
        "recall" => {
            let pattern = str_arg(args, "pattern")?;
            let a =
                crate::memory::recall(ctx.conn, &format!("ticket:{}", ctx.ticket), &pattern, 6000)?;
            let b = crate::memory::recall(ctx.conn, &ctx.scope, &pattern, 6000)?;
            Ok(format!("ticket:\n{}\n\nscope {}:\n{}", a, ctx.scope, b))
        }
        "blob" => crate::prompts::blob_get(ctx.conn, &str_arg(args, "ref")?),
        other => crate::die(format!("unknown tool: {}", other)),
    }
}

fn str_arg(args: &Value, name: &str) -> R<String> {
    args.get(name)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| crate::Error::Msg(format!("missing argument `{}`", name)))
}

/// Resolve inside the ticket directory; refuse anything that escapes it.
///
/// The check resolves symlinks: the deepest existing ancestor of the candidate
/// is canonicalised and must still live under the canonical root, and the
/// final component may not be a symlink.  A lexical check alone would let a
/// link inside the ticket point anywhere on the disk.
pub fn safe_path(root: &Path, rel: &str) -> R<PathBuf> {
    if root.as_os_str().is_empty() {
        return crate::die("the ticket directory is empty");
    }
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let candidate = if Path::new(rel).is_absolute() {
        PathBuf::from(rel)
    } else {
        root.join(rel)
    };
    // Normalise the lexical path first: no `..` may survive.
    let mut clean = PathBuf::new();
    for c in candidate.components() {
        match c {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other.as_os_str()),
        }
    }
    if !clean.starts_with(&root) {
        return crate::die(format!("path escapes the ticket directory: {}", rel));
    }
    // The final component may not be a symlink.
    if let Ok(meta) = std::fs::symlink_metadata(&clean) {
        if meta.file_type().is_symlink() {
            return crate::die(format!("symlinked path refused: {}", rel));
        }
    }
    // The deepest existing ancestor must resolve inside the root.
    let mut probe = clean.clone();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let real = std::fs::canonicalize(&probe)
        .map_err(|e| crate::Error::Msg(format!("path not found: {} ({})", rel, e)))?;
    if !real.starts_with(&root) {
        return crate::die(format!("path escapes the ticket directory: {}", rel));
    }
    Ok(clean)
}

fn walk(root: &Path, base: &Path, depth: usize, f: &mut impl FnMut(&Path)) {
    if depth > 12 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<std::fs::DirEntry> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".git" || name == "target" || name == "node_modules" || name == ".rushd" {
            continue;
        }
        // `file_type` does not follow symlinks: a link inside the ticket must
        // not lead the walker out of it.
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            walk(&path, base, depth + 1, f);
        } else if let Ok(rel) = path.strip_prefix(base) {
            f(rel);
        }
    }
}

use std::sync::atomic::{AtomicU64, Ordering};

static SHELL_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The name of one shell run's scratch directory.
///
/// It must be unique per run: two runs in the same second share a name, and
/// the second one then reads and truncates the first one's output files.
fn shell_dir_name(now_secs: u64, thread_name_len: Option<u64>) -> String {
    let counter = SHELL_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(
        "rushd-{}-{}-{}",
        std::process::id(),
        now_secs * 1000 + thread_name_len.unwrap_or(0),
        counter
    )
}

/// Run a command with a hard timeout.  Output goes through temp files so a
/// chatty child cannot deadlock on a pipe.
///
/// The timeout is the operator's, not the model's: a worker may ask for less,
/// never for more.  The child runs in its own process group, so a timeout
/// kills the whole tree, and the output file is capped.
pub fn shell(cmd: &str, cwd: &Path, timeout_secs: u64) -> R<(i32, String)> {
    use std::os::unix::process::CommandExt;
    let unique = shell_dir_name(
        util::unix_now() as u64,
        std::thread::current().name().map(|n| n.len() as u64),
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir)?;
    crate::store::restrict(&dir)?;
    let out_path = dir.join("out");
    let err_path = dir.join("err");
    let out = std::fs::File::create(&out_path)?;
    let err = std::fs::File::create(&err_path)?;
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(cwd)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        // Clear environment: the shell is a host-level tool and must not inherit
        // the kernel's secrets (tokens, API keys). Only allow a minimal safe set.
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", std::env::var("HOME").unwrap_or_default())
        .spawn()?;
    let pgid = child.id() as i32;
    let start = Instant::now();
    let mut killed = false;
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break Some(st);
        }
        if start.elapsed() > Duration::from_secs(timeout_secs) {
            kill_group(pgid);
            let _ = child.kill();
            let _ = child.wait();
            killed = true;
            break None;
        }
        // A child that writes without bound must not fill the disk.
        if file_size(&out_path)? + file_size(&err_path)? > OUTPUT_CAP_BYTES {
            kill_group(pgid);
            let _ = child.kill();
            let _ = child.wait();
            killed = true;
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let text = read_capped(&out_path, OUTPUT_CAP_BYTES)?;
    let errtext = read_capped(&err_path, OUTPUT_CAP_BYTES / 4)?;
    let _ = std::fs::remove_dir_all(&dir);
    let code = match status {
        Some(st) => st.code().unwrap_or(-1),
        None => -9,
    };
    let mut all = text;
    if !errtext.trim().is_empty() {
        all.push_str("\n[stderr]\n");
        all.push_str(&errtext);
    }
    if killed {
        all.push_str(&format!(
            "\n[stopped: timeout {}s or output cap]",
            timeout_secs
        ));
    }
    Ok((code, all))
}

/// How much shell output is kept before the child is stopped.
pub const OUTPUT_CAP_BYTES: u64 = 4 * 1024 * 1024;

fn file_size(path: &Path) -> R<u64> {
    Ok(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0))
}

fn read_capped(path: &Path, cap: u64) -> R<String> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    let mut limited = file.take(cap);
    limited.read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).to_string())
}

/// Kill the whole process group.  `sh -c` spawns children; killing only the
/// shell leaves orphans running.
pub(crate) fn kill_group(pgid: i32) {
    let _ = Command::new("kill")
        .args(["-9", &format!("-{}", pgid)])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// The one place a worker's `finish` becomes a report.
///
/// A report without a kind is not a report: `None` says so, and the caller
/// tells the worker what was wrong.  A kind the contract does not name is
/// treated the same way — a worker that cannot name its outcome has not
/// finished, and the work must not end as "waiting" by accident.
pub fn finish_args(args: &Value) -> Option<(crate::kernel::ReportKind, String, Option<String>)> {
    let kind = crate::kernel::ReportKind::parse(args.get("kind").and_then(|v| v.as_str())?)?;
    let text = args
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let question = args
        .get("question")
        .and_then(|v| v.as_str())
        .filter(|q| !q.trim().is_empty())
        .map(|q| q.to_string());
    Some((kind, text, question))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_report_without_a_kind_is_not_a_report() {
        // A kind the contract does not name is not a report: the worker gets
        // another turn instead of the work ending as "waiting".
        assert!(finish_args(&json!({"text":"done"})).is_none());
        assert!(finish_args(&json!({"kind":"finished","text":"done"})).is_none());
        assert!(finish_args(&json!({"kind":"ready","text":"done"})).is_some());
    }

    #[test]
    fn paths_cannot_escape() {
        let dir = std::env::temp_dir().join("rushd-path-test");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(safe_path(&dir, "a/b.txt").is_ok());
        assert!(safe_path(&dir, "../escape.txt").is_err());
        assert!(safe_path(&dir, "/etc/passwd").is_err());
    }

    #[test]
    fn a_symlink_cannot_lead_out_of_the_ticket() {
        let base = std::env::temp_dir().join(format!("rushd-symlink-{}", std::process::id()));
        let outside = base.join("outside");
        let ticket = base.join("ticket");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&ticket).unwrap();
        std::fs::write(outside.join("secret.txt"), "TOP SECRET").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, ticket.join("link")).unwrap();
            std::os::unix::fs::symlink(outside.join("secret.txt"), ticket.join("secret.txt"))
                .unwrap();
        }
        assert!(
            safe_path(&ticket, "link/secret.txt").is_err(),
            "a symlinked directory must not be followed"
        );
        assert!(
            safe_path(&ticket, "secret.txt").is_err(),
            "a symlinked file must be refused"
        );
        assert!(safe_path(&ticket, "inside.txt").is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn bash_is_off_by_default() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        let dir = std::env::temp_dir();
        let ctx = Ctx {
            conn: &conn,
            ticket: "tkt_test".into(),
            dir: dir.clone(),
            scope: "global".into(),
            settings: Settings::default(),
        };
        let err = run(&ctx, "bash", &json!({"cmd": "echo hi"})).unwrap_err();
        assert!(err.to_string().contains("disabled"), "err: {}", err);
    }

    #[test]
    fn shell_reports_exit_and_output() {
        let dir = std::env::temp_dir();
        let (code, out) = shell("echo hello", &dir, 5).unwrap();
        assert_eq!(code, 0);
        assert!(out.contains("hello"));
        let (code, _) = shell("exit 3", &dir, 5).unwrap();
        assert_eq!(code, 3);
    }

    /// A scratch directory for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rushd-tools-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ctx_for<'a>(conn: &'a rusqlite::Connection, dir: &Path) -> Ctx<'a> {
        Ctx {
            conn,
            ticket: "tkt_test".into(),
            dir: dir.to_path_buf(),
            scope: "global".into(),
            settings: Settings::default(),
        }
    }

    #[test]
    fn grep_finds_matches_inside_the_ticket_directory() {
        let dir = scratch("grep");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "first NEEDLE here\n").unwrap();
        std::fs::write(dir.join("sub").join("b.txt"), "another NEEDLE\n").unwrap();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        let ctx = ctx_for(&conn, &dir);
        let out = run(&ctx, "grep", &json!({"pattern": "NEEDLE", "path": "."})).unwrap();
        assert!(out.contains("a.txt:1:"), "grep output: {}", out);
        assert!(out.contains("sub/b.txt:1:"), "grep output: {}", out);
        let one = run(&ctx, "grep", &json!({"pattern": "NEEDLE", "path": "a.txt"})).unwrap();
        assert!(one.contains("a.txt:1:"), "file grep output: {}", one);
        let sub = run(&ctx, "grep", &json!({"pattern": "NEEDLE", "path": "sub"})).unwrap();
        assert!(sub.contains("sub/b.txt:1:"), "subdir grep output: {}", sub);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edit_replaces_a_multi_line_string() {
        let dir = scratch("edit-multiline");
        let path = dir.join("code.txt");
        std::fs::write(&path, "head\nline one\nline two\ntail\n").unwrap();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        let ctx = ctx_for(&conn, &dir);
        run(
            &ctx,
            "edit",
            &json!({"path": "code.txt", "old": "line one\nline two", "new": "merged\nlines"}),
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "head\nmerged\nlines\ntail\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edit_keeps_file_permissions() {
        let dir = scratch("edit-mode");
        let path = dir.join("mode.txt");
        std::fs::write(&path, "old\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        let before = std::fs::metadata(&path).unwrap().permissions();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        let ctx = ctx_for(&conn, &dir);
        run(
            &ctx,
            "edit",
            &json!({"path": "mode.txt", "old": "old", "new": "new"}),
        )
        .unwrap();
        let after = std::fs::metadata(&path).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(before.mode(), after.mode());
        }
        let _ = (before, after);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edit_keeps_the_bytes_after_the_read_cap() {
        let dir = scratch("edit-large");
        let mut body = String::from("MARKER\n");
        body.push_str(&"x".repeat(700_000));
        body.push_str("TAIL\n");
        let path = dir.join("big.txt");
        std::fs::write(&path, &body).unwrap();
        let before = std::fs::metadata(&path).unwrap().len();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        let ctx = ctx_for(&conn, &dir);
        run(
            &ctx,
            "edit",
            &json!({"path": "big.txt", "old": "MARKER", "new": "MARKER2"}),
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("MARKER2\n"),
            "the marker was not replaced: {:?}",
            &text[..text.len().min(12)]
        );
        assert!(text.ends_with("TAIL\n"), "the tail was lost");
        assert!(
            text.len() as u64 >= before,
            "edit dropped bytes: {} < {}",
            text.len(),
            before
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_does_not_inherit_kernel_env() {
        // The environment is process-wide: take the lock the eval gates use,
        // so no other thread is inside `setenv` while the child is forked.
        let _lock = crate::evals::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = scratch("shell-env");
        let key = "RUSHD_AUDIT_TOKEN";
        let prev = std::env::var(key).ok();
        std::env::set_var(key, "SECRET-TOKEN");
        let result = shell("printf '%s' \"$RUSHD_AUDIT_TOKEN\"", &dir, 10);
        // Restore the previous value before any assertion: a panic must not
        // leak the variable into the other tests of this binary.
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        let (code, out) = result.unwrap();
        assert_eq!(code, 0);
        assert!(
            !out.contains("SECRET-TOKEN"),
            "the shell read a kernel secret: {}",
            out
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_runs_never_share_scratch_dir() {
        let a = shell_dir_name(1_700_000_000, None);
        let b = shell_dir_name(1_700_000_000, None);
        assert_ne!(
            a, b,
            "two shell runs in the same second share one scratch directory"
        );
    }

    /// A one-shot HTTP server on loopback. It answers the first request with
    /// `response` and stops.
    ///
    /// The channel reports that a request arrived, so a test can prove the
    /// server was never reached.  The thread ends after `LIFETIME` even when
    /// nobody calls it, so the port is released and the handle can be joined.
    fn serve_once(
        response: String,
    ) -> (
        u16,
        std::sync::mpsc::Receiver<()>,
        std::thread::JoinHandle<()>,
    ) {
        const LIFETIME: Duration = Duration::from_secs(2);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let deadline = Instant::now() + LIFETIME;
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 1024];
                        let _ = stream.read(&mut buf);
                        let _ = stream.write_all(response.as_bytes());
                        let _ = tx.send(());
                        return;
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => return,
                }
            }
        });
        (port, rx, handle)
    }

    #[test]
    fn http_tool_refuses_redirect_to_blocked_host() {
        let dir = scratch("http-redirect");
        let (target_port, target_rx, target_thread) =
            serve_once("HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\nINTERNAL-SECRET".to_string());
        let (redirect_port, _redirect_rx, redirect_thread) = serve_once(format!(
            "HTTP/1.1 302 Found\r\nLocation: http://localhost:{}/secret\r\nContent-Length: 0\r\n\r\n",
            target_port
        ));
        // The redirector is allowed.  The target is not.
        let settings = Settings {
            egress_allow: vec!["127.0.0.1".to_string()],
            ..Settings::default()
        };
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        let ctx = Ctx {
            conn: &conn,
            ticket: "tkt_test".into(),
            dir: dir.clone(),
            scope: "global".into(),
            settings,
        };
        let result = run(
            &ctx,
            "http",
            &json!({"url": format!("http://127.0.0.1:{}/start", redirect_port)}),
        );
        let reached = target_rx.try_recv().is_ok();
        let _ = redirect_thread.join();
        let _ = target_thread.join();
        assert!(
            !reached,
            "the http tool followed the redirect to the blocked host"
        );
        match result {
            Ok(text) => assert!(
                !text.contains("INTERNAL-SECRET"),
                "the http tool returned the blocked host's body: {}",
                text
            ),
            Err(e) => {
                let msg = e.to_string();
                // Only the kernel's own refusal counts.  A curl failure
                // ("Connection refused") would hide the defect, not prove it.
                assert!(
                    msg.contains("egress"),
                    "the tool failed for an unrelated reason: {}",
                    msg
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn http_tool_refuses_numeric_host() {
        let dir = scratch("http-numeric");
        let (port, rx, thread) = serve_once(
            "HTTP/1.1 200 OK\r\nContent-Length: 24\r\n\r\nLOOPBACK-REACHED-BY-CURL".to_string(),
        );
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        let ctx = Ctx {
            conn: &conn,
            ticket: "tkt_test".into(),
            dir: dir.clone(),
            scope: "global".into(),
            settings: Settings::default(),
        };
        let result = run(
            &ctx,
            "http",
            &json!({"url": format!("http://0177.0.0.1:{}/", port)}),
        );
        let reached = rx.try_recv().is_ok();
        let _ = thread.join();
        assert!(
            !reached,
            "the http tool reached loopback through a numeric host"
        );
        match result {
            Ok(text) => assert!(
                !text.contains("LOOPBACK-REACHED-BY-CURL"),
                "the http tool returned the loopback body: {}",
                text
            ),
            Err(e) => {
                let msg = e.to_string();
                // Only the kernel's own refusal counts.  A curl failure
                // ("Connection refused") would hide the defect, not prove it.
                assert!(
                    msg.contains("egress"),
                    "the tool failed for an unrelated reason: {}",
                    msg
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_http_tool_refuses_a_hex_host_form() {
        // Curl reads `0x7f000001` as 127.0.0.1, so the kernel must refuse
        // the form before it dials.
        let dir = scratch("http-hex");
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        let ctx = Ctx {
            conn: &conn,
            ticket: "tkt_test".into(),
            dir: dir.clone(),
            scope: "global".into(),
            settings: Settings::default(),
        };
        for host in ["0x7f000001", "0X7f000001", "0x0100007f"] {
            let err = run(&ctx, "http", &json!({"url": format!("http://{}/", host)}))
                .expect_err("a hex host must be refused");
            let msg = err.to_string();
            assert!(
                msg.contains("egress"),
                "{} must be refused by the egress check: {}",
                host,
                msg
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

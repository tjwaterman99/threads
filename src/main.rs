//! `threads`: read, update and lint the threads ledger.
//!
//! The ledger is one Markdown file per thread in `$THREADS_DIR` (default
//! `~/.local/state/threads`), in the shape described by
//! `~/.claude/instructions/local-threads.md`: YAML-ish frontmatter (title, status,
//! ticket, updated, links) and the sections Goal, State, Next, Log.

use chrono::{Local, NaiveDate};
use clap::{Parser, Subcommand};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const SECTIONS: [&str; 4] = ["Goal", "State", "Next", "Log"];
const STALE_DAYS: i64 = 14;
const ARCHIVE_AFTER_DAYS: i64 = 30;

#[derive(Parser)]
#[command(name = "threads", version, about = "Read, update and lint the threads ledger")]
struct Cli {
    /// Ledger directory (default: $THREADS_DIR or ~/.local/state/threads)
    #[arg(long, global = true)]
    dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// List threads grouped by status: waiting on me, working, waiting on others, parked
    Ls {
        /// Include done threads
        #[arg(long)]
        all: bool,
    },
    /// Print a thread file
    Show { slug: String },
    /// Print the path of a thread file
    Path { slug: String },
    /// Create a thread file from the template (status: working)
    New {
        slug: String,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "none")]
        ticket: String,
        /// One or two lines for the Goal section
        #[arg(long, default_value = "")]
        goal: String,
    },
    /// Set the status (working, parked, done, "waiting: me", "waiting: <who>") and bump updated
    Status { slug: String, status: String },
    /// Append a dated line to the Log section and bump updated
    Log { slug: String, message: String },
    /// Mark done, logging the outcome
    Done { slug: String, outcome: String },
    /// Move done threads not updated for 30+ days to archive/
    Archive {
        #[arg(long)]
        dry_run: bool,
    },
    /// Check every thread against the format; exits 1 on errors
    Lint {
        /// Only print errors, not warnings
        #[arg(long)]
        quiet: bool,
    },
    /// Compact summary of open threads, for a Claude Code hook (SessionStart)
    Context,
}

// ---------- model ----------

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Group {
    WaitingMe,
    Working,
    WaitingOther,
    Parked,
    Done,
    Unknown,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Group::WaitingMe => "Waiting on me",
            Group::Working => "Working",
            Group::WaitingOther => "Waiting on others",
            Group::Parked => "Parked",
            Group::Done => "Done",
            Group::Unknown => "Unknown status",
        }
    }
}

struct Thread {
    slug: String,
    path: PathBuf,
    text: String,
    has_frontmatter: bool,
    title: Option<String>,
    status_raw: Option<String>,
    ticket: Option<String>,
    updated: Option<String>,
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

/// Value of a frontmatter line, dropping a trailing `# comment` unless quoted.
fn fm_value(rest: &str) -> String {
    let rest = rest.trim();
    if rest.starts_with('"') || rest.starts_with('\'') {
        return rest.to_string();
    }
    match rest.find(" #") {
        Some(i) => rest[..i].trim().to_string(),
        None => rest.to_string(),
    }
}

impl Thread {
    fn load(path: &Path) -> std::io::Result<Thread> {
        let text = fs::read_to_string(path)?;
        let slug = path.file_stem().unwrap().to_string_lossy().to_string();
        let mut t = Thread {
            slug,
            path: path.to_path_buf(),
            text,
            has_frontmatter: false,
            title: None,
            status_raw: None,
            ticket: None,
            updated: None,
        };
        if let Some((start, end)) = frontmatter_range(&t.text) {
            t.has_frontmatter = true;
            let lines: Vec<&str> = t.text.lines().collect();
            for line in &lines[start + 1..end] {
                if line.starts_with(' ') || line.starts_with('\t') {
                    continue;
                }
                if let Some((k, v)) = line.split_once(':') {
                    let v = fm_value(v);
                    match k.trim() {
                        "title" => t.title = Some(unquote(&v)),
                        "status" => t.status_raw = Some(v),
                        "ticket" => t.ticket = Some(unquote(&v)),
                        "updated" => t.updated = Some(unquote(&v)),
                        _ => {}
                    }
                }
            }
        }
        Ok(t)
    }

    fn status(&self) -> String {
        self.status_raw.as_deref().map(unquote).unwrap_or_default()
    }

    fn group(&self) -> Group {
        let s = self.status();
        match s.as_str() {
            "working" => Group::Working,
            "parked" => Group::Parked,
            "done" => Group::Done,
            "waiting: me" => Group::WaitingMe,
            _ if s.starts_with("waiting:") && s.len() > "waiting:".len() => Group::WaitingOther,
            _ => Group::Unknown,
        }
    }

    fn updated_date(&self) -> Option<NaiveDate> {
        self.updated
            .as_deref()
            .and_then(|u| NaiveDate::parse_from_str(u, "%Y-%m-%d").ok())
    }

    fn age_days(&self, today: NaiveDate) -> Option<i64> {
        self.updated_date().map(|d| (today - d).num_days())
    }

    /// Body text of a `## <name>` section, trimmed.
    fn section(&self, name: &str) -> Option<String> {
        let lines: Vec<&str> = self.text.lines().collect();
        let head = format!("## {name}");
        let i = lines.iter().position(|l| l.trim_end() == head)?;
        let end = lines[i + 1..]
            .iter()
            .position(|l| l.starts_with("## "))
            .map(|p| i + 1 + p)
            .unwrap_or(lines.len());
        Some(lines[i + 1..end].join("\n").trim().to_string())
    }

    fn next_line(&self) -> String {
        self.section("Next")
            .and_then(|n| n.lines().find(|l| !l.trim().is_empty()).map(str::to_string))
            .unwrap_or_default()
    }
}

fn frontmatter_range(text: &str) -> Option<(usize, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.first().map(|l| l.trim_end()) != Some("---") {
        return None;
    }
    let end = lines[1..].iter().position(|l| l.trim_end() == "---")? + 1;
    Some((0, end))
}

// ---------- ledger io ----------

fn ledger_dir(cli_dir: &Option<PathBuf>) -> PathBuf {
    if let Some(d) = cli_dir {
        return d.clone();
    }
    if let Ok(d) = std::env::var("THREADS_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".local/state/threads")
}

fn load_all(dir: &Path) -> Vec<Thread> {
    let mut v: Vec<Thread> = fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "md"))
                .filter_map(|p| Thread::load(&p).ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| a.slug.cmp(&b.slug));
    v
}

fn find(dir: &Path, slug: &str) -> Result<Thread, String> {
    let slug = slug.trim_end_matches(".md");
    let exact = dir.join(format!("{slug}.md"));
    if exact.is_file() {
        return Thread::load(&exact).map_err(|e| e.to_string());
    }
    let matches: Vec<Thread> = load_all(dir)
        .into_iter()
        .filter(|t| t.slug.contains(slug))
        .collect();
    match matches.len() {
        1 => Ok(matches.into_iter().next().unwrap()),
        0 => Err(format!("no thread matches '{slug}'")),
        _ => Err(format!(
            "'{slug}' matches several threads: {}",
            matches.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// Set (or insert) a frontmatter key, preserving everything else.
fn set_fm(text: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let Some((_, end)) = frontmatter_range(text) else {
        return text.to_string();
    };
    let prefix = format!("{key}:");
    let new_line = format!("{key}: {value}");
    if let Some(i) = (1..end).find(|&i| lines[i].starts_with(&prefix)) {
        lines[i] = new_line;
    } else {
        lines.insert(end, new_line);
    }
    let mut out = lines.join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Append `- <date>: <msg>` at the end of the Log section (creating it if missing).
fn append_log(text: &str, date: &str, msg: &str) -> String {
    let entry = format!("- {date}: {msg}");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    match lines.iter().position(|l| l.trim_end() == "## Log") {
        Some(i) => {
            let end = lines[i + 1..]
                .iter()
                .position(|l| l.starts_with("## "))
                .map(|p| i + 1 + p)
                .unwrap_or(lines.len());
            let last = (i..end).rev().find(|&j| !lines[j].trim().is_empty()).unwrap_or(i);
            lines.insert(last + 1, entry);
        }
        None => {
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            lines.push("## Log".into());
            lines.push(entry);
        }
    }
    lines.join("\n") + "\n"
}

fn quote_status(s: &str) -> String {
    // "waiting: me" is valid plain YAML-ish here; keep it unquoted like the hand-written files.
    s.trim().to_string()
}

fn valid_status(s: &str) -> bool {
    matches!(s, "working" | "parked" | "done" | "waiting: me")
        || (s.starts_with("waiting: ") && s.len() > "waiting: ".len())
}

fn write(t: &Thread, text: &str) -> Result<(), String> {
    fs::write(&t.path, text).map_err(|e| format!("{}: {e}", t.path.display()))
}

// ---------- commands ----------

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

fn cmd_ls(dir: &Path, all: bool) {
    let threads = load_all(dir);
    let today = today();
    let groups = [
        Group::WaitingMe,
        Group::Working,
        Group::WaitingOther,
        Group::Parked,
        Group::Unknown,
        Group::Done,
    ];
    for g in groups {
        if g == Group::Done && !all {
            continue;
        }
        let mut ts: Vec<&Thread> = threads.iter().filter(|t| t.group() == g).collect();
        if ts.is_empty() {
            continue;
        }
        ts.sort_by_key(|t| std::cmp::Reverse(t.updated.clone()));
        println!("{} ({})", g.label(), ts.len());
        for t in ts {
            let age = t.age_days(today).map(|d| format!("{d}d")).unwrap_or("?".into());
            let who = if g == Group::WaitingOther { format!(" [{}]", t.status()) } else { String::new() };
            println!(
                "  {:<42} {:>4}  {}{}",
                truncate(&t.slug, 42),
                age,
                truncate(t.title.as_deref().unwrap_or(""), 70),
                who
            );
            if matches!(g, Group::WaitingMe | Group::Working) {
                let n = t.next_line();
                if !n.is_empty() {
                    println!("  {:<42}       next: {}", "", truncate(&n, 100));
                }
            }
        }
        println!();
    }
    let done = threads.iter().filter(|t| t.group() == Group::Done).count();
    if !all && done > 0 {
        println!("({done} done hidden; --all to show)");
    }
}

/// Claude Code passes a hook's output on whole only when it is short, and otherwise sends the first
/// 2 KB, so the summary stays under that.
const CONTEXT_MAX_BYTES: usize = 1900;

fn cmd_context(dir: &Path) {
    let threads = load_all(dir);
    if !threads.is_empty() {
        print!("{}", context_summary(&threads, dir, today()));
    }
}

/// Counts, then the most recently updated open threads that fit in CONTEXT_MAX_BYTES.
fn context_summary(threads: &[Thread], dir: &Path, today: NaiveDate) -> String {
    let count = |g| threads.iter().filter(|t| t.group() == g).count();
    let mut out = format!(
        "Threads ledger ({}): {} waiting on me, {} working, {} waiting on others, {} parked. \
         Use `threads ls|show|status|log|done|lint`; the threads skill has the rules.\n\
         Most recently updated:\n",
        dir.display(),
        count(Group::WaitingMe),
        count(Group::Working),
        count(Group::WaitingOther),
        count(Group::Parked)
    );
    let mut open: Vec<&Thread> = threads
        .iter()
        .filter(|t| !matches!(t.group(), Group::Done | Group::Parked))
        .collect();
    open.sort_by_key(|t| std::cmp::Reverse(t.updated.clone()));
    for (i, t) in open.iter().enumerate() {
        let age = t.age_days(today).map(|d| format!("{d}d")).unwrap_or("?".into());
        let line = format!(
            "- {} [{}] ({age}): {}\n",
            t.slug,
            truncate(&t.status(), 30),
            truncate(t.title.as_deref().unwrap_or(""), 60)
        );
        let more = format!("...and {} more: `threads ls`\n", open.len() - i);
        if out.len() + line.len() + more.len() > CONTEXT_MAX_BYTES {
            out.push_str(&more);
            break;
        }
        out.push_str(&line);
    }
    out
}

fn cmd_new(dir: &Path, slug: &str, title: &str, ticket: &str, goal: &str) -> Result<(), String> {
    let ok = !slug.is_empty()
        && slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !slug.starts_with('-')
        && !slug.ends_with('-');
    if !ok {
        return Err(format!("slug '{slug}' must be short kebab-case (a-z, 0-9, -)"));
    }
    let path = dir.join(format!("{slug}.md"));
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let d = today();
    let text = format!(
        "---\ntitle: {title}\nstatus: working\nticket: {ticket}\nupdated: {d}\nlinks:\n---\n\
         ## Goal\n{goal}\n## State\n\n## Next\n\n## Log\n- {d}: thread opened\n"
    );
    fs::write(&path, text).map_err(|e| e.to_string())?;
    println!("{}", path.display());
    Ok(())
}

fn cmd_status(dir: &Path, slug: &str, status: &str) -> Result<(), String> {
    let status = unquote(status);
    if !valid_status(&status) {
        return Err(format!(
            "invalid status '{status}': use working, parked, done, \"waiting: me\" or \"waiting: <who>\""
        ));
    }
    let t = find(dir, slug)?;
    let d = today().to_string();
    let text = set_fm(&set_fm(&t.text, "status", &quote_status(&status)), "updated", &d);
    write(&t, &text)?;
    println!("{}: status {} (was {})", t.slug, status, t.status());
    if status == "waiting: me" && t.next_line().is_empty() {
        eprintln!("warning: '## Next' is empty; waiting: me needs the exact question there");
    }
    Ok(())
}

fn cmd_log(dir: &Path, slug: &str, msg: &str) -> Result<(), String> {
    let t = find(dir, slug)?;
    let d = today().to_string();
    let text = set_fm(&append_log(&t.text, &d, msg), "updated", &d);
    write(&t, &text)?;
    println!("{}: logged", t.slug);
    Ok(())
}

fn cmd_done(dir: &Path, slug: &str, outcome: &str) -> Result<(), String> {
    let t = find(dir, slug)?;
    let d = today().to_string();
    let text = append_log(&t.text, &d, &format!("done: {outcome}"));
    let text = set_fm(&set_fm(&text, "status", "done"), "updated", &d);
    write(&t, &text)?;
    println!("{}: done", t.slug);
    Ok(())
}

fn cmd_archive(dir: &Path, dry_run: bool) -> Result<(), String> {
    let today = today();
    let arch = dir.join("archive");
    let mut n = 0;
    for t in load_all(dir) {
        if t.group() == Group::Done && t.age_days(today).is_some_and(|a| a >= ARCHIVE_AFTER_DAYS) {
            n += 1;
            println!("{} {}", if dry_run { "would move" } else { "moved" }, t.slug);
            if !dry_run {
                fs::create_dir_all(&arch).map_err(|e| e.to_string())?;
                fs::rename(&t.path, arch.join(t.path.file_name().unwrap())).map_err(|e| e.to_string())?;
                // A thread's companion folder (scratch files) moves with it.
                let side = dir.join(&t.slug);
                if side.is_dir() {
                    fs::rename(&side, arch.join(&t.slug)).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    if n == 0 {
        println!("nothing to archive");
    }
    Ok(())
}

fn lint(t: &Thread, today: NaiveDate) -> (Vec<String>, Vec<String>) {
    let (mut err, mut warn) = (vec![], vec![]);
    if !t.has_frontmatter {
        err.push("no frontmatter (--- block at the top)".into());
        return (err, warn);
    }
    if t.title.as_deref().unwrap_or("").is_empty() {
        err.push("missing title".into());
    }
    match t.status_raw.as_deref() {
        None => err.push("missing status".into()),
        Some(raw) => {
            let s = unquote(raw);
            if !valid_status(&s) {
                err.push(format!("invalid status '{s}'"));
            } else if raw.trim() != s {
                warn.push(format!("status is quoted ({raw}); write it bare"));
            }
        }
    }
    if t.ticket.is_none() {
        warn.push("missing ticket (use 'none')".into());
    }
    match (&t.updated, t.updated_date()) {
        (None, _) => err.push("missing updated".into()),
        (Some(u), None) => err.push(format!("updated '{u}' is not YYYY-MM-DD")),
        (Some(_), Some(d)) if d > today => err.push(format!("updated {d} is in the future")),
        _ => {}
    }
    for s in SECTIONS {
        if t.section(s).is_none() {
            err.push(format!("missing section '## {s}'"));
        }
    }
    let age = t.age_days(today);
    match t.group() {
        Group::WaitingMe if t.next_line().is_empty() => {
            err.push("waiting: me but '## Next' is empty (needs the exact question)".into())
        }
        Group::Done => {
            if age.is_some_and(|a| a >= ARCHIVE_AFTER_DAYS) {
                warn.push(format!("done {}d ago; run `threads archive`", age.unwrap()));
            }
        }
        Group::Parked => {}
        _ => {
            if let Some(a) = age.filter(|&a| a >= STALE_DAYS) {
                warn.push(format!("{} but not updated for {a}d", t.status()));
            }
        }
    }
    if t.section("Log").is_some_and(|l| l.is_empty()) {
        warn.push("empty Log".into());
    }
    (err, warn)
}

fn cmd_lint(dir: &Path, quiet: bool) -> ExitCode {
    let today = today();
    let threads = load_all(dir);
    let (mut ne, mut nw) = (0, 0);
    for t in &threads {
        let (e, w) = lint(t, today);
        ne += e.len();
        nw += w.len();
        if e.is_empty() && (quiet || w.is_empty()) {
            continue;
        }
        println!("{}", t.slug);
        for m in &e {
            println!("  error: {m}");
        }
        if !quiet {
            for m in &w {
                println!("  warn:  {m}");
            }
        }
    }
    // Companion folders without a thread file are orphans.
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.filter_map(Result::ok) {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p.is_dir() && name != "archive" && !dir.join(format!("{name}.md")).exists() {
                nw += 1;
                if !quiet {
                    println!("{name}/\n  warn:  folder has no {name}.md");
                }
            }
        }
    }
    println!("{} threads, {ne} errors, {nw} warnings", threads.len());
    if ne > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let dir = ledger_dir(&cli.dir);
    let res = match cli.cmd.unwrap_or(Cmd::Ls { all: false }) {
        Cmd::Ls { all } => {
            cmd_ls(&dir, all);
            Ok(())
        }
        Cmd::Show { slug } => find(&dir, &slug).map(|t| print!("{}", t.text)),
        Cmd::Path { slug } => find(&dir, &slug).map(|t| println!("{}", t.path.display())),
        Cmd::New { slug, title, ticket, goal } => cmd_new(&dir, &slug, &title, &ticket, &goal),
        Cmd::Status { slug, status } => cmd_status(&dir, &slug, &status),
        Cmd::Log { slug, message } => cmd_log(&dir, &slug, &message),
        Cmd::Done { slug, outcome } => cmd_done(&dir, &slug, &outcome),
        Cmd::Archive { dry_run } => cmd_archive(&dir, dry_run),
        Cmd::Lint { quiet } => return cmd_lint(&dir, quiet),
        Cmd::Context => {
            cmd_context(&dir);
            Ok(())
        }
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("threads: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "---\ntitle: A thing\nstatus: \"waiting: me\"\nticket: none   # or a key\nupdated: 2026-12-01\nlinks:\n  - x\n---\n## Goal\ng\n## State\ns\n## Next\nAsk Tom X?\n## Log\n- 2026-12-01: opened\n";

    fn sample(dir: &Path) -> Thread {
        let p = dir.join("a-thing.md");
        fs::write(&p, SAMPLE).unwrap();
        Thread::load(&p).unwrap()
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("threads-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parses_frontmatter_and_sections() {
        let t = sample(&tmp());
        assert_eq!(t.title.as_deref(), Some("A thing"));
        assert_eq!(t.status(), "waiting: me");
        assert_eq!(t.group(), Group::WaitingMe);
        assert_eq!(t.ticket.as_deref(), Some("none"));
        assert_eq!(t.next_line(), "Ask Tom X?");
    }

    #[test]
    fn lint_warns_on_quoted_status() {
        let t = sample(&tmp());
        let (e, w) = lint(&t, NaiveDate::from_ymd_opt(2026, 12, 2).unwrap());
        assert!(e.is_empty(), "{e:?}");
        assert!(w.iter().any(|m| m.contains("quoted")));
    }

    #[test]
    fn log_appends_inside_log_section_and_status_rewrites() {
        let d = tmp();
        let t = sample(&d);
        let text = append_log(&t.text, "2026-12-05", "did a thing");
        assert!(text.ends_with("- 2026-12-01: opened\n- 2026-12-05: did a thing\n"));
        let text = set_fm(&text, "status", "working");
        assert!(text.contains("\nstatus: working\n"));
        assert!(text.contains("ticket: none   # or a key"));
    }

    #[test]
    fn log_goes_before_a_following_section() {
        let text = "---\ntitle: t\n---\n## Log\n- a\n\n## Extra\nx\n";
        let out = append_log(text, "2026-12-05", "b");
        assert!(out.contains("- a\n- 2026-12-05: b\n\n## Extra"));
    }

    #[test]
    fn context_stays_short_and_shows_the_newest_first() {
        let d = tmp();
        for i in 1..=28 {
            let text = SAMPLE.replace("2026-12-01\nlinks", &format!("2026-11-{i:02}\nlinks"))
                .replace("A thing", &"long title ".repeat(6));
            fs::write(d.join(format!("thread-number-{i:02}.md")), text).unwrap();
        }
        let out = context_summary(&load_all(&d), &d, NaiveDate::from_ymd_opt(2026, 12, 2).unwrap());
        assert!(out.len() <= CONTEXT_MAX_BYTES, "{}", out.len());
        assert!(out.contains("28 waiting on me"));
        assert!(out.lines().nth(2).unwrap().contains("thread-number-28"), "{out}");
        assert!(out.trim_end().ends_with("more: `threads ls`"), "{out}");
    }

    #[test]
    fn statuses() {
        assert!(valid_status("waiting: CI"));
        assert!(!valid_status("waiting:"));
        assert!(!valid_status("blocked"));
    }
}

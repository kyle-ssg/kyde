//! Kyde's own Claude calls — the `claude -p` runs Kyde makes by itself, with no prompt of yours
//! behind them (the AI "is this tab done?" check, the quick-action pick) — and how much of your
//! Claude subscription's week they take.
//!
//! Kyde runs Claude by itself in one place only, and records every run there ([`record`]) from
//! what Claude Code reports of it ([`parse_run`]): its tokens, its cost at API list prices, and
//! how much of your week was used when it ran. Claude Code gives the week in whole percent, far
//! coarser than one call, so [`share_of_week`] sizes your weekly limit from everything Claude
//! Code spent on this Mac this week ([`Spend`], read from its transcripts). Use it can't see
//! (claude.ai, another computer) makes the limit look smaller than it is: the share reads high,
//! never low.

use crate::time::iso_secs;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The weekly window's length, in seconds.
pub const WEEK_SECS: i64 = 7 * 86_400;

/// How far back the record keeps calls.
const KEEP_SECS: i64 = 2 * WEEK_SECS;

/// What one of Kyde's own calls was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Purpose {
    /// The cleanup's check of whether a quiet tab's work is done.
    DoneCheck,
    /// Picking the quick actions a tab offers once its agent's turn ends.
    QuickActions,
}

/// Tokens by kind — each kind is priced differently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    /// Uncached input.
    pub input: u64,
    /// Output, thinking included.
    pub output: u64,
    /// Written to the prompt cache for 5 minutes.
    pub cache_write_5m: u64,
    /// Written to the prompt cache for an hour.
    pub cache_write_1h: u64,
    /// Read from the prompt cache.
    pub cache_read: u64,
}

impl Tokens {
    /// All of them.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }

    /// An API response's `usage`, as Claude Code logs it.
    fn from_usage(u: &Value) -> Self {
        let n = |v: &Value| v.as_u64().unwrap_or(0);
        let split = &u["cache_creation"];
        let (w5, w1h) = (
            n(&split["ephemeral_5m_input_tokens"]),
            n(&split["ephemeral_1h_input_tokens"]),
        );
        // No split given: every cache write counts at the 5-minute price.
        let (w5, w1h) = if w5 + w1h == 0 {
            (n(&u["cache_creation_input_tokens"]), 0)
        } else {
            (w5, w1h)
        };
        Self {
            input: n(&u["input_tokens"]),
            output: n(&u["output_tokens"]),
            cache_write_5m: w5,
            cache_write_1h: w1h,
            cache_read: n(&u["cache_read_input_tokens"]),
        }
    }

    /// What they cost on `model` at its list prices ([`price`]), in US dollars.
    #[must_use]
    pub fn cost(&self, model: &str) -> f64 {
        let p = price(model);
        let usd = |n: u64, per_million: f64| n as f64 * per_million / 1e6;
        usd(self.input, p.input)
            + usd(self.output, p.output)
            + usd(self.cache_write_5m, p.input * 1.25)
            + usd(self.cache_write_1h, p.input * 2.0)
            + usd(self.cache_read, p.cache_read)
    }
}

impl std::ops::AddAssign for Tokens {
    fn add_assign(&mut self, o: Self) {
        self.input += o.input;
        self.output += o.output;
        self.cache_write_5m += o.cache_write_5m;
        self.cache_write_1h += o.cache_write_1h;
        self.cache_read += o.cache_read;
    }
}

/// List prices in US dollars per million tokens. A cache write costs 1.25× input for 5 minutes,
/// 2× for an hour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Price {
    /// Uncached input.
    pub input: f64,
    /// Output.
    pub output: f64,
    /// A cache read.
    pub cache_read: f64,
}

/// `model`'s list prices by family, at the current generation's (`claude-opus-5-5` → Opus 5.5).
/// Older generations cost the same or more, and a model of no family known here is priced as
/// Haiku, the cheapest: a price got wrong can only make Kyde's share look bigger, never smaller.
#[must_use]
pub fn price(model: &str) -> Price {
    let (input, output, cache_read) = if model.contains("fable") || model.contains("mythos") {
        (8.0, 40.0, 0.20)
    } else if model.contains("opus") {
        (4.0, 20.0, 0.20)
    } else if model.contains("sonnet") {
        (2.0, 10.0, 0.10)
    } else {
        (0.10, 0.50, 0.01)
    };
    Price {
        input,
        output,
        cache_read,
    }
}

/// Your account's weekly usage window, as Claude Code reported it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Week {
    /// How much of the week's limit was used, 0–1 (Claude Code gives whole percent).
    pub used: f64,
    /// When the window ends (Unix seconds).
    pub resets_at: i64,
}

impl Week {
    /// Where the weekly window holding `now` starts: this report's, or — when it's from an
    /// earlier week — a later one on the same weekly beat.
    #[must_use]
    pub fn start_at(&self, now: i64) -> i64 {
        if now < self.resets_at {
            self.resets_at - WEEK_SECS
        } else {
            self.resets_at + (now - self.resets_at) / WEEK_SECS * WEEK_SECS
        }
    }
}

/// One `claude -p --output-format stream-json --verbose` run, read from what it printed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    /// Its reply — `None` when it didn't finish, or finished with an error.
    pub reply: Option<String>,
    /// The model it ran on.
    pub model: String,
    /// What it used.
    pub tokens: Tokens,
    /// Its cost at API list prices, as Claude Code worked it out (US dollars).
    pub cost_usd: f64,
    /// The weekly window as of the run — `None` without a subscription (an API key has no
    /// weekly limit).
    pub week: Option<Week>,
}

/// Read a run from what it printed: its `result` line, and the `rate_limit_event` that reports
/// the weekly window.
///
/// ```
/// use kyde_config::claude_usage::parse_run;
/// let out = r#"{"type":"system","subtype":"init"}
/// {"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"seven_day","unifiedWindows":{"seven_day":{"utilization":0.71,"resetsAt":1797332400}}}}
/// {"type":"result","is_error":false,"result":"OK","total_cost_usd":0.00086089,"usage":{"input_tokens":2,"output_tokens":4,"cache_read_input_tokens":649,"cache_creation_input_tokens":4261,"cache_creation":{"ephemeral_1h_input_tokens":4261,"ephemeral_5m_input_tokens":0}},"modelUsage":{"claude-haiku-5-5":{"costUSD":0.00086089}}}"#;
/// let run = parse_run(out);
/// assert_eq!(run.reply.as_deref(), Some("OK"));
/// assert_eq!((run.model.as_str(), run.tokens.cache_write_1h), ("claude-haiku-5-5", 4261));
/// assert_eq!(run.week.map(|w| (w.used, w.resets_at)), Some((0.71, 1_797_332_400)));
/// // Claude Code's cost and the price table agree.
/// assert!((run.tokens.cost(&run.model) - run.cost_usd).abs() < 1e-9);
/// ```
#[must_use]
pub fn parse_run(out: &str) -> Run {
    let mut run = Run::default();
    for line in out.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v["type"].as_str() {
            Some("rate_limit_event") => {
                let info = &v["rate_limit_info"];
                let w = match &info["unifiedWindows"]["seven_day"] {
                    Value::Null if info["rateLimitType"] == "seven_day" => info,
                    w => w,
                };
                if let (Some(used), Some(resets_at)) =
                    (w["utilization"].as_f64(), w["resetsAt"].as_i64())
                {
                    run.week = Some(Week { used, resets_at });
                }
            }
            Some("result") => {
                run.reply = (v["is_error"] != true)
                    .then(|| v["result"].as_str().map(str::to_string))
                    .flatten();
                run.cost_usd = v["total_cost_usd"].as_f64().unwrap_or(0.0);
                run.tokens = Tokens::from_usage(&v["usage"]);
                run.model = v["modelUsage"]
                    .as_object()
                    .and_then(|m| m.keys().next().cloned())
                    .unwrap_or_default();
            }
            _ => {}
        }
    }
    run
}

/// One of Kyde's own calls, as recorded — a line of [`calls_path`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    /// When it ran (Unix seconds).
    pub at: i64,
    /// What for.
    pub purpose: Purpose,
    /// The model it ran on ("" when it didn't finish).
    #[serde(default)]
    pub model: String,
    /// What it used.
    #[serde(default)]
    pub tokens: Tokens,
    /// Its cost at API list prices (US dollars).
    #[serde(default)]
    pub cost_usd: f64,
    /// The weekly window as of the call.
    #[serde(default)]
    pub week: Option<Week>,
}

impl Call {
    /// The record of `run`, started at `at` for `purpose`.
    #[must_use]
    pub fn new(at: i64, purpose: Purpose, run: &Run) -> Self {
        Self {
            at,
            purpose,
            model: run.model.clone(),
            tokens: run.tokens,
            cost_usd: run.cost_usd,
            week: run.week,
        }
    }
}

/// Where Kyde's own calls are recorded: `claude-calls.jsonl` in [`crate::agents::agents_dir`].
#[must_use]
pub fn calls_path() -> PathBuf {
    crate::agents::agents_dir().join("claude-calls.jsonl")
}

/// Add `call` to the record at `path` (made, private, if missing). A record whose oldest call
/// is a week past what's kept is rewritten with the last two weeks only. File IO.
///
/// # Errors
/// When the record can't be written.
pub fn record(path: &Path, call: &Call) -> std::io::Result<()> {
    let _held = writing();
    if let Some(dir) = path.parent() {
        crate::agents::private_dir(dir)?;
    }
    let mut line = serde_json::to_string(call)?;
    line.push('\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())?;
    let oldest = std::fs::File::open(path)
        .ok()
        .and_then(|f| BufReader::new(f).lines().next()?.ok())
        .and_then(|l| serde_json::from_str::<Call>(&l).ok());
    if oldest.is_some_and(|o| call.at - o.at > KEEP_SECS + WEEK_SECS) {
        let mut kept = read_calls(path);
        kept.retain(|c| call.at - c.at <= KEEP_SECS);
        write_calls(path, &kept)?;
    }
    Ok(())
}

/// Hold the record for writing: calls end on several threads at once, and a rewrite must drop
/// none of them.
fn writing() -> std::sync::MutexGuard<'static, ()> {
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    WRITING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Replace the record at `path` with `calls`, whole or not at all.
fn write_calls(path: &Path, calls: &[Call]) -> std::io::Result<()> {
    let text: String = calls
        .iter()
        .filter_map(|c| serde_json::to_string(c).ok())
        .map(|l| l + "\n")
        .collect();
    let tmp = path.with_extension("jsonl.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Kyde's calls from before it kept this record, read back once from Claude Code's transcripts
/// of them and merged in: each session in `dir` — the project folder Claude Code files runs
/// from Kyde's working folder under — from the last two weeks, whose first prompt `purpose_of`
/// recognises, and older than the record's first call (so none counts twice). A marker beside
/// the record says it's been done. File IO.
///
/// # Errors
/// When the record or its marker can't be written.
pub fn backfill(
    path: &Path,
    dir: &Path,
    now: i64,
    purpose_of: impl Fn(&str) -> Option<Purpose>,
) -> std::io::Result<()> {
    let _held = writing();
    let marker = path.with_extension("backfilled");
    if marker.exists() {
        return Ok(());
    }
    let kept = read_calls(path);
    let before = kept.first().map_or(i64::MAX, |c| c.at);
    let recent = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|d| now - d.as_secs() as i64 <= KEEP_SECS)
    };
    let mut calls: Vec<Call> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl") && recent(p))
        .filter_map(|p| past_call(&p, &purpose_of))
        .filter(|c| c.at < before && now - c.at <= KEEP_SECS)
        .collect();
    calls.sort_by_key(|c| c.at);
    calls.extend(kept);
    if let Some(parent) = path.parent() {
        crate::agents::private_dir(parent)?;
    }
    write_calls(path, &calls)?;
    std::fs::write(marker, "")
}

/// One past call, from its session's transcript: when it began and what for (its first
/// prompt), and what its responses used — `None` for a session Kyde didn't start.
fn past_call(file: &Path, purpose_of: &impl Fn(&str) -> Option<Purpose>) -> Option<Call> {
    let text = std::fs::read_to_string(file).ok()?;
    let mut call: Option<Call> = None;
    let mut seen = HashSet::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match (v["type"].as_str(), call.as_mut()) {
            (Some("user"), None) => {
                let content = &v["message"]["content"];
                let prompt = content.as_str().map_or_else(
                    || {
                        content
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|b| b["text"].as_str())
                            .collect()
                    },
                    str::to_string,
                );
                call = Some(Call {
                    at: v["timestamp"].as_str().and_then(iso_secs)?,
                    purpose: purpose_of(&prompt)?,
                    model: String::new(),
                    tokens: Tokens::default(),
                    cost_usd: 0.0,
                    week: None,
                });
            }
            (Some("assistant"), Some(c)) => {
                let m = &v["message"];
                if m["id"]
                    .as_str()
                    .is_some_and(|id| !seen.insert(id.to_string()))
                {
                    continue;
                }
                let model = m["model"].as_str().unwrap_or_default();
                let used = Tokens::from_usage(&m["usage"]);
                c.cost_usd += used.cost(model);
                c.tokens += used;
                c.model = model.to_string();
            }
            _ => {}
        }
    }
    call
}

/// The calls recorded at `path`, oldest first — none without a record; a line that can't be
/// read is skipped.
#[must_use]
pub fn read_calls(path: &Path) -> Vec<Call> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Kyde's own calls in the week holding a moment, for its monitor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// Where the week starts (Unix seconds): your account's weekly window as the latest call
    /// reported it, else the last 7 days.
    pub since: i64,
    /// "Is it done?" checks.
    pub done_checks: usize,
    /// Quick-action picks.
    pub action_picks: usize,
    /// What they used.
    pub tokens: Tokens,
    /// Their cost at API list prices (US dollars).
    pub cost_usd: f64,
    /// The weekly window as the latest call this week reported it — `None` when none did (no
    /// call this week, or no subscription).
    pub week: Option<Week>,
    /// When the latest call ran.
    pub last_at: Option<i64>,
}

impl Summary {
    /// How many calls.
    #[must_use]
    pub fn calls(&self) -> usize {
        self.done_checks + self.action_picks
    }
}

/// Sum up `calls` (oldest first) for the week holding `now`.
#[must_use]
pub fn summarize(calls: &[Call], now: i64) -> Summary {
    let beat = calls.iter().rev().find_map(|c| c.week);
    let since = beat.map_or(now - WEEK_SECS, |w| w.start_at(now));
    let mut s = Summary {
        since,
        ..Summary::default()
    };
    for c in calls.iter().filter(|c| c.at >= since) {
        match c.purpose {
            Purpose::DoneCheck => s.done_checks += 1,
            Purpose::QuickActions => s.action_picks += 1,
        }
        s.tokens += c.tokens;
        s.cost_usd += c.cost_usd;
        s.week = c.week.or(s.week);
        s.last_at = s.last_at.max(Some(c.at));
    }
    s
}

/// Kyde's calls' share of your weekly limit, 0–1: their cost (`kyde_usd`) over everything
/// Claude Code spent this week (`all_usd`, theirs included), times how much of the week is used
/// (`used`) — the limit taken to be `all_usd / used`.
///
/// ```
/// use kyde_config::claude_usage::share_of_week;
/// // $0.22 of $1,131 spent, with 71% of the week used: 0.014% of the week.
/// assert!((share_of_week(0.22, 1131.0, 0.71) * 100.0 - 0.0138).abs() < 1e-4);
/// assert_eq!(share_of_week(0.0, 1131.0, 0.71), 0.0);
/// ```
#[must_use]
pub fn share_of_week(kyde_usd: f64, all_usd: f64, used: f64) -> f64 {
    if kyde_usd <= 0.0 {
        return 0.0;
    }
    // Under 1% reads as 0%: take the most it could be. And the transcripts may lag the record.
    (kyde_usd / all_usd.max(kyde_usd) * used.max(0.01)).min(1.0)
}

/// What Claude Code spent on this Mac since a moment, at list prices — every API response its
/// sessions logged (`~/.claude/projects/**/*.jsonl`), Kyde's own calls among them. Each
/// [`Spend::scan`] reads only what's new: every file from where the last one stopped.
#[derive(Debug, Default)]
pub struct Spend {
    since: i64,
    /// Per file, how far it's been read.
    read: HashMap<PathBuf, u64>,
    /// The responses counted: one is logged once per content block.
    seen: HashSet<String>,
    usd: f64,
}

/// A transcript line — only the fields counted.
#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Value>,
}

impl Spend {
    /// Nothing read yet, counting from `since` (Unix seconds).
    #[must_use]
    pub fn new(since: i64) -> Self {
        Self {
            since,
            ..Self::default()
        }
    }

    /// Where it counts from.
    #[must_use]
    pub fn since(&self) -> i64 {
        self.since
    }

    /// The spend so far, in US dollars.
    #[must_use]
    pub fn usd(&self) -> f64 {
        self.usd
    }

    /// Read what's been written under `root` (Claude Code's `projects` folder) since the last
    /// scan. File IO: call it off the UI thread.
    pub fn scan(&mut self, root: &Path) {
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                let (path, kind) = (e.path(), e.file_type());
                if kind.as_ref().is_ok_and(std::fs::FileType::is_dir) {
                    dirs.push(path);
                } else if kind.is_ok_and(|k| k.is_file())
                    && path.extension().is_some_and(|x| x == "jsonl")
                {
                    self.read_file(&path);
                }
            }
        }
    }

    fn read_file(&mut self, path: &Path) {
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        let touched = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(i64::MAX, |d| d.as_secs() as i64);
        // Not written since the week began: nothing in it counts.
        if touched < self.since {
            return;
        }
        // From where the last scan stopped — or the top, if the file was rewritten shorter.
        let from = self
            .read
            .get(path)
            .copied()
            .filter(|&at| at <= meta.len())
            .unwrap_or(0);
        if from == meta.len() {
            return;
        }
        let Ok(mut file) = std::fs::File::open(path) else {
            return;
        };
        if file.seek(SeekFrom::Start(from)).is_err() {
            return;
        }
        let (mut reader, mut at, mut line) = (BufReader::new(file), from, Vec::new());
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                // A last line still being written is read whole next time.
                Ok(n) if n > 0 && line.ends_with(b"\n") => {
                    at += n as u64;
                    if let Ok(text) = std::str::from_utf8(&line) {
                        self.count(text);
                    }
                }
                _ => break,
            }
        }
        self.read.insert(path.to_path_buf(), at);
    }

    fn count(&mut self, line: &str) {
        // Only a response's line names a `"usage"` key (inside a string its quotes are escaped).
        if !line.contains("\"usage\"") {
            return;
        }
        let Ok(e) = serde_json::from_str::<Entry>(line) else {
            return;
        };
        let Some(Message {
            id,
            model,
            usage: Some(usage),
        }) = e.message
        else {
            return;
        };
        let at = e.timestamp.as_deref().and_then(iso_secs);
        if e.kind.as_deref() != Some("assistant") || at.is_none_or(|t| t < self.since) {
            return;
        }
        if id.or(e.request_id).is_some_and(|id| !self.seen.insert(id)) {
            return;
        }
        self.usd += Tokens::from_usage(&usage).cost(model.as_deref().unwrap_or_default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each response counts once however many lines log it, only from the week's start, and
    /// a second scan reads only what was added since — whole lines only.
    #[test]
    fn spend_counts_each_response_once_and_reads_only_whats_new() {
        let root = std::env::temp_dir().join(format!("kyde-spend-{}", std::process::id()));
        let dir = root.join("-Users-me-proj").join("s1").join("subagents");
        std::fs::create_dir_all(&dir).unwrap();
        let line = |id: &str, ts: &str, out: u64| {
            format!(
                "{{\"type\":\"assistant\",\"timestamp\":\"{ts}\",\"message\":{{\"id\":\"{id}\",\
                 \"model\":\"claude-opus-5-5\",\"content\":[],\"usage\":{{\"output_tokens\":{out}}}}}}}\n"
            )
        };
        let file = dir.join("agent-1.jsonl");
        let week = "2026-12-10T00:00:00.000Z";
        // An old response, then one logged twice (two content blocks), then half a line.
        let text = line("old", "2026-12-01T00:00:00.000Z", 1_000_000)
            + &line("a", week, 1_000_000)
            + &line("a", week, 1_000_000)
            + "{\"type\":\"user\",\"message\":{\"content\":\"\\\"usage\\\"\"}}\n"
            + "{\"type\":\"assistant\",\"timestamp\"";
        std::fs::write(&file, &text).unwrap();
        let mut spend = Spend::new(iso_secs("2026-12-08T11:00:00Z").unwrap());
        spend.scan(&root);
        // 1M Opus output tokens: $20.
        assert!((spend.usd() - 20.0).abs() < 1e-9, "{}", spend.usd());
        // The half line is finished, and another response added.
        let rest = ":\"2026-12-11T00:00:00.000Z\",\"message\":{\"id\":\"b\",\"model\":\"claude-opus-5-5\",\
                    \"usage\":{\"output_tokens\":1000000}}}\n";
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap();
        f.write_all(rest.as_bytes()).unwrap();
        spend.scan(&root);
        assert!((spend.usd() - 40.0).abs() < 1e-9, "{}", spend.usd());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Kyde's calls from before the record are read back from their transcripts once: only
    /// sessions Kyde started, each response once, none the record already has.
    #[test]
    fn backfill_adds_kydes_earlier_calls_once() {
        let root = std::env::temp_dir().join(format!("kyde-backfill-{}", std::process::id()));
        let dir = root.join("-private-tmp");
        std::fs::create_dir_all(&dir).unwrap();
        let session = |prompt: &str, ts: &str| {
            let reply = format!(
                "{{\"type\":\"assistant\",\"message\":{{\"id\":\"m-{ts}\",\"model\":\"claude-haiku-5-5\",\
                 \"usage\":{{\"output_tokens\":2000000}}}}}}\n"
            );
            format!(
                "{{\"type\":\"user\",\"timestamp\":\"{ts}\",\"message\":{{\"content\":\"{prompt}\"}}}}\n{reply}{reply}"
            )
        };
        let ask = |p: &str| p.starts_with("Is it done?").then_some(Purpose::DoneCheck);
        let at = |ts: &str| iso_secs(ts).unwrap();
        std::fs::write(
            dir.join("a.jsonl"),
            session("Is it done? …", "2026-12-10T00:00:00Z"),
        )
        .unwrap();
        std::fs::write(
            dir.join("b.jsonl"),
            session("Fix the bug", "2026-12-10T01:00:00Z"),
        )
        .unwrap();
        // Already recorded (it ran after the record began): not added again.
        std::fs::write(
            dir.join("c.jsonl"),
            session("Is it done? …", "2026-12-12T00:00:00Z"),
        )
        .unwrap();
        let path = root.join("claude-calls.jsonl");
        let recorded = Call {
            at: at("2026-12-11T00:00:00Z"),
            purpose: Purpose::QuickActions,
            model: String::new(),
            tokens: Tokens::default(),
            cost_usd: 0.0,
            week: None,
        };
        record(&path, &recorded).unwrap();
        let now = at("2026-12-13T00:00:00Z");
        backfill(&path, &dir, now, ask).unwrap();
        backfill(&path, &dir, now, ask).unwrap();
        let calls = read_calls(&path);
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert_eq!(
            (calls[0].at, calls[0].purpose),
            (at("2026-12-10T00:00:00Z"), Purpose::DoneCheck)
        );
        // 2M Haiku output tokens, counted once: $1.
        assert!(
            (calls[0].cost_usd - 1.0).abs() < 1e-9,
            "{}",
            calls[0].cost_usd
        );
        assert_eq!(calls[1], recorded);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The week shown follows the account's weekly beat, rolled on past a reset, and counts
    /// only that week's calls.
    #[test]
    fn summary_covers_the_accounts_current_week() {
        let week = Week {
            used: 0.5,
            resets_at: 1_000 * WEEK_SECS,
        };
        let call = |at: i64, purpose| Call {
            at,
            purpose,
            model: String::new(),
            tokens: Tokens::default(),
            cost_usd: 0.01,
            week: Some(week),
        };
        let reset = week.resets_at;
        let calls = [
            call(reset - 10, Purpose::DoneCheck),
            call(reset + 10, Purpose::QuickActions),
            call(reset + 20, Purpose::DoneCheck),
        ];
        // Two days into the next week: only its two calls, and its week is the one reported.
        let s = summarize(&calls, reset + 2 * 86_400);
        assert_eq!((s.since, s.done_checks, s.action_picks), (reset, 1, 1));
        assert_eq!(s.last_at, Some(reset + 20));
        // A week later still, with no call since: nothing, and no week to show.
        let s = summarize(&calls, reset + WEEK_SECS + 5);
        assert_eq!((s.since, s.calls(), s.week), (reset + WEEK_SECS, 0, None));
    }
}

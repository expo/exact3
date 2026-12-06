//! Split-pane Git status, diff, and commit log data module over `CoreEngine`'s
//! native `CallHandler`.
//!
//! `GitTui` resolves the repository root once via `git rev-parse
//! --show-toplevel`, runs all git subprocesses scoped to that root with
//! `Stdio::null()` and `-c core.quotepath=false` (plus `--no-optional-locks`
//! on read-only queries), caches status/log/diffs across filter and cursor
//! moves, and invalidates the cache on explicit refresh or index/commit
//! mutations.

use exact_plan::Value;
use exact_terminal::CallHandler;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Build-time generated product links for `apps/tui-git/terminal.contract`.
pub mod terminal_links {
    include!(concat!(env!("OUT_DIR"), "/terminal_links.rs"));
}

/// Maximum diff or preview lines returned in one snapshot; the tail is replaced by a marker.
const MAX_DIFF_LINES: usize = 1000;

/// Maximum bytes read from an untracked file for preview (512 KiB).
const MAX_UNTRACKED_BYTES: usize = 512 * 1024;

/// Compiled terminal entry path.
pub fn terminal_contract_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("terminal.contract")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChangedFile {
    path: String,
    orig_path: Option<String>,
    x: char,
    y: char,
}

impl ChangedFile {
    fn display_path(&self) -> String {
        match &self.orig_path {
            Some(old) => format!("{old} -> {}", self.path),
            None => self.path.clone(),
        }
    }

    fn diff_key(&self) -> (String, Option<String>, char, char) {
        (self.path.clone(), self.orig_path.clone(), self.x, self.y)
    }
}

#[derive(Clone, Debug)]
struct CommitInfo {
    hash: String,
    short: String,
    subject: String,
}

#[derive(Clone, Debug)]
struct RepoCache {
    has_head: bool,
    branch: String,
    status: Vec<ChangedFile>,
    log: Vec<CommitInfo>,
    file_diffs: HashMap<(String, Option<String>, char, char), (String, Vec<(String, String)>)>,
    commit_diffs: HashMap<String, Vec<(String, String)>>,
}

/// Split-pane git browser answering `snapshot(...)` and `runCommit(...)` via `Calls::take_calls()`.
pub struct GitTui {
    start_dir: PathBuf,
    repo_root: Option<PathBuf>,
    cache: Option<RepoCache>,
    last_action: i64,
    toast: String,
    toast_error: bool,
    commit_ok: bool,
    last_commit_failed: bool,
    status_log_calls: usize,
    git_calls: usize,
}

impl GitTui {
    pub fn starting_at(path: impl Into<PathBuf>) -> Self {
        let start_dir = path.into();
        let repo_root = resolve_repo_root(&start_dir);
        Self {
            start_dir,
            repo_root,
            cache: None,
            last_action: 0,
            toast: String::new(),
            toast_error: false,
            commit_ok: false,
            last_commit_failed: false,
            status_log_calls: 0,
            git_calls: 0,
        }
    }

    /// Number of `git status` + `git log` subprocesses launched so far.
    pub fn status_log_calls(&self) -> usize {
        self.status_log_calls
    }

    /// Total number of `git` subprocesses launched after startup.
    pub fn git_calls(&self) -> usize {
        self.git_calls
    }

    /// Resolved repository root, if `start_dir` is inside a git working tree.
    pub fn repo_root(&self) -> Option<&Path> {
        self.repo_root.as_deref()
    }

    fn run_git_raw(&mut self, read_only: bool, args: &[&str]) -> Result<Vec<u8>, String> {
        let cwd = self.repo_root.as_deref().unwrap_or(&self.start_dir);
        self.git_calls += 1;
        let mut cmd = Command::new("git");
        cmd.arg("--no-pager").args(["-c", "core.quotepath=false"]);
        if read_only {
            cmd.arg("--no-optional-locks");
        }
        let out = cmd
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .env("GIT_PAGER", "cat")
            .output()
            .map_err(|e| format!("git failed to start: {e}"))?;
        if !out.status.success() {
            return Err(format_git_failure(args, &out.stdout, &out.stderr));
        }
        Ok(out.stdout)
    }

    fn run_git(&mut self, read_only: bool, args: &[&str]) -> Result<String, String> {
        let raw = self.run_git_raw(read_only, args)?;
        Ok(String::from_utf8_lossy(&raw).into_owned())
    }

    fn invalidate_cache(&mut self) {
        self.cache = None;
    }

    fn read_has_head(&mut self) -> bool {
        self.run_git(true, &["rev-parse", "--verify", "HEAD"])
            .is_ok()
    }

    fn read_branch_name(&mut self, has_head: bool) -> String {
        let branch = self
            .run_git(true, &["branch", "--show-current"])
            .unwrap_or_default()
            .trim()
            .to_string();
        if !branch.is_empty() {
            return branch;
        }
        if has_head {
            if let Ok(short) = self.run_git(true, &["rev-parse", "--short", "HEAD"]) {
                let trimmed = short.trim();
                if !trimmed.is_empty() {
                    return format!("detached {trimmed}");
                }
            }
        }
        "(no commits)".to_string()
    }

    fn read_status(&mut self) -> Vec<ChangedFile> {
        self.status_log_calls += 1;
        let Ok(raw) = self.run_git_raw(
            true,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        ) else {
            return Vec::new();
        };
        let mut files = parse_porcelain_z(&raw);
        files.sort_by(|a, b| a.path.cmp(&b.path).then(a.orig_path.cmp(&b.orig_path)));
        files
    }

    fn read_log(&mut self, has_head: bool) -> Vec<CommitInfo> {
        if !has_head {
            return Vec::new();
        }
        self.status_log_calls += 1;
        let Ok(out) = self.run_git(true, &["log", "-n", "40", "--format=%H%x00%h%x00%s"]) else {
            return Vec::new();
        };
        let mut commits = Vec::new();
        for line in out.lines() {
            let mut parts = line.split('\0');
            let (Some(hash), Some(short), Some(subject)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if hash.is_empty() {
                continue;
            }
            commits.push(CommitInfo {
                hash: hash.to_string(),
                short: short.to_string(),
                subject: subject.to_string(),
            });
        }
        commits
    }

    fn ensure_cache(&mut self) {
        if self.cache.is_some() || self.repo_root.is_none() {
            return;
        }
        let has_head = self.read_has_head();
        let branch = self.read_branch_name(has_head);
        let status = self.read_status();
        let log = self.read_log(has_head);
        self.cache = Some(RepoCache {
            has_head,
            branch,
            status,
            log,
            file_diffs: HashMap::new(),
            commit_diffs: HashMap::new(),
        });
    }

    fn unstage_entry(&mut self, entry: &ChangedFile, has_head: bool) -> Result<String, String> {
        let label = entry.display_path();
        if has_head {
            let mut args = vec!["restore", "--staged", "--"];
            if let Some(old) = entry.orig_path.as_deref() {
                args.push(old);
            }
            args.push(&entry.path);
            self.run_git(false, &args)?;
        } else {
            let mut args = vec!["rm", "--cached", "--ignore-unmatch", "--"];
            if let Some(old) = entry.orig_path.as_deref() {
                args.push(old);
            }
            args.push(&entry.path);
            self.run_git(false, &args)?;
        }
        Ok(format!("unstaged {label}"))
    }

    fn toggle_stage(&mut self, path: &str) -> Result<String, String> {
        let has_head = self.read_has_head();
        let files = self.read_status();
        let Some(entry) = files.iter().find(|f| f.path == path).cloned() else {
            return Ok(format!("{path} is already clean"));
        };
        let is_untracked = entry.x == '?' && entry.y == '?';
        let is_staged = staged_active(entry.x);
        let is_unstaged = unstaged_active(entry.y);

        if is_untracked || is_unstaged {
            // Unstaged or mixed (e.g. MM/AM/RM): stage worktree changes without discarding staged hunks.
            self.run_git(false, &["add", "--", &entry.path])?;
            Ok(format!("staged {}", entry.path))
        } else if is_staged {
            self.unstage_entry(&entry, has_head)
        } else {
            Ok(format!("{path} is already clean"))
        }
    }

    fn force_unstage(&mut self, path: &str) -> Result<String, String> {
        let has_head = self.read_has_head();
        let files = self.read_status();
        let Some(entry) = files.iter().find(|f| f.path == path).cloned() else {
            return Ok(format!("{path} is already clean"));
        };
        if staged_active(entry.x) {
            self.unstage_entry(&entry, has_head)
        } else {
            Ok(format!("{path} is not staged"))
        }
    }

    fn do_commit(&mut self, message: &str) -> Result<String, String> {
        if self.repo_root.is_none() {
            return Err("Not a git repository".to_string());
        }
        let message = message.trim();
        if message.is_empty() {
            return Err("Write a commit message first".to_string());
        }
        self.run_git(false, &["commit", "-m", message])?;
        let short = self
            .run_git(true, &["rev-parse", "--short", "HEAD"])
            .unwrap_or_default()
            .trim()
            .to_string();
        if short.is_empty() {
            Ok("committed".to_string())
        } else {
            Ok(format!("committed {short}"))
        }
    }

    fn read_untracked_preview(&self, path: &str) -> Vec<(String, String)> {
        let Some(root) = self.repo_root.as_deref() else {
            return vec![(
                format!("+++ {path} (binary or unreadable, not shown)"),
                "file".to_string(),
            )];
        };
        let full = root.join(path);
        let Ok(file) = std::fs::File::open(&full) else {
            return vec![(
                format!("+++ {path} (binary or unreadable, not shown)"),
                "file".to_string(),
            )];
        };
        let mut buf = Vec::new();
        if file
            .take((MAX_UNTRACKED_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .is_err()
        {
            return vec![(
                format!("+++ {path} (binary or unreadable, not shown)"),
                "file".to_string(),
            )];
        }
        let byte_truncated = buf.len() > MAX_UNTRACKED_BYTES;
        if byte_truncated {
            buf.truncate(MAX_UNTRACKED_BYTES);
        }
        if buf.contains(&0) {
            return vec![(
                format!("+++ {path} (binary or unreadable, not shown)"),
                "file".to_string(),
            )];
        }
        let content = String::from_utf8_lossy(&buf);
        let mut raw_lines: Vec<(String, String)> =
            vec![(format!("+++ {path}"), "file".to_string())];
        let mut total_lines = 1usize;
        for line in content.lines() {
            total_lines += 1;
            if raw_lines.len() < MAX_DIFF_LINES {
                raw_lines.push((format!("+{line}"), "add".to_string()));
            }
        }
        if total_lines > MAX_DIFF_LINES {
            let omitted = total_lines - MAX_DIFF_LINES;
            let suffix = if byte_truncated {
                format!("... ({omitted}+ more lines omitted, truncated at 512 KB)")
            } else {
                format!("... ({omitted} more lines omitted)")
            };
            raw_lines.push((suffix, "ctx".to_string()));
        } else if byte_truncated {
            raw_lines.push((
                "... (file truncated at 512 KB)".to_string(),
                "ctx".to_string(),
            ));
        }
        raw_lines
    }

    fn run_file_diff(
        &mut self,
        entry: &ChangedFile,
        has_head: bool,
    ) -> (String, Vec<(String, String)>) {
        let is_untracked = entry.x == '?' && entry.y == '?';
        if is_untracked {
            return (
                format!("untracked: {}", entry.path),
                self.read_untracked_preview(&entry.path),
            );
        }
        let is_staged = staged_active(entry.x);
        let is_unstaged = unstaged_active(entry.y);
        let display = entry.display_path();

        let mut path_args: Vec<&str> = Vec::with_capacity(2);
        if let Some(old) = entry.orig_path.as_deref() {
            path_args.push(old);
        }
        path_args.push(&entry.path);

        if is_staged && is_unstaged {
            let mut staged_args = vec![
                "diff",
                "--cached",
                "--no-color",
                "--no-ext-diff",
                "--unified=3",
                "--",
            ];
            staged_args.extend(path_args.iter().copied());
            let mut unstaged_args =
                vec!["diff", "--no-color", "--no-ext-diff", "--unified=3", "--"];
            unstaged_args.extend(path_args.iter().copied());

            let staged_out = self.run_git(true, &staged_args);
            let unstaged_out = self.run_git(true, &unstaged_args);

            let mut all_lines: Vec<(String, String)> = Vec::new();
            all_lines.push((
                "=== Staged (index vs HEAD) ===".to_string(),
                "file".to_string(),
            ));
            match staged_out {
                Ok(out) if !out.trim().is_empty() => {
                    for line in out.lines() {
                        all_lines.push((line.to_string(), classify_line(line).to_string()));
                    }
                }
                Ok(_) => all_lines.push(("(no staged diff)".to_string(), "ctx".to_string())),
                Err(e) => all_lines.push((format!("diff failed: {e}"), "file".to_string())),
            }
            all_lines.push((String::new(), "ctx".to_string()));
            all_lines.push((
                "=== Unstaged (worktree vs index) ===".to_string(),
                "file".to_string(),
            ));
            match unstaged_out {
                Ok(out) if !out.trim().is_empty() => {
                    for line in out.lines() {
                        all_lines.push((line.to_string(), classify_line(line).to_string()));
                    }
                }
                Ok(_) => all_lines.push(("(no unstaged diff)".to_string(), "ctx".to_string())),
                Err(e) => all_lines.push((format!("diff failed: {e}"), "file".to_string())),
            }
            return (
                format!("staged + unstaged -- {display}"),
                truncate_diff_lines(all_lines),
            );
        }

        if is_staged {
            let mut args = vec![
                "diff",
                "--cached",
                "--no-color",
                "--no-ext-diff",
                "--unified=3",
                "--",
            ];
            args.extend(path_args.iter().copied());
            let lines = match self.run_git(true, &args) {
                Ok(out) => classify_diff(&out),
                Err(e) => vec![(format!("diff failed: {e}"), "file".to_string())],
            };
            return (format!("staged -- {display}"), lines);
        }

        let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--unified=3", "--"];
        args.extend(path_args.iter().copied());
        let title = if has_head {
            format!("HEAD -- {display}")
        } else {
            format!("unstaged -- {display}")
        };
        let lines = match self.run_git(true, &args) {
            Ok(out) => classify_diff(&out),
            Err(e) => vec![(format!("diff failed: {e}"), "file".to_string())],
        };
        (title, lines)
    }

    fn cached_file_diff(&mut self, entry: &ChangedFile) -> (String, Vec<(String, String)>) {
        let key = entry.diff_key();
        if let Some(cached) = self.cache.as_ref().and_then(|c| c.file_diffs.get(&key)) {
            return cached.clone();
        }
        let has_head = self.cache.as_ref().is_some_and(|c| c.has_head);
        let computed = self.run_file_diff(entry, has_head);
        if let Some(cache) = self.cache.as_mut() {
            cache.file_diffs.insert(key, computed.clone());
        }
        computed
    }

    fn cached_commit_diff(&mut self, hash: &str) -> Vec<(String, String)> {
        if let Some(cached) = self.cache.as_ref().and_then(|c| c.commit_diffs.get(hash)) {
            return cached.clone();
        }
        let computed = match self.run_git(
            true,
            &[
                "show",
                "--format=",
                "--no-color",
                "--unified=3",
                "--no-ext-diff",
                hash,
            ],
        ) {
            Ok(out) => classify_diff(&out),
            Err(e) => vec![(format!("show failed: {e}"), "file".to_string())],
        };
        if let Some(cache) = self.cache.as_mut() {
            cache
                .commit_diffs
                .insert(hash.to_string(), computed.clone());
        }
        computed
    }

    fn apply_action(&mut self, kind: &str, arg: &str) {
        let one_line = |s: &str| {
            let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
            flat.chars().take(180).collect::<String>()
        };
        match kind {
            "stage" => {
                match self.toggle_stage(arg) {
                    Ok(msg) => {
                        self.toast = msg;
                        self.toast_error = false;
                    }
                    Err(e) => {
                        self.toast = format!("stage failed: {}", one_line(&e));
                        self.toast_error = true;
                    }
                }
                self.invalidate_cache();
            }
            "unstage" => {
                match self.force_unstage(arg) {
                    Ok(msg) => {
                        self.toast = msg;
                        self.toast_error = false;
                    }
                    Err(e) => {
                        self.toast = format!("unstage failed: {}", one_line(&e));
                        self.toast_error = true;
                    }
                }
                self.invalidate_cache();
            }
            "refresh" => {
                if self.repo_root.is_none() {
                    self.repo_root = resolve_repo_root(&self.start_dir);
                }
                self.invalidate_cache();
                self.toast = "refreshed".to_string();
                self.toast_error = false;
            }
            _ => {}
        }
    }

    fn handle_run_commit(&mut self, args: &[Value]) -> Value {
        let message = arg_str(args, 0).to_string();
        match self.do_commit(&message) {
            Ok(msg) => {
                self.toast = msg.clone();
                self.toast_error = false;
                self.commit_ok = true;
                self.last_commit_failed = false;
                self.invalidate_cache();
                Value::record(vec![Value::Bool(true), Value::str(""), Value::str(&msg)])
            }
            Err(err) => {
                let toast = format!("commit failed: {err}");
                self.toast = toast.clone();
                self.toast_error = true;
                self.commit_ok = false;
                self.last_commit_failed = true;
                Value::record(vec![
                    Value::Bool(false),
                    Value::str(&err),
                    Value::str(&toast),
                ])
            }
        }
    }

    fn snapshot(&mut self, args: &[Value]) -> Value {
        let diff_source = arg_str(args, 0).to_string();
        let file_sel = arg_num(args, 1) as i64;
        let commit_sel = arg_num(args, 2) as i64;
        let filter = arg_str(args, 3).to_string();
        let action_seq = arg_num(args, 4) as i64;
        let action_kind = arg_str(args, 5).to_string();
        let action_arg = arg_str(args, 6).to_string();

        if action_seq != self.last_action {
            self.last_action = action_seq;
            self.apply_action(&action_kind, &action_arg);
        }

        let Some(root) = self.repo_root.clone() else {
            return Value::record(vec![
                Value::str("(no repo)"),
                Value::str(&self.start_dir.to_string_lossy()),
                Value::Number(0.0),
                Value::Number(0.0),
                Value::Number(0.0),
                Value::Number(0.0),
                Value::Number(0.0),
                Value::Number(0.0),
                Value::Number(0.0),
                Value::list(Vec::new()),
                Value::list(Vec::new()),
                Value::str(""),
                Value::str(""),
                Value::list(Vec::new()),
                Value::str("(not a git repository)"),
                Value::str(&self.toast),
                Value::Bool(self.toast_error),
                Value::str(&format!(
                    "Not a git repository: {}",
                    self.start_dir.display()
                )),
                Value::Bool(true),
                Value::Bool(self.commit_ok),
                Value::Bool(self.last_commit_failed),
            ]);
        };

        self.ensure_cache();
        let (branch, status, log) = {
            let cache = self.cache.as_ref().expect("cache populated");
            (
                cache.branch.clone(),
                cache.status.clone(),
                cache.log.clone(),
            )
        };

        let staged = status.iter().filter(|f| staged_active(f.x)).count();
        let unstaged = status.iter().filter(|f| unstaged_active(f.y)).count();
        let untracked = status.iter().filter(|f| f.x == '?' && f.y == '?').count();
        let total_files = status.len();
        let total_commits = log.len();

        let files: Vec<ChangedFile> = status
            .iter()
            .filter(|f| {
                matches_filter(&f.path, &filter)
                    || f.orig_path
                        .as_deref()
                        .is_some_and(|old| matches_filter(old, &filter))
            })
            .cloned()
            .collect();
        let commits: Vec<CommitInfo> = log
            .iter()
            .filter(|c| {
                matches_filter(&c.subject, &filter)
                    || matches_filter(&c.short, &filter)
                    || matches_filter(&c.hash, &filter)
            })
            .cloned()
            .collect();

        let clamped_file_sel = if files.is_empty() {
            0
        } else {
            file_sel.clamp(0, files.len() as i64 - 1) as usize
        };
        let clamped_commit_sel = if commits.is_empty() {
            0
        } else {
            commit_sel.clamp(0, commits.len() as i64 - 1) as usize
        };

        let staged_paths: Vec<String> = status
            .iter()
            .filter(|f| staged_active(f.x))
            .map(ChangedFile::display_path)
            .collect();
        let staged_summary = if staged_paths.is_empty() {
            "(nothing staged — press s on a file)".to_string()
        } else if staged_paths.len() <= 3 {
            format!("staged: {}", staged_paths.join(", "))
        } else {
            format!(
                "staged: {} (+{} more)",
                staged_paths[..3].join(", "),
                staged_paths.len() - 3
            )
        };

        let (diff_title, diff_hint, diff_lines) = if diff_source == "commits" {
            if commits.is_empty() {
                if total_commits == 0 {
                    (
                        "(no commits)".to_string(),
                        "No commits yet — stage files and create one with c.".to_string(),
                        Vec::new(),
                    )
                } else {
                    (
                        "(no matching commits)".to_string(),
                        "No commits match filter — press Esc to clear.".to_string(),
                        Vec::new(),
                    )
                }
            } else {
                let picked = &commits[clamped_commit_sel];
                (
                    format!("{} {}", picked.short, picked.subject),
                    String::new(),
                    self.cached_commit_diff(&picked.hash),
                )
            }
        } else if files.is_empty() {
            if total_files == 0 {
                (
                    "(no changes)".to_string(),
                    "Working tree clean — no staged or unstaged changes.".to_string(),
                    Vec::new(),
                )
            } else {
                (
                    "(no matching files)".to_string(),
                    "No files match filter — press Esc to clear.".to_string(),
                    Vec::new(),
                )
            }
        } else {
            let picked = &files[clamped_file_sel];
            let (title, lines) = self.cached_file_diff(picked);
            (title, String::new(), lines)
        };

        let file_values: Vec<Value> = files
            .iter()
            .map(|f| {
                Value::record(vec![
                    Value::str(&f.path),
                    Value::str(&f.display_path()),
                    Value::str(&badge_for(f.x, f.y)),
                    Value::str(tag_for(f.x, f.y)),
                ])
            })
            .collect();
        let commit_values: Vec<Value> = commits
            .iter()
            .map(|c| {
                Value::record(vec![
                    Value::str(&c.hash),
                    Value::str(&c.short),
                    Value::str(&c.subject),
                ])
            })
            .collect();
        let line_values: Vec<Value> = diff_lines
            .iter()
            .map(|(text, kind)| Value::record(vec![Value::str(text), Value::str(kind)]))
            .collect();

        Value::record(vec![
            Value::str(&branch),
            Value::str(&root.to_string_lossy()),
            Value::Number(staged as f64),
            Value::Number(unstaged as f64),
            Value::Number(untracked as f64),
            Value::Number(total_files as f64),
            Value::Number(total_commits as f64),
            Value::Number(clamped_file_sel as f64),
            Value::Number(clamped_commit_sel as f64),
            Value::list(file_values),
            Value::list(commit_values),
            Value::str(&diff_title),
            Value::str(&diff_hint),
            Value::list(line_values),
            Value::str(&staged_summary),
            Value::str(&self.toast),
            Value::Bool(self.toast_error),
            Value::str(""),
            Value::Bool(false),
            Value::Bool(self.commit_ok),
            Value::Bool(self.last_commit_failed),
        ])
    }
}

impl CallHandler for GitTui {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String> {
        match source {
            "snapshot" => Ok(self.snapshot(args)),
            "runCommit" => Ok(self.handle_run_commit(args)),
            other => Err(format!("unknown git tui source `{other}`")),
        }
    }
}

fn resolve_repo_root(start_dir: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .arg("--no-pager")
        .args(["-c", "core.quotepath=false"])
        .arg("--no-optional-locks")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(start_dir)
        .stdin(Stdio::null())
        .env("GIT_PAGER", "cat")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if root.is_empty() {
        None
    } else {
        Some(PathBuf::from(root))
    }
}

fn format_git_failure(args: &[&str], stdout: &[u8], stderr: &[u8]) -> String {
    let err_clean = compact_lines(&String::from_utf8_lossy(stderr));
    let out_clean = compact_lines(&String::from_utf8_lossy(stdout));
    let combined = match (err_clean.is_empty(), out_clean.is_empty()) {
        (false, false) => format!("{err_clean} | {out_clean}"),
        (false, true) => err_clean,
        (true, false) => out_clean,
        (true, true) => format!("git {} failed", args.join(" ")),
    };
    combined.chars().take(240).collect()
}

fn compact_lines(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn arg_num(args: &[Value], idx: usize) -> f64 {
    match args.get(idx) {
        Some(Value::Number(n)) => *n,
        _ => 0.0,
    }
}

fn arg_str(args: &[Value], idx: usize) -> &str {
    args.get(idx).and_then(Value::as_str).unwrap_or("")
}

fn matches_filter(haystack: &str, needle: &str) -> bool {
    let trimmed = needle.trim();
    if trimmed.is_empty() {
        return true;
    }
    haystack.to_lowercase().contains(&trimmed.to_lowercase())
}

fn parse_porcelain_z(raw: &[u8]) -> Vec<ChangedFile> {
    let mut files = Vec::new();
    let mut parts = raw.split(|&b| b == 0);
    while let Some(rec) = parts.next() {
        if rec.len() < 4 || rec[2] != b' ' {
            continue;
        }
        let x = rec[0] as char;
        let y = rec[1] as char;
        let path = String::from_utf8_lossy(&rec[3..]).into_owned();
        let orig_path = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            parts
                .next()
                .map(|orig| String::from_utf8_lossy(orig).into_owned())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        if path.is_empty() {
            continue;
        }
        files.push(ChangedFile {
            path,
            orig_path,
            x,
            y,
        });
    }
    files
}

fn staged_active(x: char) -> bool {
    x != ' ' && x != '?'
}

fn unstaged_active(y: char) -> bool {
    y != ' ' && y != '?'
}

fn tag_for(x: char, y: char) -> &'static str {
    if x == '?' && y == '?' {
        return "[U]";
    }
    match (staged_active(x), unstaged_active(y)) {
        (true, true) => "[S+U]",
        (true, false) => "[S]",
        (false, true) => "[U]",
        (false, false) => "[=]",
    }
}

fn badge_for(x: char, y: char) -> String {
    if x == '?' && y == '?' {
        return "?".to_string();
    }
    if x == 'R' || y == 'R' {
        return "R".to_string();
    }
    if x == 'C' || y == 'C' {
        return "C".to_string();
    }
    if x == 'A' || y == 'A' {
        return "A".to_string();
    }
    if x == 'D' || y == 'D' {
        return "D".to_string();
    }
    if x == 'M' || y == 'M' {
        return "M".to_string();
    }
    if x != ' ' {
        return x.to_string();
    }
    if y != ' ' {
        return y.to_string();
    }
    "=".to_string()
}

fn classify_line(line: &str) -> &'static str {
    if line.starts_with("=== ")
        || line.starts_with("diff --git")
        || line.starts_with("index ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("commit ")
        || line.starts_with("Binary ")
        || line.starts_with("Submodule ")
        || line.starts_with("rename ")
        || line.starts_with("copy ")
        || line.starts_with("similarity ")
        || line.starts_with("new file ")
        || line.starts_with("deleted file ")
    {
        return "file";
    }
    if line.starts_with("@@") {
        return "hunk";
    }
    if line.starts_with('+') {
        return "add";
    }
    if line.starts_with('-') {
        return "del";
    }
    "ctx"
}

fn truncate_diff_lines(mut lines: Vec<(String, String)>) -> Vec<(String, String)> {
    if lines.len() > MAX_DIFF_LINES {
        let omitted = lines.len() - MAX_DIFF_LINES;
        lines.truncate(MAX_DIFF_LINES);
        lines.push((
            format!("... ({omitted} more lines omitted)"),
            "ctx".to_string(),
        ));
    }
    lines
}

fn classify_diff(out: &str) -> Vec<(String, String)> {
    let mut lines = Vec::new();
    let mut total = 0usize;
    for line in out.lines() {
        total += 1;
        if lines.len() < MAX_DIFF_LINES {
            let kind = classify_line(line);
            lines.push((line.to_string(), kind.to_string()));
        }
    }
    if total > MAX_DIFF_LINES {
        lines.push((
            format!("... ({} more lines omitted)", total - MAX_DIFF_LINES),
            "ctx".to_string(),
        ));
    }
    lines
}

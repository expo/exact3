//! Headless `vt100` verification of `apps/tui-git` against a real isolated
//! temporary git repo (created, mutated, committed, and removed by the test).

use exact_terminal::{After, Key, Mode, Vt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use tui_git::{terminal_contract_path, terminal_links, GitTui};

static REPO_SEQ: AtomicUsize = AtomicUsize::new(0);

/// Isolated git repo removed on drop, even when an assertion fails.
struct TempRepo {
    path: PathBuf,
}

impl TempRepo {
    fn make(tag: &str) -> Self {
        let n = REPO_SEQ.fetch_add(1, Ordering::SeqCst);
        let path =
            std::env::temp_dir().join(format!("tui-git-test-{}-{}-{}", std::process::id(), tag, n));
        if path.exists() {
            std::fs::remove_dir_all(&path).expect("clear stale temp repo");
        }
        std::fs::create_dir_all(&path).expect("create temp repo dir");
        let repo = Self { path };
        repo.git(&["init", "-b", "main"]);
        repo.git(&["config", "user.name", "tui-git-test"]);
        repo.git(&["config", "user.email", "tui-git-test@example.com"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.path)
            .args(args)
            .env("GIT_PAGER", "cat")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn commit_all(&self, message: &str) {
        self.git(&[
            "-c",
            "user.name=tui-git-test",
            "-c",
            "user.email=tui-git-test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            message,
        ]);
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.path.join(name), content).expect("write repo file");
    }

    /// a.txt (30 lines, committed twice), b.txt untracked, a.txt modified.
    fn seed(&self) {
        let first: String = (1..=30).map(|n| format!("alpha {n:02}\n")).collect();
        self.write("a.txt", &first);
        self.git(&["add", "--", "a.txt"]);
        self.commit_all("first commit");
        let second: String = (1..=30).map(|n| format!("beta {n:02}\n")).collect();
        self.write("a.txt", &second);
        self.write("c.txt", "one\ntwo\nthree\nfour\nfive\n");
        self.git(&["add", "--", "a.txt", "c.txt"]);
        self.commit_all("second commit");
        let local: String = (1..=30).map(|n| format!("LOCAL {n:02}\n")).collect();
        self.write("a.txt", &local);
        self.write("b.txt", "brand new file\n");
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn boot(repo: &Path, cols: usize, rows: usize) -> terminal_links::TerminalHost<GitTui, ()> {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/tui-git/terminal.contract failed: {errs:?}"));
    terminal_links::boot(
        plan,
        "/",
        GitTui::starting_at(repo.to_path_buf()),
        (),
        Mode::Fullscreen,
        cols,
        rows,
    )
    .expect("boot apps/tui-git on CoreEngine")
}

fn send(host: &mut terminal_links::TerminalHost<GitTui, ()>, keys: &[Key]) -> After {
    let mut after = After::Continue;
    for k in keys {
        after = host.handle_key(k.clone()).expect("handle_key");
        if after == After::Quit {
            return after;
        }
    }
    after
}

fn type_str(host: &mut terminal_links::TerminalHost<GitTui, ()>, s: &str) -> After {
    send(host, &s.chars().map(Key::Char).collect::<Vec<_>>())
}

#[test]
fn git_tui_boots_with_branch_files_counts_and_diff() {
    let repo = TempRepo::make("boot");
    repo.seed();
    let mut host = boot(&repo.path, 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(
        screen.contains("tui-git") && screen.contains("main"),
        "header shows brand and branch:\n{screen}"
    );
    assert!(
        screen.contains("a.txt") && screen.contains("b.txt"),
        "changed files listed:\n{screen}"
    );
    assert!(
        screen.contains("S:0") && screen.contains("U:1") && screen.contains("?:1"),
        "staged/unstaged/untracked counts:\n{screen}"
    );
    assert!(
        screen.contains("[1] Files"),
        "active pane indicator:\n{screen}"
    );
    assert!(
        screen.contains("HEAD -- a.txt"),
        "diff of selected file rendered:\n{screen}"
    );
    assert!(
        vt.ansi().contains("\u{1b}["),
        "diff output carries SGR colors"
    );
    assert!(screen.contains("[q]Quit"), "footer quit armed:\n{screen}");
}

#[test]
fn git_tui_stage_unstage_toggle_with_s() {
    let repo = TempRepo::make("stage");
    repo.seed();
    let mut host = boot(&repo.path, 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("[U]"),
        "a.txt starts unstaged:\n{}",
        vt.text(false)
    );

    send(&mut host, &[Key::Char('s')]);
    vt.render(&mut host);
    let staged = vt.text(false);
    assert!(
        staged.contains("[S]") && staged.contains("staged a.txt"),
        "s stages the selected file:\n{staged}"
    );
    let cached = repo.git(&["diff", "--cached", "--name-only"]);
    assert!(
        cached.trim() == "a.txt",
        "git confirms a.txt staged, got: {cached:?}"
    );

    // Second toggle through the footer button press path.
    let btn = host.find_by_test_id("btn-stage").expect("stage button");
    host.press_node(btn).expect("press stage");
    vt.render(&mut host);
    let unstaged = vt.text(false);
    assert!(
        unstaged.contains("[U]"),
        "second toggle unstages again:\n{unstaged}"
    );
    let cached = repo.git(&["diff", "--cached", "--name-only"]);
    assert!(
        cached.trim().is_empty(),
        "git confirms nothing staged, got: {cached:?}"
    );
}

#[test]
fn git_tui_commits_pane_and_commit_diff_scroll() {
    let repo = TempRepo::make("commits");
    repo.seed();
    let mut host = boot(&repo.path, 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    send(&mut host, &[Key::Char('2')]);
    vt.render(&mut host);
    let log_screen = vt.text(false);
    assert!(
        log_screen.contains("[2] Commits"),
        "pane indicator follows 2:\n{log_screen}"
    );
    assert!(
        log_screen.contains("second commit") && log_screen.contains("first commit"),
        "commit subjects listed:\n{log_screen}"
    );
    assert!(
        log_screen.contains("diff --git a/a.txt b/a.txt") && log_screen.contains("-alpha 01"),
        "selected commit diff rendered:\n{log_screen}"
    );

    // The second-commit diff rewrites 30 lines, so PageDown must scroll it.
    let top = vt.text(false);
    send(&mut host, &[Key::Named("PageDown")]);
    vt.render(&mut host);
    let scrolled = vt.text(false);
    assert_ne!(scrolled, top, "PageDown scrolls the commit diff");
    send(&mut host, &[Key::Char('1')]);
    send(&mut host, &[Key::Char('3')]);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("[3] Diff"),
        "3 focuses the diff pane:\n{}",
        vt.text(false)
    );
    send(&mut host, &[Key::Named("PageDown")]);
    vt.render(&mut host);
    let diff_scrolled = vt.text(false);
    send(&mut host, &[Key::Char('g')]);
    vt.render(&mut host);
    assert_ne!(
        diff_scrolled,
        vt.text(false),
        "g returns the diff to the top"
    );
    send(&mut host, &[Key::Char('q')]);
}

#[test]
fn git_tui_commit_modal_creates_a_real_commit() {
    let repo = TempRepo::make("commit");
    repo.seed();
    let mut host = boot(&repo.path, 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Stage a.txt, open the commit dialog, reject the empty message first.
    send(&mut host, &[Key::Char('s')]);
    send(&mut host, &[Key::Char('c')]);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Commit staged changes"),
        "commit dialog opens:\n{}",
        vt.text(false)
    );
    assert!(
        vt.text(false).contains("a.txt"),
        "dialog summarizes staged files:\n{}",
        vt.text(false)
    );
    send(&mut host, &[Key::Named("Enter")]);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Write a commit message first"),
        "empty message refused:\n{}",
        vt.text(false)
    );

    // Type a message with a Backspace fix, then commit with Enter.
    type_str(&mut host, "ship it!");
    send(&mut host, &[Key::Named("Backspace")]);
    send(&mut host, &[Key::Named("Enter")]);
    vt.render(&mut host);
    let subject = repo.git(&["log", "-1", "--format=%s"]);
    assert_eq!(subject.trim(), "ship it", "git records the typed message");
    let done = vt.text(false);
    assert!(
        done.contains("ship it") && done.contains("committed"),
        "new commit visible with toast:\n{done}"
    );
    assert!(
        !done.contains("Commit staged changes"),
        "dialog closed after commit:\n{done}"
    );
}

#[test]
fn git_tui_filter_filters_and_escape_clears() {
    let repo = TempRepo::make("filter");
    repo.seed();
    let mut host = boot(&repo.path, 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    send(&mut host, &[Key::Char('/')]);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Filter:"),
        "filter bar opens with /:\n{}",
        vt.text(false)
    );
    let input = host.find_by_test_id("filter-input").expect("filter input");
    host.set_field_text(input, "b.txt".into())
        .expect("type filter");
    vt.render(&mut host);
    let filtered = vt.text(false);
    assert!(
        filtered.contains("b.txt"),
        "filter keeps the match:\n{filtered}"
    );
    assert!(
        !filtered.contains("a.txt"),
        "filter hides the rest:\n{filtered}"
    );

    send(&mut host, &[Key::Named("Escape")]);
    vt.render(&mut host);
    let cleared = vt.text(false);
    assert!(
        cleared.contains("a.txt") && cleared.contains("b.txt"),
        "Escape clears the filter:\n{cleared}"
    );
    assert!(
        !cleared.contains("Filter:"),
        "filter bar closes:\n{cleared}"
    );
}

#[test]
fn git_tui_help_narrow_resize_and_quit() {
    let repo = TempRepo::make("narrow");
    repo.seed();
    let mut host = boot(&repo.path, 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    send(&mut host, &[Key::Char('?')]);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("tui-git keys"),
        "help dialog opens:\n{}",
        vt.text(false)
    );
    send(&mut host, &[Key::Named("Escape")]);
    vt.render(&mut host);
    assert!(
        !vt.text(false).contains("tui-git keys"),
        "Escape closes help:\n{}",
        vt.text(false)
    );

    send(&mut host, &[Key::Char('r')]);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("refreshed"),
        "r refreshes:\n{}",
        vt.text(false)
    );

    host.resize(72, 18).expect("resize narrow");
    let mut vt_narrow = Vt::new(&host);
    vt_narrow.render(&mut host);
    let narrow = vt_narrow.text(false);
    assert!(
        narrow.contains("[q]Quit"),
        "narrow 72-col footer still shows [q]Quit:\n{narrow}"
    );
    let after = send(&mut host, &[Key::Char('q')]);
    assert_eq!(after, After::Quit, "q quits cleanly via close()");
}

#[test]
fn git_tui_outside_a_repo_shows_an_error() {
    let dir = std::env::temp_dir().join(format!(
        "tui-git-test-{}-notrepo-{}",
        std::process::id(),
        REPO_SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("clear stale dir");
    }
    std::fs::create_dir_all(&dir).expect("create plain dir");
    let mut host = boot(&dir, 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(
        screen.contains("Not a git repository"),
        "graceful outside-repo error:\n{screen}"
    );
    let after = send(&mut host, &[Key::Char('q')]);
    assert_eq!(after, After::Quit, "q quits from the error screen");
    std::fs::remove_dir_all(&dir).expect("remove plain dir");
}

#[test]
fn git_tui_unstage_rename_unstages_both_old_and_new() {
    let repo = TempRepo::make("rename-unstage");
    repo.seed();
    repo.git(&["checkout", "--", "a.txt"]);
    std::fs::remove_file(repo.path.join("b.txt")).expect("remove b.txt");
    repo.git(&["mv", "c.txt", "c-renamed.txt"]);

    let mut host = boot(&repo.path, 120, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let initial = vt.text(false);
    assert!(
        initial.contains("c.txt -> c-renamed.txt") && initial.contains("[S]"),
        "staged rename displayed with [S]:\n{initial}"
    );

    send(&mut host, &[Key::Char('s')]);
    vt.render(&mut host);
    let cached = repo.git(&["diff", "--cached", "--name-only"]);
    assert!(
        cached.trim().is_empty(),
        "unstaging rename leaves nothing staged (no leftover D old), got: {cached:?}"
    );
    let status = repo.git(&["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
    assert!(
        !status.contains("D  c.txt"),
        "old path must not remain staged as deleted, got: {status:?}"
    );
}

#[test]
fn git_tui_mm_file_shows_both_diffs_when_reverted_and_stages_unstaged_on_s() {
    let repo = TempRepo::make("mm-reverted");
    repo.seed();
    repo.git(&["checkout", "--", "a.txt"]);
    // Stage a change to c.txt (short 5-line file), then revert worktree to HEAD -> MM with empty `git diff HEAD`.
    repo.write("c.txt", "one\ntwo\nSTAGED_ONLY_MARKER\nfour\nfive\n");
    repo.git(&["add", "--", "c.txt"]);
    repo.write("c.txt", "one\ntwo\nthree\nfour\nfive\n");

    let mut host = boot(&repo.path, 120, 34);
    let mut vt = Vt::new(&host);
    // Files sorted: b.txt (0), c.txt (1). Select c.txt.
    send(&mut host, &[Key::Char('j')]);
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(screen.contains("[S+U]"), "MM file tagged [S+U]:\n{screen}");
    assert!(
        screen.contains("=== Staged (index vs HEAD) ===")
            && screen.contains("STAGED_ONLY_MARKER")
            && screen.contains("=== Unstaged (worktree vs index) ==="),
        "MM file displays both staged and unstaged sections even when worktree reverts staged edit:\n{screen}"
    );

    // Now test normal MM: staged hunk + additional worktree edit; pressing s must stage worktree edit.
    repo.write("c.txt", "one\ntwo\nSTAGE_PART\nfour\nfive\n");
    repo.git(&["add", "--", "c.txt"]);
    repo.write("c.txt", "one\ntwo\nSTAGE_PART\nWORK_PART\nfive\n");
    send(&mut host, &[Key::Char('r')]);
    vt.render(&mut host);
    let before = vt.text(false);
    assert!(
        before.contains("STAGE_PART") && before.contains("WORK_PART"),
        "c.txt shows both staged and unstaged hunks:\n{before}"
    );

    send(&mut host, &[Key::Char('s')]);
    vt.render(&mut host);
    let cached_c = repo.git(&["diff", "--cached", "--", "c.txt"]);
    assert!(
        cached_c.contains("+STAGE_PART") && cached_c.contains("+WORK_PART"),
        "pressing s on MM stages unstaged worktree hunks without losing staged work:\n{cached_c}"
    );
    let unstaged_c = repo.git(&["diff", "--", "c.txt"]);
    assert!(
        unstaged_c.trim().is_empty(),
        "no unstaged diff remains on c.txt after staging MM:\n{unstaged_c}"
    );

    // Second s on purely staged [S] file unstages it.
    send(&mut host, &[Key::Char('s')]);
    vt.render(&mut host);
    let cached_after = repo.git(&["diff", "--cached", "--name-only", "--", "c.txt"]);
    assert!(
        cached_after.trim().is_empty(),
        "second s on purely staged c.txt unstages it, got: {cached_after:?}"
    );
}

#[test]
fn git_tui_unborn_head_stage_preview_and_unstage() {
    let repo = TempRepo::make("unborn");
    repo.git(&["config", "user.name", "tui-git-test"]);
    repo.git(&["config", "user.email", "tui-git-test@example.com"]);
    repo.git(&["config", "commit.gpgsign", "false"]);
    repo.write("first.txt", "hello unborn\nsecond line\n");

    let mut host = boot(&repo.path, 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let initial = vt.text(false);
    assert!(
        initial.contains("first.txt") && initial.contains("+hello unborn"),
        "unborn repo previews untracked file:\n{initial}"
    );
    assert!(
        initial.contains("(no commits)"),
        "unborn repo shows (no commits):\n{initial}"
    );

    // Stage on unborn HEAD -> preview uses `git diff --cached` cleanly.
    send(&mut host, &[Key::Char('s')]);
    vt.render(&mut host);
    let staged = vt.text(false);
    assert!(
        staged.contains("[S]")
            && staged.contains("+hello unborn")
            && !staged.contains("diff failed"),
        "staged diff on unborn HEAD succeeds without error:\n{staged}"
    );

    // Unstage on unborn HEAD -> uses `git rm --cached`, preserving worktree file.
    send(&mut host, &[Key::Char('s')]);
    vt.render(&mut host);
    let unstaged = vt.text(false);
    assert!(
        unstaged.contains("[U]") && unstaged.contains("unstaged first.txt"),
        "unstage on unborn HEAD succeeds:\n{unstaged}"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path.join("first.txt")).expect("worktree file kept"),
        "hello unborn\nsecond line\n",
        "unstage on unborn HEAD must not delete worktree file"
    );
    let cached = repo.git(&["diff", "--cached", "--name-only"]);
    assert!(
        cached.trim().is_empty(),
        "nothing remains staged after unborn unstage, got: {cached:?}"
    );
}

#[test]
fn git_tui_non_ascii_filename_preview_and_stage() {
    let repo = TempRepo::make("non-ascii");
    repo.seed();
    repo.git(&["checkout", "--", "a.txt"]);
    std::fs::remove_file(repo.path.join("b.txt")).expect("remove b.txt");
    repo.write("é space.txt", "café line\n");
    repo.write("über file.txt", "umlaut line\n");

    let mut host = boot(&repo.path, 110, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(
        screen.contains("é space.txt") && screen.contains("über file.txt"),
        "decoded UTF-8 filenames displayed without octal escapes:\n{screen}"
    );
    assert!(
        screen.contains("+café line") || screen.contains("+umlaut line"),
        "non-ASCII file content previewed:\n{screen}"
    );

    send(&mut host, &[Key::Char('s')]);
    vt.render(&mut host);
    let after = vt.text(false);
    assert!(
        after.contains("[S]") && !after.contains("stage failed"),
        "staging non-ASCII filename succeeds:\n{after}"
    );
    let cached = repo.git(&[
        "-c",
        "core.quotepath=false",
        "diff",
        "--cached",
        "--name-only",
    ]);
    assert!(
        cached.contains("é space.txt") || cached.contains("über file.txt"),
        "git confirms non-ASCII file staged, got: {cached:?}"
    );
}

#[test]
fn git_tui_subdirectory_startup_previews_and_stages() {
    let repo = TempRepo::make("subdir");
    repo.seed();
    let sub = repo.path.join("nested").join("deep");
    std::fs::create_dir_all(&sub).expect("create nested subdir");
    repo.write("nested/deep/note.txt", "inside subdir\n");

    let mut host = boot(&sub, 110, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(
        screen.contains("a.txt") && screen.contains("nested/deep/note.txt"),
        "subdirectory startup lists repo-root-relative files including expanded untracked dirs:\n{screen}"
    );
    assert!(
        screen.contains("diff --git a/a.txt b/a.txt")
            && screen.contains("-beta 01")
            && !screen.contains("diff failed"),
        "root file diff previews cleanly from subdir:\n{screen}"
    );

    // Move to nested/deep/note.txt (index 2: a.txt, b.txt, nested/deep/note.txt) and preview + stage.
    send(&mut host, &[Key::Char('j'), Key::Char('j')]);
    vt.render(&mut host);
    let note_screen = vt.text(false);
    assert!(
        note_screen.contains("+inside subdir"),
        "untracked file inside subdir previews cleanly:\n{note_screen}"
    );
    send(&mut host, &[Key::Char('s')]);
    vt.render(&mut host);
    let cached = repo.git(&["diff", "--cached", "--name-only"]);
    assert_eq!(
        cached.trim(),
        "nested/deep/note.txt",
        "staging from subdir stages exact repo-root path"
    );
}

#[test]
fn git_tui_focusing_diff_pane_preserves_commit_patch() {
    let repo = TempRepo::make("diff-source");
    repo.seed();
    let mut host = boot(&repo.path, 110, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Switch to pane 2 (Commits) and confirm commit diff is active.
    send(&mut host, &[Key::Char('2')]);
    vt.render(&mut host);
    let commits_view = vt.text(false);
    assert!(
        commits_view.contains("second commit") && commits_view.contains("-alpha 01"),
        "pane 2 shows selected commit patch:\n{commits_view}"
    );

    // Switch to pane 3 (Diff) via '3': commit patch MUST remain displayed.
    send(&mut host, &[Key::Char('3')]);
    vt.render(&mut host);
    let diff_view = vt.text(false);
    assert!(
        diff_view.contains("[3] Diff")
            && diff_view.contains("second commit")
            && diff_view.contains("-alpha 01"),
        "focusing pane 3 via '3' preserves commit patch:\n{diff_view}"
    );

    // Scroll commit patch in pane 3 with PageDown.
    send(&mut host, &[Key::Named("PageDown")]);
    vt.render(&mut host);
    let scrolled = vt.text(false);
    assert_ne!(
        scrolled, diff_view,
        "PageDown scrolls commit patch in pane 3"
    );
    assert!(
        scrolled.contains("second commit"),
        "commit title stays pinned while scrolling in pane 3:\n{scrolled}"
    );

    // Return to pane 2 and press Tab -> pane 3 MUST also preserve commit patch.
    send(&mut host, &[Key::Char('2'), Key::Named("Tab")]);
    vt.render(&mut host);
    let tab_view = vt.text(false);
    assert!(
        tab_view.contains("[3] Diff") && tab_view.contains("second commit"),
        "Tab from pane 2 to pane 3 preserves commit patch:\n{tab_view}"
    );
}

#[test]
fn git_tui_filter_uses_cache_and_shows_no_matches_not_clean() {
    let repo = TempRepo::make("filter-cache");
    repo.seed();
    // Add a >1000-line untracked file to check shared truncation marker too.
    let big: String = (1..=1025).map(|n| format!("line {n}\n")).collect();
    repo.write("z-big.txt", &big);

    let mut host = boot(&repo.path, 110, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let status_calls_before = host.calls_mut().status_log_calls();
    let git_calls_before = host.calls_mut().git_calls();

    // Type a filter that matches nothing; must launch ZERO extra git calls.
    send(&mut host, &[Key::Char('/')]);
    let input = host.find_by_test_id("filter-input").expect("filter input");
    host.set_field_text(input, "z".into()).expect("filter z");
    host.set_field_text(input, "zz".into()).expect("filter zz");
    host.set_field_text(input, "zzz-nomatch".into())
        .expect("filter nomatch");
    vt.render(&mut host);

    assert_eq!(
        host.calls_mut().status_log_calls(),
        status_calls_before,
        "filtering must not re-run git status or git log"
    );
    assert_eq!(
        host.calls_mut().git_calls(),
        git_calls_before,
        "filtering to no matches must launch zero extra git subprocesses"
    );

    let miss = vt.text(false);
    assert!(
        miss.contains("No files match filter")
            && miss.contains("(no matching commits)")
            && !miss.contains("Working tree clean"),
        "filter miss must say 'No files match filter' and '(no matching commits)', not 'Working tree clean':\n{miss}"
    );

    // Filter to z-big.txt and scroll to bottom to check shared truncation marker.
    host.set_field_text(input, "z-big".into())
        .expect("filter z-big");
    send(&mut host, &[Key::Named("Enter")]);
    send(&mut host, &[Key::Char('3'), Key::Named("Shift+G")]);
    vt.render(&mut host);
    let big_tail = vt.text(false);
    assert!(
        big_tail.contains("more lines omitted)"),
        "untracked file >1000 lines shares truncation marker:\n{big_tail}"
    );
}

#[test]
fn git_tui_commit_dialog_reopens_refuses_empty_staged_and_preserves_failed_draft() {
    // First confirm 'c' is ignored outside a git repo.
    let plain = std::env::temp_dir().join(format!(
        "tui-git-test-{}-notrepo-commit-{}",
        std::process::id(),
        REPO_SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    if plain.exists() {
        std::fs::remove_dir_all(&plain).expect("clear stale plain dir");
    }
    std::fs::create_dir_all(&plain).expect("create plain dir");
    {
        let mut host = boot(&plain, 100, 30);
        let mut vt = Vt::new(&host);
        vt.render(&mut host);
        send(&mut host, &[Key::Char('c')]);
        vt.render(&mut host);
        assert!(
            !vt.text(false).contains("Commit staged changes"),
            "c must not open commit dialog outside a git repo:\n{}",
            vt.text(false)
        );
    }
    std::fs::remove_dir_all(&plain).expect("remove plain dir");

    // Inside a real repo: test 0-staged refusal, failed hook preserving draft, retry, reopen, and fileSel clamp.
    let repo = TempRepo::make("commit-errors");
    repo.seed();
    repo.git(&["config", "user.name", "tui-git-test"]);
    repo.git(&["config", "user.email", "tui-git-test@example.com"]);
    repo.git(&["config", "commit.gpgsign", "false"]);

    let mut host = boot(&repo.path, 110, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // 0 files staged: open commit dialog, type draft, press Enter -> stays open, draft kept, error shown.
    send(&mut host, &[Key::Char('c')]);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Nothing staged to commit"),
        "0 staged files shows inline error:\n{}",
        vt.text(false)
    );
    type_str(&mut host, "keep unstaged draft");
    send(&mut host, &[Key::Named("Enter")]);
    vt.render(&mut host);
    let refused = vt.text(false);
    assert!(
        refused.contains("Commit staged changes")
            && refused.contains("Nothing staged to commit")
            && refused.contains("keep unstaged draft"),
        "0 staged submit keeps dialog open and preserves draft:\n{refused}"
    );
    send(&mut host, &[Key::Named("Escape")]);
    vt.render(&mut host);
    assert!(
        !vt.text(false).contains("Commit staged changes"),
        "Esc closes commit dialog"
    );

    // Select last file (b.txt at index 1), stage it, install failing pre-commit hook.
    send(&mut host, &[Key::Char('j'), Key::Char('s')]);
    let hook = repo.path.join(".git").join("hooks").join("pre-commit");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho \"hook rejected commit\" >&2\nexit 1\n",
    )
    .expect("write failing hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x hook");
    }

    // Reopen commit dialog after Escape, type message, submit -> fails, keeps dialog open & draft intact!
    send(&mut host, &[Key::Char('c')]);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Commit staged changes"),
        "commit dialog reopens cleanly after dismiss:\n{}",
        vt.text(false)
    );
    type_str(&mut host, "preserved draft msg");
    send(&mut host, &[Key::Named("Enter")]);
    vt.render(&mut host);
    let failed = vt.text(false);
    assert!(
        failed.contains("Commit staged changes")
            && failed.contains("hook rejected commit")
            && failed.contains("preserved draft msg"),
        "failed git commit preserves draft, keeps dialog open, and shows git error:\n{failed}"
    );

    // Remove hook and press Enter WITHOUT retyping the draft -> commits cleanly and clamps fileSel!
    std::fs::remove_file(&hook).expect("remove hook");
    send(&mut host, &[Key::Named("Enter")]);
    vt.render(&mut host);
    let committed = vt.text(false);
    assert!(
        !committed.contains("Commit staged changes") && committed.contains("preserved draft msg"),
        "retry with preserved draft commits and closes dialog:\n{committed}"
    );
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]).trim(),
        "preserved draft msg"
    );

    // Only a.txt remains at index 0 (was at index 1 before commit); pressing s MUST stage a.txt (clamped fileSel).
    send(&mut host, &[Key::Char('s')]);
    vt.render(&mut host);
    let cached = repo.git(&["diff", "--cached", "--name-only"]);
    assert_eq!(
        cached.trim(),
        "a.txt",
        "clamped fileSel after commit lets s stage remaining file a.txt"
    );

    // Reopen commit dialog after a successful commit.
    send(&mut host, &[Key::Char('c')]);
    vt.render(&mut host);
    let reopened = vt.text(false);
    assert!(
        reopened.contains("Commit staged changes") && reopened.contains("a.txt"),
        "commit dialog reopens cleanly after commit:\n{reopened}"
    );
}

#[test]
fn git_tui_wrap_toggle_and_compact_dialogs_at_60x14() {
    let repo = TempRepo::make("wrap-narrow");
    repo.seed();
    repo.git(&["checkout", "--", "a.txt"]);
    std::fs::remove_file(repo.path.join("b.txt")).expect("remove b.txt");
    let long_line = format!(
        "one\n{}RIGHT_END_MARKER\nthree\nfour\nfive\n",
        "x".repeat(120)
    );
    repo.write("c.txt", &long_line);

    // 80x24 is < 90 cols (< 720 px) -> narrow sidebar + wrapped diff by default.
    let mut host = boot(&repo.path, 80, 24);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let wide_diff = vt.text(false);
    assert!(
        host.find_by_test_id("sidebar-narrow").is_some(),
        "80-col terminal activates narrow breakpoint (< 720 px)"
    );
    assert!(
        wide_diff.contains("RIGHT_END_MARKER") && wide_diff.contains("[wrap]"),
        "long diff line wraps by default so right marker is visible:\n{wide_diff}"
    );

    // Toggle wrap off with w, then back on.
    send(&mut host, &[Key::Char('w')]);
    vt.render(&mut host);
    let nowrap = vt.text(false);
    assert!(
        nowrap.contains("[nowrap]") && !nowrap.contains("RIGHT_END_MARKER"),
        "w toggles diff wrapping off:\n{nowrap}"
    );
    send(&mut host, &[Key::Char('w')]);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("RIGHT_END_MARKER"),
        "second w restores wrapping"
    );

    // Resize to compact 60x14 and confirm Help & Commit dialogs keep title and action buttons.
    host.resize(60, 14).expect("resize 60x14");
    let mut vt_small = Vt::new(&host);
    send(&mut host, &[Key::Char('?')]);
    vt_small.render(&mut host);
    let help_small = vt_small.text(false);
    assert!(
        help_small.contains("tui-git keys") && help_small.contains("[Esc] Close"),
        "help dialog keeps title and close button at 60x14:\n{help_small}"
    );
    send(&mut host, &[Key::Named("Escape")]);

    send(&mut host, &[Key::Char('s'), Key::Char('c')]);
    vt_small.render(&mut host);
    let commit_small = vt_small.text(false);
    assert!(
        commit_small.contains("Commit staged changes")
            && commit_small.contains("[Enter] Commit")
            && commit_small.contains("[Esc] Cancel"),
        "commit dialog keeps title and action buttons at 60x14:\n{commit_small}"
    );
}

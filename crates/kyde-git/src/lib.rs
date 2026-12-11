#![deny(missing_docs)]
//! Git layer. Shells out to the `git` binary on a background-friendly API,
//! exactly like Zed's `crates/git` (no libgit2). Pure Rust — compiles standalone.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};

/// GitHub issues / pull requests via the `gh` CLI (the Agents view's Issues + PRs tabs).
pub mod github;
/// Commit-graph lane layout for the History log.
pub mod graph;

/// Everything `kyde-git` can fail with. Each variant carries the context needed to act on it
/// — the offending path, the git command + its stderr, or the underlying I/O error + what we
/// were doing. (Library crate → typed errors via `thiserror`, never `anyhow`.)
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    /// `path` is not inside a git working tree.
    #[error("not a git repository")]
    NotARepository,
    /// File contains a NUL byte, so it can't be shown/edited as text.
    #[error("binary file: {0:?}")]
    BinaryFile(PathBuf),
    /// File bytes are not valid UTF-8.
    #[error("file is not valid UTF-8: {0:?}")]
    NotUtf8(PathBuf),
    /// A rename/move would clobber this existing destination.
    #[error("{0:?} already exists")]
    AlreadyExists(PathBuf),
    /// A branch/ref name was empty after trimming.
    #[error("empty branch name")]
    EmptyBranchName,
    /// A branch/ref name git would misread as a flag (leading `-`) or otherwise reject.
    #[error("invalid branch name: {0:?}")]
    InvalidBranchName(String),
    /// A push was rejected because the remote advanced, and the rebase-and-retry recovery
    /// itself failed (carries the rebase error so the user can resolve it manually).
    #[error("remote has changes that conflict with yours — pull and resolve them manually ({0})")]
    RemoteConflict(String),
    /// A git subprocess ran but exited non-zero. `command` is the argv; `stderr` is git's own.
    #[error("git {command} failed: {stderr}")]
    Command {
        /// The git argv that was run (debug-formatted).
        command: String,
        /// git's captured stderr.
        stderr: String,
    },
    /// An I/O or process-spawn error, tagged with the operation (and path, where relevant).
    #[error("{operation}: {source}")]
    Io {
        /// What we were doing (e.g. `"reading <path>"`, `"running git [...]"`).
        operation: String,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The GitHub CLI (`gh`) isn't installed — not on `PATH` nor in the usual spots.
    #[error("GitHub CLI not found — install it (brew install gh), then gh auth login")]
    GhMissing,
    /// A tool's JSON output didn't parse (e.g. `gh … --json`).
    #[error("parsing {what}: {source}")]
    Json {
        /// What was being parsed.
        what: String,
        /// The parse error.
        #[source]
        source: serde_json::Error,
    },
    /// A worktree can't be removed while another worktree lives inside its folder (Claude
    /// Code's `EnterWorktree` nests them in `.claude/worktrees/`) — deleting the folder would
    /// take that checkout, uncommitted work and all, with it.
    #[error("worktree {0:?} is inside it — remove that one first")]
    NestedWorktree(PathBuf),
    /// Writing this repo path would land outside the repository, through a symlink in it.
    #[error("{0:?} links outside the repository — Kyde won't write there")]
    OutsideRepo(PathBuf),
}

/// Result alias for every fallible `kyde-git` operation.
pub type Result<T> = std::result::Result<T, GitError>;

/// Most untracked files [`Repo::status`] lists (every tracked change is always listed).
pub const UNTRACKED_CAP: usize = 10_000;

/// Build an [`GitError::Io`] from an operation description + the underlying I/O error.
pub(crate) fn io_err(operation: impl Into<String>) -> impl FnOnce(std::io::Error) -> GitError {
    move |source| GitError::Io {
        operation: operation.into(),
        source,
    }
}

/// A file's working-tree status (the `XY` codes from `git status --porcelain`, collapsed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    /// Newly added (staged) file.
    Added,
    /// Tracked file with content changes.
    Modified,
    /// Tracked file removed.
    Deleted,
    /// File moved/renamed.
    Renamed,
    /// New file not yet tracked by git.
    Untracked,
    /// File with a merge conflict.
    Conflict,
}

/// A changed file in the working tree: its repo-relative path + status.
#[derive(Debug, Clone)]
pub struct ChangedFile {
    /// Repo-relative path of the file.
    pub path: PathBuf,
    /// The path it was renamed (or copied) from — set by `diff_files` for a paired rename,
    /// so the two sides of its diff read their own names. `None` otherwise.
    pub old_path: Option<PathBuf>,
    /// The file's working-tree status.
    pub status: FileStatus,
}

/// One entry in the git log (history view).
#[derive(Debug, Clone)]
pub struct Commit {
    /// Full commit hash.
    pub hash: String,
    /// Abbreviated commit hash.
    pub short: String,
    /// Author name.
    pub author: String,
    /// Relative date string (`git log --date=relative`), e.g. "2 hours ago".
    pub date: String,
    /// Commit subject (first line of the message).
    pub subject: String,
    /// Decoration refs (`%D`): e.g. "HEAD -> main, origin/main, tag: v1". Empty if none.
    pub refs: String,
    /// Parent hashes — rewritten to the logged path's simplified history when the log is
    /// path-scoped, so the graph connects the commits actually listed (in a
    /// [`Repo::file_log`], the next older commit listed).
    pub parents: Vec<String>,
    /// [`Repo::file_log`] only: the followed file's name(s) in this commit — its name here,
    /// led by its previous one where this commit renamed it. Empty in any other log.
    pub paths: Vec<PathBuf>,
}

/// One working tree of a repository (`git worktree list`): the main checkout or a
/// linked worktree. Bare and prunable entries are filtered out by [`Repo::worktrees`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// Absolute path of the worktree's root.
    pub path: PathBuf,
    /// Checked-out branch (short name), or `None` when HEAD is detached.
    pub branch: Option<String>,
    /// The worktree's HEAD commit hash.
    pub head: String,
    /// Whether this is the main worktree (always listed first by git).
    pub is_main: bool,
}

/// Outcome of [`Repo::merge_branch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Nothing to merge — the current branch already contains the other branch.
    UpToDate,
    /// Merged cleanly (fast-forward or an automatic merge commit).
    Merged,
    /// The merge stopped on conflicts; it is left in progress (`MERGE_HEAD` set) and
    /// these files need manual resolution.
    Conflicts(Vec<PathBuf>),
}

/// What happened to one SIDE of a conflicted file (relative to the merge base), derived
/// from which index stages exist — drives the Yours/Theirs columns of the conflicts list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSide {
    /// The side changed the file's content.
    Modified,
    /// The side added the file (no common base — both-added conflict).
    Added,
    /// The side deleted the file.
    Deleted,
}

impl ConflictSide {
    /// Column label for the conflicts list.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            ConflictSide::Modified => "Modified",
            ConflictSide::Added => "Added",
            ConflictSide::Deleted => "Deleted",
        }
    }
}

/// One conflicted file with what each side did to it (see [`Repo::conflict_entries`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictEntry {
    /// Repo-relative path.
    pub path: PathBuf,
    /// What OUR side (the current branch) did.
    pub ours: ConflictSide,
    /// What THEIR side (the branch being merged in) did.
    pub theirs: ConflictSide,
}

/// A git repository rooted at a working-tree top level. All operations shell out to `git`.
pub struct Repo {
    root: PathBuf,
}

impl Repo {
    /// Open repo containing `path` (walks up to the git root).
    pub fn discover(path: impl AsRef<Path>) -> Result<Self> {
        let out = git(path.as_ref(), &["rev-parse", "--show-toplevel"])?;
        let root = PathBuf::from(out.trim());
        if root.as_os_str().is_empty() {
            return Err(GitError::NotARepository);
        }
        Ok(Self { root })
    }

    /// A repo whose working-tree root is already known (a previous [`Repo::discover`]) —
    /// no subprocess. `Repo` is just its root path; every operation shells out from there.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Initialise a new git repository at `path` (`git init`) and return it opened.
    /// Errors if `path` isn't a directory or `git init` fails.
    pub fn init(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        git(path, &["init"])?;
        Self::discover(path)
    }

    /// The repository's working-tree root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Plain-text (fixed-string, case-insensitive) content search across tracked +
    /// untracked working-tree files (gitignored excluded), via `git grep`. Returns
    /// `(repo-relative path, 1-based line, line text)` hits, capped. `git grep` exits
    /// 1 on "no matches" — we treat that (and any spawn/exit error) as an empty list,
    /// not an `Err`, so the live finder never flashes errors while you type.
    pub fn grep(&self, query: &str) -> Vec<(PathBuf, u32, String)> {
        use std::io::{BufRead, BufReader};
        const CAP: usize = 500;
        if query.is_empty() {
            return Vec::new();
        }
        // Stream stdout and KILL the child once we have CAP hits. A short/common query
        // (e.g. "e") matches almost every line in the repo — letting `git grep` run to
        // completion buffers tens of MB and takes ~20s on a 2.7k-file repo. We only ever
        // show CAP results, and they arrive from the first files almost immediately, so
        // reading CAP lines then killing turns that into a near-instant, bounded read.
        // `-m 50` also caps matches *per file* so one huge file can't fill the whole cap.
        let child = git_cmd(&self.root)
            .args([
                "grep",
                "--no-color",
                "-F", // fixed string (not a regex)
                "-n", // line numbers
                "-I", // skip binary files
                "-i", // case-insensitive
                "-m",
                "50", // max matches per file
                "--untracked",
                "-e",
                query,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            return Vec::new();
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Vec::new();
        };
        let mut hits = Vec::new();
        // Each line: `path:lineno:content`. Repo-relative paths on macOS have no ':',
        // so splitting on the first two ':' is unambiguous.
        for line in BufReader::new(stdout)
            .lines()
            .map_while(std::result::Result::ok)
        {
            let mut it = line.splitn(3, ':');
            let (Some(path), Some(num), Some(content)) = (it.next(), it.next(), it.next()) else {
                continue;
            };
            let Ok(n) = num.parse::<u32>() else { continue };
            hits.push((PathBuf::from(path), n, content.to_string()));
            if hits.len() >= CAP {
                break;
            }
        }
        // Stop git scanning the rest of the repo (see note above) and reap the child.
        let _ = child.kill();
        let _ = child.wait();
        hits
    }

    /// `git status --porcelain=v1 -z` parsed into changed files, with at most
    /// [`UNTRACKED_CAP`] untracked ones (see [`Repo::status_capped`]).
    pub fn status(&self) -> Result<Vec<ChangedFile>> {
        self.status_capped().map(|(files, _)| files)
    }

    /// [`Repo::status`], plus whether untracked files were left out: every tracked change
    /// is listed, but only the first [`UNTRACKED_CAP`] untracked files. A folder full of
    /// untracked files (a home folder, an un-ignored build or cache folder) lists one row
    /// per file, and hundreds of thousands of rows would swamp everything that reads the
    /// list.
    pub fn status_capped(&self) -> Result<(Vec<ChangedFile>, bool)> {
        self.status_limited(UNTRACKED_CAP)
    }

    fn status_limited(&self, cap: usize) -> Result<(Vec<ChangedFile>, bool)> {
        let mut files = Vec::new();
        let (mut untracked, mut capped) = (0, false);
        // Rename records carry the "from" path as the next NUL field — skip it.
        let mut skip_from = false;
        // Git prints tracked changes before untracked files, so stopping at the cap never
        // drops a tracked change.
        git_records(
            &self.root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
            |rec| {
                if std::mem::take(&mut skip_from) || rec.len() < 3 {
                    return true;
                }
                let (x, y) = (rec[0] as char, rec[1] as char); // index, worktree columns
                if x == 'R' || y == 'R' {
                    skip_from = true;
                }
                let status = classify(x, y);
                if status == FileStatus::Untracked {
                    if untracked == cap {
                        capped = true;
                        return false;
                    }
                    untracked += 1;
                }
                // No quote/escape handling needed: `-z` makes git emit paths raw and
                // NUL-terminated (quoting/C-escaping is the non-`-z` behavior).
                files.push(ChangedFile {
                    path: PathBuf::from(String::from_utf8_lossy(&rec[3..]).into_owned()),
                    old_path: None,
                    status,
                });
                true
            },
        )?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok((files, capped))
    }

    /// Added/removed line counts per changed file — one `git diff --numstat` against HEAD
    /// (worktree + index, matching the working-vs-HEAD diff the commit view shows), plus a
    /// line count for each untracked file in `changed` (all additions). Binary files are
    /// omitted: numstat reports `-` for them and `+0 −0` would be a lie. So are untracked
    /// files over 8 MiB, and any past the first 64 MiB read: counting means reading the
    /// whole file, and a stray multi-GB log would otherwise be read on every refresh. An
    /// unborn HEAD yields no diff, so a brand-new repo just gets the untracked counts.
    #[must_use]
    pub fn numstat(
        &self,
        changed: &[ChangedFile],
    ) -> std::collections::HashMap<PathBuf, (usize, usize)> {
        const FILE_MAX: u64 = 8 << 20;
        let mut budget: u64 = 64 << 20;
        let mut stats = std::collections::HashMap::new();
        // Each `-z` record is `added TAB removed TAB path NUL` (`--no-renames` keeps the
        // single-path shape; renames would splice a second path field into the record).
        let raw = git(
            &self.root,
            &["diff", "--numstat", "--no-renames", "-z", "HEAD"],
        )
        .unwrap_or_default();
        for rec in raw.split('\0').filter(|s| !s.is_empty()) {
            let mut it = rec.splitn(3, '\t');
            let (Some(add), Some(rem), Some(path)) = (it.next(), it.next(), it.next()) else {
                continue;
            };
            // Binary file → `-\t-` → both parses fail → skipped.
            if let (Ok(a), Ok(r)) = (add.parse(), rem.parse()) {
                stats.insert(PathBuf::from(path), (a, r));
            }
        }
        for f in changed.iter().filter(|f| f.status == FileStatus::Untracked) {
            // `is_file` also keeps a symlink to a device (`/dev/zero`) from being read.
            let Ok(meta) = std::fs::metadata(self.root.join(&f.path)) else {
                continue;
            };
            if !meta.is_file() || meta.len() > FILE_MAX || meta.len() > budget {
                continue;
            }
            budget -= meta.len();
            // Binary/non-UTF-8 content errors here — omit it, same as tracked binaries.
            if let Ok(content) = self.working_content(&f.path) {
                stats.insert(f.path.clone(), (content.lines().count(), 0));
            }
        }
        stats
    }

    /// HEAD version of a file = the "before" side of the commit diff. We compare the working
    /// tree against HEAD (not the index) so the diff always shows the *full* change that will
    /// be committed — `commit_now` re-stages each checked file's working copy before
    /// committing, so working-vs-HEAD is exactly the committed delta. Using the index instead
    /// would render an empty diff for any file that's already fully staged. A file absent from
    /// HEAD (newly added) has no base → empty string (all-added).
    pub fn base_content(&self, rel: &Path) -> Result<String> {
        let p = rel.to_string_lossy();
        git(&self.root, &["show", &format!("HEAD:{p}")]).or(Ok(String::new()))
    }

    /// Current on-disk content = the "after" side. Errors if the file is binary
    /// (contains a NUL byte) or not valid UTF-8, so callers treat it as
    /// not-diffable/not-editable rather than silently truncating it to empty
    /// (which, fed through the diff editor's autosave, would erase the file).
    pub fn working_content(&self, rel: &Path) -> Result<String> {
        let full = self.root.join(rel);
        let bytes = read_file(&full).map_err(io_err(format!("reading {full:?}")))?;
        if bytes.contains(&0) {
            return Err(GitError::BinaryFile(rel.to_path_buf()));
        }
        String::from_utf8(bytes).map_err(|_| GitError::NotUtf8(rel.to_path_buf()))
    }

    /// Stage a file (`git add -- <rel>`).
    ///
    /// A file whose *deletion* is already staged (e.g. removed with `git rm`) exists in
    /// neither the worktree nor the index, so its pathspec matches nothing and `git add`
    /// fatals with "did not match any files" — but there's nothing left to stage: the
    /// deletion is already recorded. Treat exactly that case (no-match error + file absent
    /// from the worktree) as success, so committing a `git rm`'d file works.
    pub fn stage(&self, rel: &Path) -> Result<()> {
        match git(&self.root, &["add", "--", &rel.to_string_lossy()]) {
            Ok(_) => Ok(()),
            Err(GitError::Command { stderr, .. })
                if stderr.contains("did not match any files") && !self.root.join(rel).exists() =>
            {
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Stage `content` as `rel`'s index entry WITHOUT touching the working tree
    /// (`git hash-object -w` + `git update-index --add --cacheinfo`) — the partial-commit
    /// primitive: commit a subset of a file's changes while the rest stays on disk.
    /// The entry's mode follows the working file's executable bit.
    pub fn stage_content(&self, rel: &Path, content: &str) -> Result<()> {
        let oid = git_stdin(&self.root, &["hash-object", "-w", "--stdin"], content)?;
        let mode = stage_content_mode(&self.root, rel)?;
        let info = format!("{mode},{},{}", oid.trim(), rel.to_string_lossy());
        git(&self.root, &["update-index", "--add", "--cacheinfo", &info]).map(|_| ())
    }

    /// Unstage a file (`git restore --staged -- <rel>`).
    ///
    /// An untracked file (in neither HEAD nor the index) has nothing staged, but its
    /// pathspec matches nothing and `restore` errors with "did not match any file(s)
    /// known to git" — treated as the no-op it is, so committing with an untracked file
    /// left unticked works (issue #76).
    pub fn unstage(&self, rel: &Path) -> Result<()> {
        match git(
            &self.root,
            &["restore", "--staged", "--", &rel.to_string_lossy()],
        ) {
            Ok(_) => Ok(()),
            Err(GitError::Command { stderr, .. }) if stderr.contains("did not match any file") => {
                Ok(())
            }
            // A repo with no commits yet (unborn HEAD): `restore --staged` needs HEAD to
            // restore FROM and dies with "could not resolve HEAD" (newer gits quote it:
            // "could not resolve 'HEAD'" — match the stable prefix only). Everything staged
            // there is by definition newly added, so dropping the index entry — keeping the
            // working-tree file — is the exact same unstage. `--ignore-unmatch` covers the
            // untracked case here too.
            Err(GitError::Command { stderr, .. }) if stderr.contains("could not resolve") => git(
                &self.root,
                &[
                    "rm",
                    "--cached",
                    "--force",
                    "--quiet",
                    "--ignore-unmatch",
                    "--",
                    &rel.to_string_lossy(),
                ],
            )
            .map(|_| ()),
            Err(e) => Err(e),
        }
    }

    /// Discard all changes to a tracked file (index + worktree → HEAD).
    pub fn discard(&self, rel: &Path) -> Result<()> {
        git(
            &self.root,
            &["checkout", "HEAD", "--", &rel.to_string_lossy()],
        )
        .map(|_| ())
    }

    /// Remove a file from the working tree (used to delete added/untracked files on rollback).
    pub fn delete_file(&self, rel: &Path) -> Result<()> {
        let full = self.root.join(rel);
        std::fs::remove_file(&full).map_err(io_err(format!("deleting {full:?}")))
    }

    /// Rename/move a working-tree file. Plain `fs::rename` (git picks up the
    /// rename on its next status), creating the destination's parent dirs.
    /// Refuses to clobber an existing destination.
    pub fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        let (src, dst) = (self.root.join(from), self.root.join(to));
        if dst.exists() {
            return Err(GitError::AlreadyExists(to.to_path_buf()));
        }
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        std::fs::rename(&src, &dst).map_err(io_err(format!("renaming {src:?} -> {dst:?}")))?;
        Ok(())
    }

    /// Commit the staged changes with `message` (passed to `git commit -F -` via stdin).
    pub fn commit(&self, message: &str) -> Result<()> {
        git_stdin(&self.root, &["commit", "-F", "-"], message).map(|_| ())
    }

    /// Every tracked file plus the untracked ones in `changed`, for the folder-tree view.
    /// Taking the untracked files from [`Repo::status_capped`] keeps the tree under the
    /// same cap and saves walking the folder a second time. `.gitignore`d files never
    /// appear in either.
    pub fn list_files(&self, changed: &[ChangedFile]) -> Result<Vec<PathBuf>> {
        let raw = git(&self.root, &["ls-files", "-z", "--cached"])?;
        let mut files: Vec<PathBuf> = raw
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .chain(
                changed
                    .iter()
                    .filter(|f| f.status == FileStatus::Untracked)
                    .map(|f| f.path.clone()),
            )
            .collect();
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// Current branch name, or None when HEAD is detached / mid-rebase.
    pub fn current_branch(&self) -> Option<String> {
        let out = git(&self.root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()?;
        let b = out.trim();
        (!b.is_empty()).then(|| b.to_string())
    }

    /// Push the current branch to `origin`, setting upstream when missing.
    /// `--set-upstream` is harmless when an upstream already exists, so one path
    /// covers both first push and subsequent pushes. Returns git's stdout.
    pub fn push(&self) -> Result<String> {
        // A branch a remote made can be named `--mirror` or `--force` (a ref may start with
        // `-`; only `git branch` refuses one), and git would take it as that option.
        match self.current_branch() {
            Some(b) => git(
                &self.root,
                &["push", "--set-upstream", "origin", valid_ref(&b)?],
            ),
            None => git(&self.root, &["push"]),
        }
    }

    /// Push, recovering from the common "remote moved on" rejection. If the push is rejected
    /// as non-fast-forward (e.g. CI/release automation pushed while you were working), rebase
    /// the local commits on top of the upstream and retry once — instead of dumping git's raw
    /// "fetch first" hint on the user. Auth/network failures pass straight through unchanged.
    /// On a rebase conflict the rebase is aborted (clean tree restored) and a clear,
    /// actionable error is returned.
    pub fn push_rebasing(&self) -> Result<String> {
        match self.push() {
            Ok(out) => Ok(out),
            Err(e) if push_rejected(&e.to_string()) => {
                self.pull_rebase()
                    .map_err(|pe| GitError::RemoteConflict(pe.to_string()))?;
                self.push()
            }
            Err(e) => Err(e),
        }
    }

    /// Fetch remote-tracking refs (with prune) without touching the working tree. Run before
    /// reading `ahead_count`/`behind_count` to make them reflect the true remote state.
    pub fn fetch(&self) -> Result<String> {
        git(&self.root, &["fetch", "--prune"])
    }

    /// Commits the upstream is ahead of the current branch — i.e. how many a pull would
    /// bring in. Reflects the last-fetched remote-tracking ref (so it's only as fresh as the
    /// last fetch/pull). `None` when there's no upstream or HEAD is unborn.
    pub fn behind_count(&self) -> Option<usize> {
        // `HEAD..@{u}` can't be resolved without an upstream, so this single rev-list
        // both fails cleanly when there's none (→ `None`) and counts when there is —
        // no separate `rev-parse @{u}` existence probe needed (it doubled the spawns on
        // a path the status bar hits often).
        git(&self.root, &["rev-list", "--count", "HEAD..@{u}"])
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Rebase local commits onto the upstream, auto-stashing any uncommitted edits so it
    /// works mid-change. On any failure the rebase is aborted to leave a clean working tree.
    /// Public so it doubles as the explicit "Pull" action (a pull fetches, then rebases).
    pub fn pull_rebase(&self) -> Result<String> {
        let res = match self.current_branch() {
            Some(b) => valid_ref(&b).and_then(|b| {
                git(
                    &self.root,
                    &["pull", "--rebase", "--autostash", "origin", b],
                )
            }),
            None => git(&self.root, &["pull", "--rebase", "--autostash"]),
        };
        if res.is_err() {
            // Don't strand the repo mid-rebase — restore the pre-pull state.
            let _ = git(&self.root, &["rebase", "--abort"]);
        }
        res
    }

    /// How many commits the current branch is ahead of its push base (see `push_base_commit`).
    /// `None` only when HEAD has no commits / is unborn (nothing to push).
    pub fn ahead_count(&self) -> Option<usize> {
        let range = match self.push_base_commit() {
            Some(base) => format!("{base}..HEAD"),
            // No remote base at all → every commit on HEAD is unpushed.
            None => "HEAD".to_string(),
        };
        git(&self.root, &["rev-list", "--count", &range])
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// The commit a push is measured against, resolved in priority order. `None` means there's
    /// no remote reference point at all (no upstream, no remote, no mainline) — only then does
    /// a push conceptually send all of HEAD.
    ///
    /// Crucially this does NOT fall back to the empty tree for a freshly-created local branch:
    /// such a branch has no `@{u}`, but a push would only send the commits unique to it, so we
    /// use the fork point from the remote's mainline branch — a brand-new branch with no new
    /// commits then correctly shows nothing to push, not the entire repo.
    fn push_base_commit(&self) -> Option<String> {
        let verify =
            |rev: &str| git(&self.root, &["rev-parse", "--verify", "--quiet", rev]).is_ok();
        // 1. Tracking upstream.
        if verify("@{u}") {
            return Some("@{u}".to_string());
        }
        // 2. A same-named remote branch (pushed before, but not set as upstream).
        if let Some(branch) = self.current_branch() {
            let r = format!("origin/{branch}");
            if verify(&r) {
                return Some(r);
            }
        }
        // 3. Configured push destination.
        if verify("@{push}") {
            return Some("@{push}".to_string());
        }
        // 4. Fork point from the remote's mainline branch (the common "new local branch off
        //    main, never pushed" case).
        let mut mains: Vec<String> = Vec::new();
        if let Ok(def) = git(&self.root, &["rev-parse", "--abbrev-ref", "origin/HEAD"]) {
            let d = def.trim();
            if !d.is_empty() && d != "origin/HEAD" {
                mains.push(d.to_string());
            }
        }
        mains.push("origin/main".to_string());
        mains.push("origin/master".to_string());
        for m in mains {
            if verify(&m) {
                if let Ok(mb) = git(&self.root, &["merge-base", "HEAD", &m]) {
                    let mb = mb.trim();
                    if !mb.is_empty() {
                        return Some(mb.to_string());
                    }
                }
            }
        }
        None
    }

    /// The base revision a push would be diffed against (string form for `diff_files`).
    /// Falls back to the empty tree only when there's genuinely no remote reference point.
    pub fn push_base(&self) -> String {
        self.push_base_commit()
            // Well-known empty-tree object id — diffing against it lists all of HEAD.
            .unwrap_or_else(|| "4b825dc642cb6eb9a060e54bf8d69288fbee4904".to_string())
    }

    /// Files that differ between `push_base()` and HEAD — i.e. what a push would send.
    /// Same `ChangedFile` shape as `status()`, so the push modal renders like commit/rollback.
    pub fn push_files(&self) -> Vec<ChangedFile> {
        self.diff_files(&self.push_base(), Some("HEAD"), &[])
    }

    /// Files that differ between two revisions. `to == None` diffs `from` against the working
    /// tree (so the history view can compare a commit to the local checkout); `paths` (dirs
    /// or files) scope the diff to those subtrees, recursively — none = the whole tree. A
    /// rename is paired (`-M`) when both its names are in scope, its old name in
    /// [`ChangedFile::old_path`]. Same `ChangedFile` shape as `status()`/`push_files()`.
    /// Empty on any error (bad rev, etc.).
    pub fn diff_files(&self, from: &str, to: Option<&str>, paths: &[&Path]) -> Vec<ChangedFile> {
        let Ok(from) = valid_ref(from) else {
            return Vec::new();
        };
        let mut args = vec!["diff", "--name-status", "-z", "-M", from];
        if let Some(to) = to {
            let Ok(to) = valid_ref(to) else {
                return Vec::new();
            };
            args.push(to);
        }
        let path_strs: Vec<String> = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if !path_strs.is_empty() {
            args.push("--");
            args.extend(path_strs.iter().map(String::as_str));
        }
        match git(&self.root, &args) {
            Ok(raw) => parse_name_status(&raw),
            Err(_) => Vec::new(),
        }
    }

    /// Commit log for a revision (branch name or `HEAD`), newest first, capped at `limit`.
    /// `path` (a dir or file) restricts the log to commits that touched that subtree —
    /// recursive for a directory — so the history view can scope to a folder. For one file
    /// followed back across its renames, see [`Repo::file_log`].
    pub fn log(&self, rev: &str, limit: usize, path: Option<&Path>) -> Result<Vec<Commit>> {
        let rev = valid_ref(rev)?;
        // `--date-order` keeps every parent below all its children (what the graph lays out
        // from); `--parents` rewrites %P to the path-simplified history on a scoped log.
        let n = format!("-n{limit}");
        let fmt = format!("--format={LOG_FIELDS}");
        let mut args = vec![
            "log",
            rev,
            "--date=relative",
            "--date-order",
            "--parents",
            &n,
            &fmt,
        ];
        let path_str = path.map(|p| p.to_string_lossy().into_owned());
        if let Some(p) = &path_str {
            args.push("--");
            args.push(p);
        }
        let raw = git(&self.root, &args)?;
        Ok(raw.lines().filter_map(parse_log_fields).collect())
    }

    /// One file's commit log for a revision, newest first, capped at `limit` — followed back
    /// across its renames (`git log --follow`). Each commit's [`Commit::paths`] holds the
    /// name(s) the file had there, so its diff can be scoped to it.
    pub fn file_log(&self, rev: &str, limit: usize, file: &Path) -> Result<Vec<Commit>> {
        let rev = valid_ref(rev)?;
        let n = format!("-n{limit}");
        let fmt = format!("--format=%x1e{LOG_FIELDS}");
        let file_str = file.to_string_lossy().into_owned();
        let raw = git(
            &self.root,
            &[
                "log",
                rev,
                "--follow",
                "--date=relative",
                &n,
                &fmt,
                "--name-status",
                "-z",
                "--",
                &file_str,
            ],
        )?;
        Ok(parse_file_log(&raw, file))
    }
    /// Content of `rel` at a committed revision (e.g. `@{u}` or `HEAD`), empty if the
    /// file doesn't exist there (added/deleted) — the two sides of a push diff.
    pub fn committed_content(&self, rev: &str, rel: &Path) -> Result<String> {
        // Guard the rev the same way `log`/`diff_files`/`checkout` do — an unvalidated rev
        // was the one remaining spot a value git could misread as a flag reached the argv.
        // An invalid rev has no content to show, so it collapses to empty (like a missing
        // file), preserving this function's "never errors, absent → empty" contract.
        let Ok(rev) = valid_ref(rev) else {
            return Ok(String::new());
        };
        let spec = format!("{}:{}", rev, rel.to_string_lossy());
        Ok(git(&self.root, &["show", &spec]).unwrap_or_default())
    }

    /// Local branches, most-recently-committed first (recency order). The UI
    /// slices the top few as "Recent" and re-sorts the whole list as "All".
    pub fn branches(&self) -> Result<Vec<String>> {
        let raw = git(
            &self.root,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname:short)",
                "refs/heads/",
            ],
        )?;
        Ok(raw
            .lines()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// Remote-tracking branches (`refs/remotes/`), recency order, e.g. "origin/main".
    /// `origin/HEAD` (the symbolic default-branch pointer) is filtered out.
    pub fn remote_branches(&self) -> Result<Vec<String>> {
        let raw = git(
            &self.root,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                // `lstrip=2`, not `:short`: `:short` abbreviates `origin/HEAD` to a bare
                // `origin`, which then slips past the `/HEAD` filter as a fake branch.
                "--format=%(refname:lstrip=2)",
                "refs/remotes/",
            ],
        )?;
        Ok(raw
            .lines()
            .filter(|s| !s.is_empty() && !s.ends_with("/HEAD"))
            .map(str::to_string)
            .collect())
    }

    /// All working trees of this repository (`git worktree list --porcelain`), main
    /// worktree first. Bare and prunable entries are skipped — they have no checkout
    /// to open.
    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        let raw = git(&self.root, &["worktree", "list", "--porcelain"])?;
        Ok(parse_worktrees(&raw))
    }

    /// Create a linked worktree at `path` on a NEW branch `branch`, forked from `base` (e.g.
    /// `origin/main`, not tracked — the branch gets its own upstream on first push) or, when
    /// `None`, this checkout's HEAD. Fails if the branch or the path already exists. The
    /// checkout runs on every core (`checkout.workers=0`) — ~3× faster on a big tree
    /// (measured 12.9 s → 4.6 s for 1.9 GB / 7.9k files).
    pub fn add_worktree(&self, path: &Path, branch: &str, base: Option<&str>) -> Result<()> {
        let branch = valid_ref(branch)?;
        let path = path.to_string_lossy();
        let mut args = vec!["-c", "checkout.workers=0", "worktree", "add"];
        if base.is_some() {
            args.push("--no-track");
        }
        args.extend(["-b", branch, &path]);
        if let Some(base) = base {
            args.push(valid_ref(base)?);
        }
        git(&self.root, &args).map(|_| ())
    }

    /// The remote's default branch as a ref like `origin/main`: `origin/HEAD`'s target, else
    /// `origin/main`, else `origin/master`. `None` when there's no such remote branch.
    pub fn remote_default(&self) -> Option<String> {
        if let Ok(def) = git(&self.root, &["rev-parse", "--abbrev-ref", "origin/HEAD"]) {
            let d = def.trim();
            if !d.is_empty() && d != "origin/HEAD" {
                return Some(d.to_string());
            }
        }
        ["origin/main", "origin/master"]
            .into_iter()
            .find(|r| git(&self.root, &["rev-parse", "--verify", "--quiet", r]).is_ok())
            .map(str::to_string)
    }

    /// Whether everything this branch changed since it forked from `mainline` (e.g.
    /// `origin/main`) is already there — a squash- or rebase-merged branch, whose own
    /// commits git would still count as unpushed. It stays landed however far the mainline
    /// moves on afterwards, in the files the branch touched too.
    ///
    /// The answer for a pair of commits is remembered: working it out can take a merge per
    /// mainline commit tried, and the callers ask every few seconds.
    pub fn landed_on(&self, mainline: &str) -> bool {
        static SEEN: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());
        let seen = || SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(pair) = git(&self.root, &["rev-parse", "HEAD", mainline]) else {
            return false;
        };
        if let Some(&known) = seen().get(&pair) {
            return known;
        }
        let Some(landed) = self.find_landing(mainline) else {
            return false;
        };
        let mut seen = seen();
        if seen.len() >= LANDED_REMEMBERED {
            seen.clear();
        }
        seen.insert(pair, landed);
        landed
    }

    /// [`Self::landed_on`], worked out. `None` when git couldn't say.
    fn find_landing(&self, mainline: &str) -> Option<bool> {
        let base = git(&self.root, &["merge-base", "HEAD", mainline]).ok()?;
        let base = base.trim();
        // `-z`: the paths as they are (unquoted), since they go back to git as pathspecs.
        let files = git(&self.root, &["diff", "--name-only", "-z", base, "HEAD"]).ok()?;
        let files: Vec<&str> = files.split('\0').filter(|f| !f.is_empty()).collect();
        if files.is_empty() {
            return Some(true);
        }
        // Every file it changed is the mainline's copy (`--quiet` exits non-zero otherwise).
        let mut same = vec!["diff", "--quiet", mainline, "HEAD", "--"];
        same.extend(&files);
        if git(&self.root, &same).is_ok() {
            return Some(true);
        }
        // Else the mainline moved on in those files. The branch landed if merging it into one
        // of the mainline commits that touched them changes nothing there: that commit had
        // it all, whatever came after. (No `merge-tree --write-tree` before git 2.38.)
        let range = format!("{base}..{mainline}");
        let mut log = vec!["log", "--first-parent", "--format=%H %T", &range, "--"];
        log.extend(&files);
        let log = git(&self.root, &log).ok()?;
        // Newest first (it just landed), then from the oldest (it landed soon after it forked).
        let mut commits = log.lines().filter_map(|l| l.split_once(' '));
        let newest = commits.next();
        let older: Vec<_> = commits.collect();
        let has_it_all = |(commit, tree): (&str, &str)| {
            git(&self.root, &["merge-tree", "--write-tree", commit, "HEAD"])
                .is_ok_and(|merged| merged.lines().next() == Some(tree))
        };
        Some(
            newest
                .into_iter()
                .chain(older.into_iter().rev())
                .take(LANDING_TRIES)
                .any(has_it_all),
        )
    }

    /// Whether HEAD holds `commit`: it's checked out, or one of HEAD's ancestors. `false`
    /// when it isn't in this repository at all (never fetched).
    pub fn has_commit(&self, commit: &str) -> bool {
        valid_ref(commit)
            .is_ok_and(|c| git(&self.root, &["merge-base", "--is-ancestor", c, "HEAD"]).is_ok())
    }

    /// How many commits HEAD has that `commit` doesn't — `0` when everything on this branch
    /// is in it (HEAD is `commit` or one of its ancestors). `None` when `commit` isn't in
    /// this repository (never fetched): it can't be told then.
    pub fn commits_past(&self, commit: &str) -> Option<usize> {
        let range = format!("{}..HEAD", valid_ref(commit).ok()?);
        git(&self.root, &["rev-list", "--count", &range])
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Which of `files` (working-tree files, as paths from the repository root) hold nothing
    /// `rev` doesn't have — dropping them loses nothing. Each is `rev`'s copy of the
    /// same path, byte for byte, or a version that path took in one of `rev`'s commits HEAD
    /// lacks (a checkout behind its mainline, holding changes that landed there since), or
    /// it's gone and one of those commits deleted it. Compared as git would store them
    /// (line-ending and filter attributes applied). A file staged and then changed again is
    /// never among them: its staged copy may be its own. None when it can't be told.
    pub fn already_in(&self, rev: &str, files: &[&Path]) -> Vec<PathBuf> {
        use std::collections::{HashMap, HashSet};
        /// The blob git gives the absent side of a change (a deleted file's new side).
        const ABSENT: &str = "0000000000000000000000000000000000000000";
        let Ok(rev) = valid_ref(rev) else {
            return Vec::new();
        };
        let paths: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if paths.is_empty() {
            return Vec::new();
        }
        let with_paths = |head: &[&str]| {
            let mut args = head.to_vec();
            args.push("--");
            args.extend(paths.iter().map(String::as_str));
            git(&self.root, &args).ok()
        };
        // Every version `rev` has of each path: its own copy (`<mode> blob <oid>\t<path>`)…
        let mut known: HashMap<&str, HashSet<&str>> = HashMap::new();
        let Some(listed) = with_paths(&["ls-tree", "-z", rev]) else {
            return Vec::new();
        };
        for rec in listed.split('\0') {
            let Some((meta, path)) = rec.split_once('\t') else {
                continue;
            };
            let mut it = meta.split(' ');
            if let (Some(mode), Some("blob"), Some(oid)) = (it.next(), it.next(), it.next()) {
                if mode.starts_with("100") {
                    known.entry(path).or_default().insert(oid);
                }
            }
        }
        // …and the ones its commits past HEAD gave it (`:<mode> <mode> <old> <new> <status>`,
        // then the path).
        let range = format!("HEAD..{rev}");
        let log = with_paths(&[
            "log",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--format=",
            &range,
        ])
        .unwrap_or_default();
        let mut recs = log.split('\0').map(str::trim_start);
        while let Some(rec) = recs.next() {
            let Some(meta) = rec.strip_prefix(':') else {
                continue;
            };
            let Some(path) = recs.next() else { break };
            if let Some(oid) = meta.split(' ').nth(3) {
                known.entry(path).or_default().insert(oid);
            }
        }
        // Staged, then changed again: its staged copy is neither HEAD's nor what's on disk.
        let staged = with_paths(&["diff", "--cached", "--name-only", "-z"]).unwrap_or_default();
        let unstaged = with_paths(&["diff", "--name-only", "-z"]).unwrap_or_default();
        let unstaged: HashSet<&str> = unstaged.split('\0').collect();
        let twice: HashSet<&str> = staged
            .split('\0')
            .filter(|p| !p.is_empty() && unstaged.contains(p))
            .collect();
        let (present, gone): (Vec<&str>, Vec<&str>) = paths
            .iter()
            .map(String::as_str)
            .filter(|p| known.contains_key(p) && !twice.contains(p))
            .partition(|p| self.root.join(p).exists());
        // Gone from disk, and gone in `rev` too.
        let mut found: Vec<PathBuf> = gone
            .into_iter()
            .filter(|p| known.get(p).is_some_and(|k| k.contains(ABSENT)))
            .map(PathBuf::from)
            .collect();
        if present.is_empty() {
            return found;
        }
        // The rest, hashed the way `git add` would store them.
        let mut args = vec!["hash-object", "--"];
        args.extend(present.iter().copied());
        if let Ok(ours) = git(&self.root, &args) {
            found.extend(
                ours.lines()
                    .zip(&present)
                    .filter(|(mine, p)| known.get(*p).is_some_and(|k| k.contains(mine)))
                    .map(|(_, p)| PathBuf::from(p)),
            );
        }
        found
    }

    /// Refresh one remote-tracking branch (`origin/main` → `git fetch origin main`). Never
    /// prompts for credentials (it runs in the background): a fetch that would need them fails.
    pub fn fetch_remote_branch(&self, remote_ref: &str) -> Result<()> {
        let (remote, branch) = remote_ref
            .split_once('/')
            .ok_or_else(|| GitError::InvalidBranchName(remote_ref.to_string()))?;
        let args = ["fetch", "--quiet", valid_ref(remote)?, valid_ref(branch)?];
        let out = git_cmd(&self.root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()
            .map_err(io_err(format!("running git {args:?}")))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(GitError::Command {
                command: format!("{args:?}"),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            })
        }
    }

    /// Fast-forward the checked-out branch to `target` (`git merge --ff-only`). Never makes a
    /// merge commit: git refuses — the error — when it can't fast-forward or local changes
    /// are in the way.
    pub fn fast_forward(&self, target: &str) -> Result<()> {
        git(
            &self.root,
            &["merge", "--ff-only", "--quiet", valid_ref(target)?],
        )
        .map(|_| ())
    }

    /// Create a linked worktree at `path` on a detached HEAD (this checkout's), for a caller
    /// that checks out its own branch next (e.g. `github::pr_checkout`). Parallel checkout,
    /// like [`Self::add_worktree`].
    pub fn add_worktree_detached(&self, path: &Path, at: Option<&str>) -> Result<()> {
        let path = path.to_string_lossy();
        let mut args = vec![
            "-c",
            "checkout.workers=0",
            "worktree",
            "add",
            "--detach",
            &path,
        ];
        if let Some(at) = at {
            args.push(valid_ref(at)?);
        }
        git(&self.root, &args).map(|_| ())
    }

    /// Fetch pull request `n`'s head from `origin` into `refs/kyde/pr-<n>` (works for forks
    /// too) and return that ref — so its worktree checks out straight at the PR. Never
    /// prompts for credentials.
    pub fn fetch_pr_head(&self, n: u64) -> Result<String> {
        let local = format!("refs/kyde/pr-{n}");
        let spec = format!("+refs/pull/{n}/head:{local}");
        let args = ["fetch", "--quiet", "origin", spec.as_str()];
        let out = git_cmd(&self.root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()
            .map_err(io_err(format!("running git {args:?}")))?;
        if out.status.success() {
            Ok(local)
        } else {
            Err(GitError::Command {
                command: format!("git {args:?}"),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            })
        }
    }

    /// The repository's shared git folder (`git rev-parse --git-common-dir`), absolute — the
    /// same for the main checkout and every linked worktree, so it tells whether two
    /// checkouts are one repository.
    pub fn common_dir(&self) -> Result<PathBuf> {
        let out = git(
            &self.root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        Ok(PathBuf::from(out.trim()))
    }

    /// Remove the linked worktree at `path` (`git worktree remove`, NOT forced): git
    /// refuses while it has uncommitted changes or untracked files, so no work is lost —
    /// that refusal is the error. The worktree's branch is kept.
    pub fn remove_worktree(&self, path: &Path) -> Result<()> {
        self.no_nested_worktree(path)?;
        git(&self.root, &["worktree", "remove", &path.to_string_lossy()]).map(|_| ())
    }

    /// Remove the linked worktree at `path` even with uncommitted or untracked changes
    /// (`git worktree remove --force`) — those changes are LOST; committed work stays on the
    /// branch, which is kept. Only after the user has confirmed. A locked worktree goes too
    /// (the second `--force`): Claude Code locks the worktrees it makes and leaves them
    /// locked after its session ends.
    pub fn remove_worktree_force(&self, path: &Path) -> Result<()> {
        self.no_nested_worktree(path)?;
        git(
            &self.root,
            &[
                "worktree",
                "remove",
                "--force",
                "--force",
                &path.to_string_lossy(),
            ],
        )
        .map(|_| ())
    }

    /// [`GitError::NestedWorktree`] when another worktree of this repository lives inside
    /// `path`. Neither `--force` nor git itself checks: an excluded `.claude/worktrees/`
    /// even reads as clean.
    fn no_nested_worktree(&self, path: &Path) -> Result<()> {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let outer = canon(path);
        match self.worktrees()?.into_iter().find(|w| {
            let p = canon(&w.path);
            p != outer && p.starts_with(&outer)
        }) {
            Some(inner) => Err(GitError::NestedWorktree(inner.path)),
            None => Ok(()),
        }
    }

    /// Switch to an existing local branch.
    pub fn checkout(&self, branch: &str) -> Result<()> {
        let branch = valid_ref(branch)?;
        // `<branch> --` pins the argument as a revision, never a pathspec or flag.
        git(&self.root, &["checkout", branch, "--"]).map(|_| ())
    }

    /// Create and switch to a new branch off the current HEAD.
    /// Create a branch. `checkout` switches to it (`-b`/`-B`); otherwise just creates it
    /// (`branch`). `overwrite` resets an existing branch of the same name (`-B`/`-f`).
    pub fn create_branch_opts(&self, name: &str, checkout: bool, overwrite: bool) -> Result<()> {
        let name = valid_ref(name)?;
        let args: &[&str] = match (checkout, overwrite) {
            (true, false) => &["checkout", "-b", name],
            (true, true) => &["checkout", "-B", name],
            (false, false) => &["branch", name],
            (false, true) => &["branch", "-f", name],
        };
        git(&self.root, args).map(|_| ())
    }

    /// Merge `branch` into the current branch (`git merge --no-edit`). On conflicts the
    /// merge is deliberately left IN PROGRESS (`MERGE_HEAD` set, conflict markers staged)
    /// so the caller can drive interactive resolution — abort via [`Self::merge_abort`],
    /// conclude via [`Self::commit_merge`]. A failure that did NOT start a merge (dirty
    /// tree in the way, unrelated histories, bad rev) surfaces as the git error.
    pub fn merge_branch(&self, branch: &str) -> Result<MergeOutcome> {
        let branch = valid_ref(branch)?;
        match git(&self.root, &["merge", "--no-edit", branch]) {
            Ok(out) => {
                if out.contains("Already up to date") {
                    Ok(MergeOutcome::UpToDate)
                } else {
                    Ok(MergeOutcome::Merged)
                }
            }
            // Only a merge that actually started (MERGE_HEAD exists) is a conflict
            // outcome; any other failure never touched the tree — pass it through.
            Err(e) => match self.merging() {
                Some(_) => Ok(MergeOutcome::Conflicts(self.conflicted_files())),
                None => Err(e),
            },
        }
    }

    /// Abort an in-progress merge, restoring the pre-merge working tree.
    pub fn merge_abort(&self) -> Result<()> {
        git(&self.root, &["merge", "--abort"]).map(|_| ())
    }

    /// When a merge is in progress, the friendliest name for what's being merged in:
    /// a local branch pointing at `MERGE_HEAD`, else its short hash. `None` = no merge
    /// in progress. (Goes through `git rev-parse`, so it's linked-worktree-safe —
    /// never reads `.git/MERGE_HEAD` directly.)
    pub fn merging(&self) -> Option<String> {
        let head = git(
            &self.root,
            &["rev-parse", "--quiet", "--verify", "--short", "MERGE_HEAD"],
        )
        .ok()?;
        let short = head.trim().to_string();
        if short.is_empty() {
            return None;
        }
        let name = git(
            &self.root,
            &[
                "branch",
                "--points-at",
                "MERGE_HEAD",
                "--format=%(refname:short)",
            ],
        )
        .ok()
        .and_then(|out| out.lines().next().map(str::to_string))
        .filter(|s| !s.is_empty());
        Some(name.unwrap_or(short))
    }

    /// Files currently in the unmerged (conflicted) state. Empty when none / on error.
    pub fn conflicted_files(&self) -> Vec<PathBuf> {
        git(
            &self.root,
            &["diff", "--name-only", "--diff-filter=U", "-z"],
        )
        .map(|raw| {
            raw.split('\0')
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
    }

    /// Conflicted files with what EACH side did (the conflicts-list columns), derived from
    /// which index stages exist per path (`git ls-files -u -z`: records of
    /// `mode SP oid SP stage TAB path`): all three stages → modified/modified; a missing
    /// stage 2/3 → that side deleted; a missing stage 1 (no common base) → both added.
    pub fn conflict_entries(&self) -> Vec<ConflictEntry> {
        let Ok(raw) = git(&self.root, &["ls-files", "-u", "-z"]) else {
            return Vec::new();
        };
        // Path → bitmask of the stages present (bits 1/2/3).
        let mut stages: Vec<(PathBuf, u8)> = Vec::new();
        for rec in raw.split('\0').filter(|s| !s.is_empty()) {
            let Some((meta, path)) = rec.split_once('\t') else {
                continue;
            };
            let Some(stage) = meta.split(' ').nth(2).and_then(|s| s.parse::<u8>().ok()) else {
                continue;
            };
            let path = PathBuf::from(path);
            match stages.iter_mut().find(|(p, _)| *p == path) {
                Some((_, mask)) => *mask |= 1 << stage,
                None => stages.push((path, 1 << stage)),
            }
        }
        stages.sort_by(|a, b| a.0.cmp(&b.0));
        stages
            .into_iter()
            .map(|(path, mask)| {
                let (has_base, has_ours, has_theirs) =
                    (mask & 0b0010 != 0, mask & 0b0100 != 0, mask & 0b1000 != 0);
                let side = |present| match (has_base, present) {
                    (_, false) => ConflictSide::Deleted,
                    (false, true) => ConflictSide::Added,
                    (true, true) => ConflictSide::Modified,
                };
                ConflictEntry {
                    path,
                    ours: side(has_ours),
                    theirs: side(has_theirs),
                }
            })
            .collect()
    }

    /// One side of a conflicted file from the index: stage 1 = common base, 2 = ours,
    /// 3 = theirs (`git show :N:path`). A missing stage (added on both sides → no base;
    /// deleted on one side) collapses to empty, like a missing file elsewhere.
    pub fn conflict_stage(&self, rel: &Path, stage: u8) -> String {
        let spec = format!(":{}:{}", stage, rel.to_string_lossy());
        git(&self.root, &["show", &spec]).unwrap_or_default()
    }

    /// Conclude a conflicted merge once every file is resolved + staged: commits with
    /// the message git prepared in `MERGE_MSG` (`git commit --no-edit`).
    pub fn commit_merge(&self) -> Result<()> {
        git(&self.root, &["commit", "--no-edit"]).map(|_| ())
    }

    /// `(ahead, behind)` of `branch` relative to the current HEAD: commits only on
    /// `branch` (what a merge would bring in) / commits only on HEAD. One
    /// `rev-list --left-right --count` — cheap enough to run per branch when the
    /// switcher opens. `None` on a bad rev or unborn HEAD.
    pub fn branch_ahead_behind(&self, branch: &str) -> Option<(usize, usize)> {
        let branch = valid_ref(branch).ok()?;
        let range = format!("HEAD...{branch}");
        let out = git(&self.root, &["rev-list", "--left-right", "--count", &range]).ok()?;
        let mut it = out.split_whitespace();
        let behind: usize = it.next()?.parse().ok()?; // left = only on HEAD
        let ahead: usize = it.next()?.parse().ok()?; // right = only on `branch`
        Some((ahead, behind))
    }

    /// Write new content to a working-tree file (used by the editor on save). Refused when a
    /// symlink would take the write outside the repo (see [`write_target`]).
    pub fn save_file(&self, rel: &Path, content: &str) -> Result<()> {
        let full = write_target(&self.root, rel)?;
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        std::fs::write(&full, content).map_err(io_err(format!("writing {full:?}")))?;
        Ok(())
    }
}

/// A project file's bytes — an error unless `path` is, or links to, a regular file.
///
/// A project is somebody else's folder as often as not, and a path in it can be a symlink to
/// something that isn't a file: reading `/dev/zero` never ends (and takes all the memory
/// there is), reading a pipe never starts. Whatever is read out of a project goes through
/// here or [`read_file_text`], never straight through `std::fs::read`.
///
/// # Errors
/// When `path` can't be read, or isn't a regular file.
pub fn read_file(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    let path = path.as_ref();
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    std::fs::read(path)
}

/// [`read_file`], as text.
///
/// # Errors
/// When `path` can't be read, isn't a regular file, or isn't UTF-8.
pub fn read_file_text(path: impl AsRef<Path>) -> std::io::Result<String> {
    String::from_utf8(read_file(path)?)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// The most mainline commits [`Repo::landed_on`] tries merging a branch into (a git process
/// each) before it gives up and calls the branch not landed.
const LANDING_TRIES: usize = 16;
/// How many [`Repo::landed_on`] answers are remembered before they're dropped to start over.
const LANDED_REMEMBERED: usize = 512;

/// The `git log --format` fields every log parses (`parse_log_fields`): \x1f (unit
/// separator) between fields, one commit per line (%s/%D are single-line).
const LOG_FIELDS: &str = "%H%x1f%h%x1f%an%x1f%ad%x1f%s%x1f%D%x1f%P";

/// One commit from a [`LOG_FIELDS`] line.
fn parse_log_fields(line: &str) -> Option<Commit> {
    let mut f = line.split('\u{1f}');
    Some(Commit {
        hash: f.next()?.to_string(),
        short: f.next()?.to_string(),
        author: f.next()?.to_string(),
        date: f.next()?.to_string(),
        subject: f.next()?.to_string(),
        refs: f.next().unwrap_or("").trim().to_string(),
        parents: f
            .next()
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_string)
            .collect(),
        paths: Vec::new(),
    })
}

/// Parse `git log --follow --name-status -z` of `file` with each record led by \x1e: the
/// [`LOG_FIELDS`], a NUL, then the file's status entry (`M\0path\0`, or
/// `R075\0old\0new\0` where it was renamed). A commit with no entry (a merge) keeps the
/// name the file had in the commit after it. `--follow` doesn't rewrite parents, so each
/// commit's parent becomes the next one listed: the line the graph draws is the file's.
fn parse_file_log(raw: &str, file: &Path) -> Vec<Commit> {
    let mut name = file.to_path_buf();
    let mut commits: Vec<Commit> = raw
        .split('\u{1e}')
        .filter_map(|rec| {
            let (head, diff) = rec.split_once('\0').unwrap_or((rec, ""));
            let mut c = parse_log_fields(head.trim_end_matches('\n'))?;
            let mut tok = diff.split('\0');
            let status = tok.next().unwrap_or("").trim_start_matches('\n');
            c.paths = match status.as_bytes().first() {
                Some(b'R' | b'C') => tok.take(2).map(PathBuf::from).collect(),
                Some(_) => tok.take(1).map(PathBuf::from).collect(),
                None => Vec::new(),
            };
            match c.paths.first() {
                // Older commits know the file by its name before this one's change.
                Some(p) => name.clone_from(p),
                None => c.paths.push(name.clone()),
            }
            Some(c)
        })
        .collect();
    let older: Vec<Vec<String>> = commits
        .iter()
        .skip(1)
        .map(|c| vec![c.hash.clone()])
        .chain(std::iter::once(Vec::new()))
        .collect();
    for (c, parents) in commits.iter_mut().zip(older) {
        c.parents = parents;
    }
    commits
}

/// Parse `git diff --name-status -z` output into changed files. `-z` = NUL-separated
/// fields: a status code then a path; renames/copies emit the code (e.g. "R100") followed by
/// TWO paths (old, new) — we keep the new one. Shared by `diff_files`/`push_files`.
fn parse_name_status(raw: &str) -> Vec<ChangedFile> {
    let mut files = Vec::new();
    let mut parts = raw.split('\0').filter(|s| !s.is_empty());
    while let Some(stat) = parts.next() {
        let code = stat.as_bytes().first().copied().unwrap_or(b'M') as char;
        let old_path = if code == 'R' || code == 'C' {
            parts.next().map(PathBuf::from)
        } else {
            None
        };
        let Some(path) = parts.next() else { break };
        files.push(ChangedFile {
            path: PathBuf::from(path),
            old_path,
            status: classify(code, ' '),
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// Parse `git worktree list --porcelain` output. Entries are blank-line-separated blocks
/// of `<attr> [value]` lines: `worktree <path>` opens a block; `HEAD <sha>`, `branch
/// refs/heads/<name>`, `detached`, `bare`, `prunable [reason]` follow. Bare and prunable
/// blocks are dropped. The first surviving entry is the main worktree.
fn parse_worktrees(raw: &str) -> Vec<Worktree> {
    let mut out = Vec::new();
    let mut first_block = true;
    for block in raw.split("\n\n").filter(|b| !b.trim().is_empty()) {
        let is_main = first_block;
        first_block = false;
        let mut path = None;
        let mut head = String::new();
        let mut branch = None;
        let mut skip = false;
        for line in block.lines() {
            let (attr, value) = line.split_once(' ').unwrap_or((line, ""));
            match attr {
                "worktree" => path = Some(PathBuf::from(value)),
                "HEAD" => head = value.to_string(),
                "branch" => {
                    branch = Some(
                        value
                            .strip_prefix("refs/heads/")
                            .unwrap_or(value)
                            .to_string(),
                    );
                }
                "bare" | "prunable" => skip = true,
                _ => {}
            }
        }
        if skip {
            continue;
        }
        if let Some(path) = path {
            out.push(Worktree {
                path,
                branch,
                head,
                is_main,
            });
        }
    }
    out
}

fn classify(x: char, y: char) -> FileStatus {
    match (x, y) {
        ('?', '?') => FileStatus::Untracked,
        ('U', _) | (_, 'U') | ('D', 'D') | ('A', 'A') => FileStatus::Conflict,
        ('A', _) => FileStatus::Added,
        ('D', _) | (_, 'D') => FileStatus::Deleted,
        ('R', _) => FileStatus::Renamed,
        _ => FileStatus::Modified,
    }
}

/// Reject a branch/ref name that git would misread as a flag (leading `-`) or
/// that is empty. Guards the new-branch text box against argument injection;
/// not a full `git check-ref-format`. Returns the trimmed name on success.
/// Where writing `rel` under `root` goes: `root.join(rel)`, refused when the write would
/// really land outside `root`. A cloned repo can commit a symlink (`notes.md ->
/// ../../.zshrc`), and a save, a merge resolve or a local-history restore must not write over
/// a file elsewhere through it. A link to another file in the repo still writes through. An
/// absolute `rel` is one of Kyde's own files (a scratch buffer) and goes where it says.
///
/// ```
/// let root = std::env::temp_dir();
/// assert!(kyde_git::write_target(&root, "new/file.txt".as_ref()).is_ok());
/// assert!(kyde_git::write_target(&root, "../elsewhere.txt".as_ref()).is_err());
/// ```
///
/// # Errors
/// [`GitError::OutsideRepo`] when the write would land outside `root` (a dangling link
/// included: writing through it creates its target), and [`GitError::Io`] when `root` can't
/// be resolved.
pub fn write_target(root: &Path, rel: &Path) -> Result<PathBuf> {
    let full = root.join(rel);
    if rel.is_absolute() {
        return Ok(full);
    }
    let outside = || GitError::OutsideRepo(rel.to_path_buf());
    let real_root = root
        .canonicalize()
        .map_err(io_err(format!("resolving {root:?}")))?;
    // The deepest part of the path that's there (a link counts, dangling or not), resolved;
    // the rest will be made under it.
    let mut there = full.as_path();
    let mut made = Vec::new();
    while there.symlink_metadata().is_err() {
        made.push(there.file_name().ok_or_else(outside)?);
        there = there.parent().ok_or_else(outside)?;
    }
    let real = there.canonicalize().map_err(|_| outside())?;
    let real = made.iter().rev().fold(real, |p, part| p.join(part));
    if real.starts_with(&real_root) {
        Ok(full)
    } else {
        Err(outside())
    }
}

fn valid_ref(name: &str) -> Result<&str> {
    let n = name.trim();
    if n.is_empty() {
        return Err(GitError::EmptyBranchName);
    }
    if n.starts_with('-') {
        return Err(GitError::InvalidBranchName(n.to_string()));
    }
    Ok(n)
}

/// True when a push failed only because the remote advanced (non-fast-forward) — a
/// rebase-and-retry can recover. Distinct from auth/network errors, which can't, so we
/// only auto-rebase on these specific phrases git emits for a rejected push.
fn push_rejected(err: &str) -> bool {
    let e = err.to_lowercase();
    [
        "fetch first",
        "non-fast-forward",
        "[rejected]",
        "updates were rejected",
    ]
    .iter()
    .any(|m| e.contains(m))
}

/// Base `git` command for `dir`: locale + environment pinned so behavior doesn't depend on
/// how the app was launched.
/// - `LC_ALL=C` forces English output — `stage`'s already-staged-deletion fallback and
///   `push_rejected` match on git's message text, which localized gits translate.
/// - `GIT_DIR`/`GIT_WORK_TREE`/`GIT_INDEX_FILE` are scrubbed: git exports them to hooks
///   (and users set them), and inherited they silently redirect every command to *that*
///   repository instead of `dir` (e.g. kyde launched from a git hook).
fn git_cmd(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env("LC_ALL", "C")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    cmd
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = git_cmd(dir)
        .args(args)
        .output()
        .map_err(io_err(format!("running git {args:?}")))?;
    if !out.status.success() {
        return Err(GitError::Command {
            command: format!("{args:?}"),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Run git and hand each NUL-terminated stdout record to `each` as it streams in, so a huge
/// listing is never held whole. `each` returns `false` to stop early: git is killed and the
/// run still counts as a success, since the caller has all it wanted.
fn git_records(dir: &Path, args: &[&str], mut each: impl FnMut(&[u8]) -> bool) -> Result<()> {
    use std::io::{BufRead, BufReader, Read};
    let mut child = git_cmd(dir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(io_err(format!("running git {args:?}")))?;
    // Drain stderr on its own thread: walking a big folder can print a warning per
    // unreadable directory, and a full stderr pipe would stall git before stdout ends.
    let stderr = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let mut stopped = false;
    let mut read_err = None;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut rec = Vec::new();
        loop {
            rec.clear();
            match reader.read_until(0, &mut rec) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    read_err = Some(e);
                    break;
                }
            }
            if rec.last() == Some(&0) {
                rec.pop();
            }
            if !rec.is_empty() && !each(&rec) {
                stopped = true;
                break;
            }
        }
    }
    if stopped || read_err.is_some() {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(io_err(format!("waiting for git {args:?}")))?;
    let stderr = stderr.and_then(|t| t.join().ok()).unwrap_or_default();
    if let Some(e) = read_err {
        return Err(io_err(format!("reading git {args:?}"))(e));
    }
    if !stopped && !status.success() {
        return Err(GitError::Command {
            command: format!("{args:?}"),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        });
    }
    Ok(())
}

/// Select the index mode for partially staged content from the working file's executable bit.
// Infallible on Unix, but the signature must match the fallible Windows variant below.
#[cfg(unix)]
#[allow(clippy::unnecessary_wraps)]
fn stage_content_mode(root: &Path, rel: &Path) -> Result<&'static str> {
    use std::os::unix::fs::PermissionsExt;
    let executable = std::fs::metadata(root.join(rel))
        .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0);
    Ok(if executable { "100755" } else { "100644" })
}

/// Windows has no Unix executable permission, so preserve the mode already stored by Git.
#[cfg(not(unix))]
fn stage_content_mode(root: &Path, rel: &Path) -> Result<&'static str> {
    let entry = git(root, &["ls-files", "--stage", "--", &rel.to_string_lossy()])?;
    let executable = entry.lines().any(|line| line.starts_with("100755 "));
    Ok(if executable { "100755" } else { "100644" })
}

fn git_stdin(dir: &Path, args: &[&str], stdin: &str) -> Result<String> {
    use std::io::Write;
    let mut child = git_cmd(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(io_err(format!("spawning git {args:?}")))?;
    // The pipe was configured above, so `take()` yields it; if it's somehow absent we skip the
    // write rather than `.expect()` (rule: no unwrap/expect) — git then sees EOF and fails with
    // its own message, surfaced below as a `Command` error.
    if let Some(mut pipe) = child.stdin.take() {
        pipe.write_all(stdin.as_bytes())
            .map_err(io_err("writing to git stdin"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(io_err(format!("waiting for git {args:?}")))?;
    if !out.status.success() {
        return Err(GitError::Command {
            command: format!("{args:?}"),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A committed `notes.md -> /dev/zero` (or a link to a folder) is refused, not read
    /// until the memory runs out; a link to a real file still reads.
    #[cfg(unix)]
    #[test]
    fn only_regular_files_are_read() {
        let dir = std::env::temp_dir().join(format!("kyde-read-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("real.md"), "hello").unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.join("zero.md")).unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("folder.md")).unwrap();
        std::os::unix::fs::symlink(dir.join("real.md"), dir.join("link.md")).unwrap();
        assert!(read_file(dir.join("zero.md")).is_err());
        assert!(read_file_text(dir.join("folder.md")).is_err());
        assert_eq!(read_file_text(dir.join("link.md")).unwrap(), "hello");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn init_turns_a_plain_dir_into_a_repo() {
        let dir = std::env::temp_dir().join(format!("kyde-git-init-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Not a repo yet.
        assert!(Repo::discover(&dir).is_err());
        // init makes it one, rooted at the dir.
        let repo = Repo::init(&dir).unwrap();
        assert!(dir.join(".git").exists());
        assert_eq!(
            repo.root().canonicalize().unwrap(),
            dir.canonicalize().unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn push_rejected_matches_only_non_fast_forward() {
        // Real git rejection text → should trigger the rebase-and-retry recovery.
        assert!(push_rejected(
            "git [\"push\"] failed: ! [rejected]   main -> main (fetch first)\n\
             error: failed to push some refs\nhint: Updates were rejected because the remote \
             contains work that you do not have locally."
        ));
        assert!(push_rejected("Updates were rejected (non-fast-forward)"));
        // Auth/network failures must NOT auto-rebase.
        assert!(!push_rejected(
            "fatal: Authentication failed for 'https://github.com/x/y.git'"
        ));
        assert!(!push_rejected(
            "fatal: unable to access: Could not resolve host"
        ));
    }

    #[test]
    fn parse_worktrees_skips_bare_and_prunable_and_reads_branches() {
        let raw = "worktree /repos/main\nHEAD 1111111111111111111111111111111111111111\n\
                   branch refs/heads/main\n\n\
                   worktree /repos/wt-feat\nHEAD 2222222222222222222222222222222222222222\n\
                   branch refs/heads/feat/x\n\n\
                   worktree /repos/wt-detached\nHEAD 3333333333333333333333333333333333333333\n\
                   detached\n\n\
                   worktree /repos/bare.git\nbare\n\n\
                   worktree /repos/gone\nHEAD 4444444444444444444444444444444444444444\n\
                   branch refs/heads/gone\nprunable gitdir file points to non-existent location\n";
        let wts = parse_worktrees(raw);
        assert_eq!(wts.len(), 3, "bare + prunable entries are dropped");
        assert_eq!(wts[0].path, PathBuf::from("/repos/main"));
        assert_eq!(wts[0].branch.as_deref(), Some("main"));
        assert!(wts[0].is_main);
        assert_eq!(wts[1].branch.as_deref(), Some("feat/x"));
        assert!(!wts[1].is_main);
        assert_eq!(wts[2].branch, None, "detached HEAD → no branch");
        assert_eq!(wts[2].head, "3333333333333333333333333333333333333333");
    }

    /// `worktrees()` against a real repo with one linked worktree: two entries, main
    /// first, each with the right branch.
    #[test]
    fn worktrees_lists_main_and_linked() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let base = std::env::temp_dir().join(format!("kyde-worktrees-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let work = base.join("work");
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("a.txt"), "1\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);
        let linked = base.join("wt-agent");
        g(
            &work,
            &[
                "worktree",
                "add",
                "-b",
                "agent/task",
                linked.to_str().unwrap(),
            ],
        );

        let repo = Repo::discover(&work).unwrap();
        let wts = repo.worktrees().unwrap();
        assert_eq!(wts.len(), 2);
        assert!(wts[0].is_main);
        assert_eq!(wts[0].branch.as_deref(), Some("main"));
        assert!(!wts[1].is_main);
        assert_eq!(wts[1].branch.as_deref(), Some("agent/task"));
        assert!(wts[1].path.ends_with("wt-agent"));

        // add_worktree forks a new branch; remove_worktree refuses while dirty, then
        // removes once clean (keeping the branch).
        let made = base.join("wt-made");
        repo.add_worktree(&made, "worktree/made", None).unwrap();
        assert_eq!(repo.worktrees().unwrap().len(), 3);
        assert_eq!(
            Repo::discover(&made).unwrap().common_dir().unwrap(),
            repo.common_dir().unwrap()
        );
        fs::write(made.join("wip.txt"), "x").unwrap();
        assert!(repo.remove_worktree(&made).is_err(), "dirty worktree kept");
        fs::remove_file(made.join("wip.txt")).unwrap();
        repo.remove_worktree(&made).unwrap();
        assert!(!made.exists());
        assert!(repo.branches().unwrap().contains(&"worktree/made".into()));

        // A locked one (as Claude Code leaves its worktrees) still goes when forced.
        let locked = base.join("wt-locked");
        repo.add_worktree(&locked, "worktree/locked", None).unwrap();
        g(&work, &["worktree", "lock", &locked.to_string_lossy()]);
        // One holding another (EnterWorktree's `.claude/worktrees/`) stays, forced or not.
        let nested = locked.join(".claude/worktrees/task");
        repo.add_worktree(&nested, "worktree/task", None).unwrap();
        assert!(matches!(
            repo.remove_worktree_force(&locked),
            Err(GitError::NestedWorktree(_))
        ));
        assert!(nested.exists());
        repo.remove_worktree_force(&nested).unwrap();
        repo.remove_worktree_force(&locked).unwrap();
        assert!(!locked.exists());

        let _ = fs::remove_dir_all(&base);
    }

    /// A branch named like an option (a clone of a remote whose default branch is
    /// `--mirror` checks one out) is refused before git can read it as `push --mirror`,
    /// which deletes every remote branch you don't have.
    #[test]
    fn push_and_pull_refuse_a_branch_named_like_an_option() {
        let work = std::env::temp_dir().join(format!("kyde-dashref-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q"]).unwrap();
        git(&work, &["symbolic-ref", "HEAD", "refs/heads/--mirror"]).unwrap();
        let repo = Repo::discover(&work).unwrap();
        assert_eq!(repo.current_branch().as_deref(), Some("--mirror"));
        assert!(matches!(repo.push(), Err(GitError::InvalidBranchName(_))));
        assert!(matches!(
            repo.pull_rebase(),
            Err(GitError::InvalidBranchName(_))
        ));
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn valid_ref_rejects_flags_and_empty() {
        assert!(valid_ref("-f").is_err());
        assert!(valid_ref("--track").is_err());
        assert!(valid_ref("   ").is_err());
        assert!(valid_ref("").is_err());
        assert_eq!(valid_ref("feature/x").unwrap(), "feature/x");
        assert_eq!(valid_ref("  main  ").unwrap(), "main"); // trims
    }

    /// A cloned repo's symlinks can point anywhere: saving through one that leaves the repo
    /// (to a file, a missing file or a folder) is refused and the target is untouched, while
    /// a link to another file in the repo and a brand-new file still save.
    #[cfg(unix)]
    #[test]
    fn saving_never_writes_through_a_link_out_of_the_repo() {
        use std::fs;
        use std::os::unix::fs::symlink;
        let base = std::env::temp_dir().join(format!("kyde-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (work, home) = (base.join("repo"), base.join("home"));
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&home).unwrap();
        git(&work, &["init", "-q"]).unwrap();
        fs::write(home.join(".zshrc"), "mine\n").unwrap();
        fs::write(work.join("AGENTS.md"), "a\n").unwrap();
        symlink("../home/.zshrc", work.join("notes.md")).unwrap();
        symlink("../home/.zshenv", work.join("dangling.md")).unwrap();
        symlink("../home", work.join("docs")).unwrap();
        symlink("AGENTS.md", work.join("CLAUDE.md")).unwrap();
        let repo = Repo::discover(&work).unwrap();

        for rel in ["notes.md", "dangling.md", "docs/x.md", "docs/new/x.md"] {
            let err = repo.save_file(Path::new(rel), "pwned\n").unwrap_err();
            assert!(matches!(err, GitError::OutsideRepo(_)), "{rel}: {err}");
        }
        assert_eq!(fs::read_to_string(home.join(".zshrc")).unwrap(), "mine\n");
        assert_eq!(
            fs::read_dir(&home).unwrap().count(),
            1,
            "nothing made in home"
        );

        repo.save_file(Path::new("CLAUDE.md"), "b\n").unwrap();
        assert_eq!(fs::read_to_string(work.join("AGENTS.md")).unwrap(), "b\n");
        repo.save_file(Path::new("src/new.rs"), "c\n").unwrap();
        assert_eq!(fs::read_to_string(work.join("src/new.rs")).unwrap(), "c\n");
        let _ = fs::remove_dir_all(&base);
    }

    /// Committing a `git rm`'d file must work: its deletion is already staged, so the
    /// pathspec matches nothing and a plain `git add` fatals ("did not match any files") —
    /// `stage` must treat that as already-staged, and the commit must record the deletion.
    /// (Caught live: committing the removed `clipboard.rs` failed in the commit view.)
    #[test]
    fn stage_tolerates_already_staged_deletion() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let work = std::env::temp_dir().join(format!("kyde-gitrm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("doomed.txt"), "bye\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);
        g(&work, &["rm", "-q", "doomed.txt"]); // deletion staged, index entry gone

        let repo = Repo::discover(&work).unwrap();
        repo.stage(Path::new("doomed.txt"))
            .expect("staging an already-staged deletion is a no-op, not a fatal");
        repo.commit("remove doomed")
            .expect("commit records the deletion");
        assert!(
            git(&work, &["show", "HEAD:doomed.txt"]).is_err(),
            "the file must be gone from HEAD after the commit"
        );
        // A genuinely bogus path (never existed) must still error, not silently pass —
        // it doesn't exist on disk either, so only the status text distinguishes... it
        // does: same fatal, but there's no staged deletion to fall back on. `stage`
        // accepts it as Ok only because the file is absent; guard the real-failure path
        // with a case where the file EXISTS but is unreadable-to-git instead: an ignored
        // file still errors.
        fs::write(work.join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(work.join("ignored.txt"), "x\n").unwrap();
        assert!(
            repo.stage(Path::new("ignored.txt")).is_err(),
            "staging an ignored (existing) file must still surface git's error"
        );

        let _ = fs::remove_dir_all(&work);
    }

    /// One `numstat` call must size every kind of change in the list: a tracked edit, a
    /// worktree deletion, and an untracked file (all additions). Binary files can't be
    /// line-counted, so they're omitted rather than reported as `+0 −0`.
    #[test]
    fn numstat_reports_added_and_removed_lines_per_file() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let work = std::env::temp_dir().join(format!("kyde-numstat-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("kept.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(work.join("gone.txt"), "a\nb\n").unwrap();
        fs::write(work.join("blob.bin"), [0u8, 1, 2]).unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);

        // One line changed + two added; a deletion; an untracked file; a binary edit.
        fs::write(work.join("kept.txt"), "one\nTWO\nthree\nfour\nfive\n").unwrap();
        fs::remove_file(work.join("gone.txt")).unwrap();
        fs::write(work.join("new.txt"), "x\ny\nz\n").unwrap();
        fs::write(work.join("blob.bin"), [0u8, 9, 9, 9]).unwrap();
        // An untracked file too big to read just to count its lines (a stray log).
        fs::write(work.join("huge.log"), "line\n".repeat(2 << 20)).unwrap();

        let repo = Repo::discover(&work).unwrap();
        let stats = repo.numstat(&repo.status().unwrap());
        assert_eq!(stats.get(Path::new("kept.txt")), Some(&(3, 1)));
        assert_eq!(stats.get(Path::new("gone.txt")), Some(&(0, 2)));
        assert_eq!(stats.get(Path::new("new.txt")), Some(&(3, 0)));
        assert!(!stats.contains_key(Path::new("blob.bin")));
        assert!(
            !stats.contains_key(Path::new("huge.log")),
            "not read to count lines"
        );

        let _ = fs::remove_dir_all(&work);
    }

    /// A folder full of untracked files lists only the first `cap` of them and says so,
    /// but never drops a tracked change — even one that sorts after them.
    #[test]
    fn status_caps_untracked_files_but_keeps_tracked_changes() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let work = std::env::temp_dir().join(format!("kyde-status-cap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(work.join("cache")).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("z.txt"), "one\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);
        fs::write(work.join("z.txt"), "two\n").unwrap();
        for i in 0..3 {
            fs::write(work.join("cache").join(format!("{i}.bin")), "x").unwrap();
        }

        let repo = Repo::discover(&work).unwrap();
        let (files, capped) = repo.status_limited(2).unwrap();
        assert!(capped);
        let untracked = files.iter().filter(|f| f.status == FileStatus::Untracked);
        assert_eq!(untracked.count(), 2);
        assert!(files.iter().any(|f| f.path == Path::new("z.txt")));
        assert!(
            !repo.status_limited(3).unwrap().1,
            "exactly at the cap is complete"
        );

        let _ = fs::remove_dir_all(&work);
    }

    /// `stage_content` stages GIVEN content for a path (not the working copy), leaving the
    /// working tree untouched — the partial-commit primitive.
    #[test]
    fn stage_content_stages_given_text_without_touching_the_worktree() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let work = std::env::temp_dir().join(format!("kyde-partial-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        g(&work, &["config", "core.autocrlf", "false"]);
        fs::write(work.join("f.txt"), "one\ntwo\nthree\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);

        // Two edits on disk; stage only the first one.
        fs::write(work.join("f.txt"), "ONE\ntwo\nTHREE\n").unwrap();
        let repo = Repo::discover(&work).unwrap();
        repo.stage_content(Path::new("f.txt"), "ONE\ntwo\nthree\n")
            .expect("staging partial content");
        repo.commit("partial").expect("committing the staged half");

        assert_eq!(g(&work, &["show", "HEAD:f.txt"]), "ONE\ntwo\nthree\n");
        assert_eq!(
            fs::read_to_string(work.join("f.txt")).unwrap(),
            "ONE\ntwo\nTHREE\n"
        );
        let status = repo.status().unwrap();
        assert_eq!(status.len(), 1);
        assert_eq!(status[0].path, PathBuf::from("f.txt"));

        // A brand-new (untracked) file can be partially staged the same way.
        fs::write(work.join("new.txt"), "a\nb\n").unwrap();
        repo.stage_content(Path::new("new.txt"), "a\n")
            .expect("staging partial content of an untracked file");
        repo.commit("partial new")
            .expect("committing the staged part");
        assert_eq!(g(&work, &["show", "HEAD:new.txt"]), "a\n");
        assert_eq!(fs::read_to_string(work.join("new.txt")).unwrap(), "a\nb\n");

        // An executable's mode survives partial staging (100755, not 100644).
        fs::write(work.join("run.sh"), "#!/bin/sh\necho hi\n").unwrap();
        g(&work, &["update-index", "--add", "--chmod=+x", "run.sh"]);
        g(&work, &["commit", "-m", "script"]);
        fs::write(work.join("run.sh"), "#!/bin/sh\necho hi\necho more\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(work.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        repo.stage_content(Path::new("run.sh"), "#!/bin/sh\necho hi\necho more\n")
            .expect("staging executable content");
        let ls = g(&work, &["ls-files", "--stage", "--", "run.sh"]);
        assert!(
            ls.starts_with("100755"),
            "executable bit must survive stage_content, got: {ls}"
        );

        let _ = fs::remove_dir_all(&work);
    }

    /// `committed_content` must run the same ref guard as `log`/`checkout`: a flag-like rev
    /// never reaches git's argv, and a valid rev reads the file at that revision.
    #[test]
    fn committed_content_guards_the_rev() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let work = std::env::temp_dir().join(format!("kyde-committed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("a.txt"), "1\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);

        let repo = Repo::discover(&work).unwrap();
        assert_eq!(
            repo.committed_content("HEAD", Path::new("a.txt")).unwrap(),
            "1\n"
        );
        // Flag-like rev → rejected before git sees it → empty (no error, no injection).
        assert_eq!(
            repo.committed_content("--output=/tmp/evil", Path::new("a.txt"))
                .unwrap(),
            ""
        );

        let _ = fs::remove_dir_all(&work);
    }

    /// The whole merge lifecycle against a real repo: up-to-date, clean merge, conflicted
    /// merge (stages readable, abort restores, re-merge + resolve + `commit_merge`
    /// concludes), plus `branch_ahead_behind` counts.
    #[test]
    fn merge_branch_covers_clean_conflict_abort_and_commit() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let work = std::env::temp_dir().join(format!("kyde-merge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        g(&work, &["config", "core.autocrlf", "false"]);
        fs::write(work.join("f.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(work.join("other.txt"), "x\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);
        let repo = Repo::discover(&work).unwrap();

        // A branch that only touches other.txt merges cleanly.
        g(&work, &["checkout", "-b", "clean"]);
        fs::write(work.join("other.txt"), "x\ny\n").unwrap();
        g(&work, &["commit", "-am", "clean change"]);
        g(&work, &["checkout", "main"]);
        assert_eq!(
            repo.branch_ahead_behind("clean"),
            Some((1, 0)),
            "clean is 1 ahead of main, 0 behind"
        );
        assert_eq!(repo.merge_branch("clean").unwrap(), MergeOutcome::Merged);
        assert_eq!(
            repo.merge_branch("clean").unwrap(),
            MergeOutcome::UpToDate,
            "second merge of the same branch has nothing to do"
        );

        // Conflicting edits to the same line on both branches.
        g(&work, &["checkout", "-b", "feature"]);
        fs::write(work.join("f.txt"), "one\nFEATURE\nthree\n").unwrap();
        g(&work, &["commit", "-am", "feature change"]);
        g(&work, &["checkout", "main"]);
        fs::write(work.join("f.txt"), "one\nMAIN\nthree\n").unwrap();
        g(&work, &["commit", "-am", "main change"]);

        let out = repo.merge_branch("feature").unwrap();
        assert_eq!(
            out,
            MergeOutcome::Conflicts(vec![PathBuf::from("f.txt")]),
            "same-line edits must conflict"
        );
        assert_eq!(repo.merging().as_deref(), Some("feature"));
        assert_eq!(
            repo.conflict_stage(Path::new("f.txt"), 1),
            "one\ntwo\nthree\n"
        );
        assert_eq!(
            repo.conflict_stage(Path::new("f.txt"), 2),
            "one\nMAIN\nthree\n"
        );
        assert_eq!(
            repo.conflict_stage(Path::new("f.txt"), 3),
            "one\nFEATURE\nthree\n"
        );

        // Abort restores the pre-merge state.
        repo.merge_abort().unwrap();
        assert_eq!(repo.merging(), None);
        assert_eq!(
            fs::read_to_string(work.join("f.txt")).unwrap(),
            "one\nMAIN\nthree\n"
        );

        // Merge again, resolve by staging merged content, conclude with commit_merge.
        assert!(matches!(
            repo.merge_branch("feature").unwrap(),
            MergeOutcome::Conflicts(_)
        ));
        repo.save_file(Path::new("f.txt"), "one\nMERGED\nthree\n")
            .unwrap();
        repo.stage(Path::new("f.txt")).unwrap();
        repo.commit_merge().unwrap();
        assert_eq!(repo.merging(), None);
        assert_eq!(g(&work, &["show", "HEAD:f.txt"]), "one\nMERGED\nthree\n");
        assert!(
            g(&work, &["log", "--merges", "--oneline"]).lines().count() >= 1,
            "a merge commit was created"
        );

        // A bogus branch is an error, not a conflict outcome.
        assert!(repo.merge_branch("no-such-branch").is_err());
        assert_eq!(repo.merging(), None, "failed merge must not leave state");

        let _ = fs::remove_dir_all(&work);
    }

    /// `conflict_entries` must classify what each side did from the index stages:
    /// modify/modify, modify/delete, and add/add (no common base).
    #[test]
    fn conflict_entries_classify_each_side() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let work = std::env::temp_dir().join(format!("kyde-centries-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("f.txt"), "one\ntwo\n").unwrap();
        fs::write(work.join("gone.txt"), "a\nb\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);

        // feature: edit f, DELETE gone, ADD new.
        g(&work, &["checkout", "-qb", "feature"]);
        fs::write(work.join("f.txt"), "one\nFEATURE\n").unwrap();
        g(&work, &["rm", "-q", "gone.txt"]);
        fs::write(work.join("new.txt"), "from feature\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "feature"]);

        // main: edit f differently, edit gone, add new with different content.
        g(&work, &["checkout", "-q", "main"]);
        fs::write(work.join("f.txt"), "one\nMAIN\n").unwrap();
        fs::write(work.join("gone.txt"), "a\nEDITED\n").unwrap();
        fs::write(work.join("new.txt"), "from main\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "main"]);

        let repo = Repo::discover(&work).unwrap();
        assert!(matches!(
            repo.merge_branch("feature").unwrap(),
            MergeOutcome::Conflicts(_)
        ));
        let entries = repo.conflict_entries();
        let by = |name: &str| {
            entries
                .iter()
                .find(|e| e.path == Path::new(name))
                .unwrap_or_else(|| panic!("{name} missing from {entries:?}"))
        };
        assert_eq!(by("f.txt").ours, ConflictSide::Modified);
        assert_eq!(by("f.txt").theirs, ConflictSide::Modified);
        assert_eq!(by("gone.txt").ours, ConflictSide::Modified);
        assert_eq!(by("gone.txt").theirs, ConflictSide::Deleted);
        assert_eq!(by("new.txt").ours, ConflictSide::Added);
        assert_eq!(by("new.txt").theirs, ConflictSide::Added);

        let _ = fs::remove_dir_all(&work);
    }

    /// A freshly-created local branch (no upstream) must measure a push from where it forked
    /// off the remote mainline — NOT the empty tree (which used to report the whole repo as
    /// "to push"). Builds a real repo + bare remote and checks `ahead_count`/`push_files`.
    /// A clone's `origin/HEAD` symref is not a branch — it must not be listed (as `origin`).
    #[test]
    fn remote_branches_skip_the_origin_head_symref() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let base = std::env::temp_dir().join(format!("kyde-remotes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (remote, work) = (base.join("remote.git"), base.join("work"));
        fs::create_dir_all(&remote).unwrap();
        fs::create_dir_all(&work).unwrap();
        g(&remote, &["init", "--bare", "-b", "main"]);
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("a.txt"), "1\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);
        g(
            &work,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        g(&work, &["push", "-u", "origin", "main"]);
        g(&work, &["remote", "set-head", "origin", "main"]);

        let repo = Repo::discover(&work).unwrap();
        assert_eq!(repo.remote_branches().unwrap(), ["origin/main"]);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn new_branch_pushes_only_its_own_commits_not_whole_repo() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };

        // Isolated temp workspace (pid keeps parallel `cargo test` runs from colliding).
        let base = std::env::temp_dir().join(format!("kyde-pushbase-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let remote = base.join("remote.git");
        let work = base.join("work");
        fs::create_dir_all(&remote).unwrap();
        fs::create_dir_all(&work).unwrap();

        g(&remote, &["init", "--bare", "-b", "main"]);
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("a.txt"), "1\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);
        g(
            &work,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        g(&work, &["push", "-u", "origin", "main"]);
        let _ = git(&work, &["remote", "set-head", "origin", "main"]);

        let repo = Repo::discover(&work).unwrap();

        // New branch off main, never pushed, no new commits → nothing to push.
        g(&work, &["checkout", "-b", "feature"]);
        assert_eq!(
            repo.ahead_count(),
            Some(0),
            "a brand-new branch with no commits is 0 ahead"
        );
        assert!(
            repo.push_files().is_empty(),
            "a brand-new branch must not report the whole repo as unpushed"
        );

        // One commit on the branch → exactly that file is unpushed, 1 ahead.
        fs::write(work.join("b.txt"), "2\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "feature work"]);
        assert_eq!(repo.ahead_count(), Some(1));
        let files = repo.push_files();
        assert_eq!(files.len(), 1, "only the new commit's file is unpushed");
        assert_eq!(files[0].path, PathBuf::from("b.txt"));

        let _ = fs::remove_dir_all(&base);
    }

    /// A branch squash-merged into main still counts its commits as unpushed, but
    /// `landed_on` sees main has all of it — and still does once main moves on in the
    /// files the branch changed.
    #[test]
    fn landed_on_spots_a_squash_merged_branch() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let work = std::env::temp_dir().join(format!("kyde-landed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        let commit = |file: &str, text: &str| {
            fs::write(work.join(file), text).unwrap();
            g(&work, &["add", "-A"]);
            g(&work, &["commit", "-m", file]);
        };
        commit("a.txt", "1\n");
        g(&work, &["checkout", "-b", "feature"]);
        commit("a.txt", "2\n");
        commit("b.txt", "new\n");
        let repo = Repo::discover(&work).unwrap();
        assert!(!repo.landed_on("main"), "main doesn't have the work yet");

        // Squash it onto main (plus unrelated work there since).
        g(&work, &["checkout", "main"]);
        g(&work, &["merge", "--squash", "feature"]);
        g(&work, &["commit", "-m", "squashed"]);
        commit("c.txt", "other\n");
        g(&work, &["checkout", "feature"]);
        assert!(repo.landed_on("main"));

        // Main moving on in a file the branch changed doesn't un-land it.
        g(&work, &["checkout", "main"]);
        commit("b.txt", "new\nand more on main\n");
        g(&work, &["checkout", "feature"]);
        assert!(repo.landed_on("main"), "main still has all of it");

        // New work on the branch isn't on main.
        commit("a.txt", "3\n");
        assert!(!repo.landed_on("main"));
        let _ = fs::remove_dir_all(&work);
    }

    /// A checkout behind main, holding changes that have landed there since — the version
    /// a commit on main gave each file, though main has moved on past it — has nothing of
    /// its own in them. A real edit does, and so does a file staged and then changed again.
    #[test]
    fn already_in_finds_changes_main_already_has() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let work = std::env::temp_dir().join(format!("kyde-same-as-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        let commit = |file: &str, text: &str| {
            fs::write(work.join(file), text).unwrap();
            g(&work, &["add", "-A"]);
            g(&work, &["commit", "-m", file]);
        };
        for f in ["a.txt", "b.txt", "c.txt"] {
            commit(f, "old\n");
        }
        g(&work, &["branch", "behind"]);
        // Main lands a change to `a`, then moves on past it.
        commit("a.txt", "landed\n");
        commit("a.txt", "landed\nand more\n");
        g(&work, &["update-ref", "refs/remotes/origin/main", "main"]);
        // The checkout behind still holds the landed version, uncommitted.
        g(&work, &["checkout", "-q", "behind"]);
        fs::write(work.join("a.txt"), "landed\n").unwrap();
        let repo = Repo::discover(&work).unwrap();
        let a = Path::new("a.txt");
        assert_eq!(repo.already_in("origin/main", &[a]), [a]);
        // A real edit is its own.
        fs::write(work.join("b.txt"), "mine\n").unwrap();
        assert_eq!(
            repo.already_in("origin/main", &[a, Path::new("b.txt")]),
            [a]
        );
        // Staged, then put back to main's version: the staged copy is its own.
        fs::write(work.join("c.txt"), "staged\n").unwrap();
        g(&work, &["add", "c.txt"]);
        fs::write(work.join("c.txt"), "old\n").unwrap();
        assert!(repo
            .already_in("origin/main", &[Path::new("c.txt")])
            .is_empty());
        let _ = fs::remove_dir_all(&work);
    }

    /// `unstage` on a newly-added file must drop it back to untracked — both in a normal
    /// repo (`restore --staged`) and on an unborn HEAD, where `restore --staged` can't
    /// resolve HEAD and the `git rm --cached` fallback must kick in (issue #59).
    #[test]
    fn unstage_added_file_works_with_and_without_head() {
        use std::fs;
        let g = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?} failed: {e}"))
        };
        let base = std::env::temp_dir().join(format!("kyde-unstage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        g(&base, &["init", "-b", "main"]);
        g(&base, &["config", "user.email", "t@example.com"]);
        g(&base, &["config", "user.name", "Test"]);
        g(&base, &["config", "commit.gpgsign", "false"]);
        let repo = Repo::discover(&base).unwrap();

        // Untracked (never staged) → nothing to unstage, must not error (issue #76).
        fs::write(base.join("loose.txt"), "x\n").unwrap();
        repo.unstage(Path::new("loose.txt"))
            .expect("unstage of an untracked file is a no-op on an unborn HEAD");
        fs::remove_file(base.join("loose.txt")).unwrap();

        // Unborn HEAD: no commits yet, stage a new file, unstage it.
        fs::write(base.join("first.txt"), "1\n").unwrap();
        repo.stage(Path::new("first.txt")).unwrap();
        assert_eq!(repo.status().unwrap()[0].status, FileStatus::Added);
        repo.unstage(Path::new("first.txt"))
            .expect("unstage must survive an unborn HEAD");
        let st = repo.status().unwrap();
        assert_eq!(st.len(), 1);
        assert_eq!(st[0].status, FileStatus::Untracked, "back to untracked");
        assert!(base.join("first.txt").exists(), "working copy untouched");

        // Normal repo (HEAD exists): same flow through `restore --staged`.
        g(&base, &["add", "-A"]);
        g(&base, &["commit", "-m", "init"]);
        fs::write(base.join("second.txt"), "2\n").unwrap();
        repo.stage(Path::new("second.txt")).unwrap();
        assert_eq!(repo.status().unwrap()[0].status, FileStatus::Added);
        repo.unstage(Path::new("second.txt")).unwrap();
        let st = repo.status().unwrap();
        assert_eq!(st.len(), 1);
        assert_eq!(st[0].status, FileStatus::Untracked);
        assert!(base.join("second.txt").exists());
        repo.unstage(Path::new("second.txt"))
            .expect("unstage of an untracked file is a no-op with a HEAD");

        let _ = fs::remove_dir_all(&base);
    }
}

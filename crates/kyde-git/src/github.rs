//! GitHub issues and pull requests through the `gh` CLI — shelled out like `git`, so it uses
//! the user's existing `gh auth` (no tokens of our own). Network calls: run them off the UI
//! thread. `gh` never prompts here (`GH_PROMPT_DISABLED`), so a missing login fails fast.

use crate::{io_err, GitError, Result};
use serde::Deserialize;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// An open issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// Issue number.
    pub number: u64,
    /// Title.
    pub title: String,
    /// Web URL.
    pub url: String,
    /// Label names.
    pub labels: Vec<String>,
    /// Assignees' logins.
    pub assignees: Vec<String>,
}

/// Whose issues the Issues tab lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IssueFilter {
    /// Assigned to you.
    #[default]
    Mine,
    /// Everyone's.
    All,
    /// Nobody's yet.
    Unassigned,
}

/// Which pull requests the Pull Requests tab lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrFilter {
    /// Ones waiting on your review.
    #[default]
    ReviewRequested,
    /// Ones you opened.
    Mine,
    /// Every open PR.
    All,
}

/// An open pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    /// PR number.
    pub number: u64,
    /// Title.
    pub title: String,
    /// Web URL.
    pub url: String,
    /// Author's login.
    pub author: String,
    /// Head branch name.
    pub head: String,
    /// Still a draft.
    pub draft: bool,
}

#[derive(Deserialize)]
struct RawLabel {
    name: String,
}
#[derive(Deserialize)]
struct RawIssue {
    number: u64,
    title: String,
    url: String,
    #[serde(default)]
    labels: Vec<RawLabel>,
    #[serde(default)]
    assignees: Vec<RawAuthor>,
}
#[derive(Deserialize)]
struct RawAuthor {
    login: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPr {
    number: u64,
    title: String,
    url: String,
    author: Option<RawAuthor>,
    head_ref_name: String,
    #[serde(default)]
    is_draft: bool,
    /// From a fork: its branch name (often `main`) says nothing about a branch here.
    #[serde(default)]
    is_cross_repository: bool,
}

/// The `gh` CLI: on `PATH`, else the usual install spots — a GUI-launched app gets a bare
/// `PATH` (`/usr/bin:/bin:…`) that misses Homebrew. Bare `gh` if none has it.
fn gh_bin() -> PathBuf {
    find_bin(
        "gh",
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

/// `name` in the `path` dirs, then Homebrew, `/usr/local`, `/opt/local` and `home`'s
/// `.local/bin`; bare `name` (left to the OS) if none has it.
fn find_bin(name: &str, path: Option<&OsStr>, home: Option<&OsStr>) -> PathBuf {
    path.map(std::env::split_paths)
        .into_iter()
        .flatten()
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from))
        .chain(home.map(|h| Path::new(h).join(".local/bin")))
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| name.into())
}

/// Run `gh <args>` in `dir`; its stdout, or its stderr as the error.
fn gh(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new(gh_bin())
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .map_err(|source| match source.kind() {
            std::io::ErrorKind::NotFound => GitError::GhMissing,
            _ => io_err(format!("running gh {args:?}"))(source),
        })?;
    if !out.status.success() {
        return Err(GitError::Command {
            command: format!("gh {args:?}"),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `dir`'s GitHub repository (`owner/name`) as GitHub names it now. Its remote may still
/// carry an old name: GitHub forwards a renamed (or moved) repository's API calls, but not
/// its searches, which quietly come back empty. Asked of gh once a run for each set of
/// remotes (`gh repo view` follows the rename); `None` when gh can't say, and then gh's own
/// `{owner}/{repo}` stands.
fn repo_name(dir: &Path) -> Option<String> {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, PoisonError};
    static NAMES: Mutex<BTreeMap<Vec<String>, String>> = Mutex::new(BTreeMap::new());
    let names = || NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    let remotes = repo_slugs(dir);
    if remotes.is_empty() {
        return None;
    }
    if let Some(name) = names().get(&remotes) {
        return Some(name.clone());
    }
    let name = gh(
        dir,
        &[
            "repo",
            "view",
            "--json",
            "nameWithOwner",
            "--jq",
            ".nameWithOwner",
        ],
    )
    .ok()?
    .trim()
    .to_string();
    if !name.contains('/') {
        return None;
    }
    names().insert(remotes, name.clone());
    Some(name)
}

/// `-R <owner/name>` for a `gh` command that searches `dir`'s repo ([`repo_name`]).
fn repo_flag(dir: &Path) -> Vec<String> {
    repo_name(dir).map_or_else(Vec::new, |name| vec!["-R".into(), name])
}

/// Open issues in `dir`'s GitHub repo — whose per `filter`, narrowed by `search` (GitHub's
/// search syntax: words, `assignee:x`, `label:bug`, …).
pub fn issues(dir: &Path, filter: IssueFilter, search: &str) -> Result<Vec<Issue>> {
    let mut query = search.trim().to_string();
    let mut args = vec![
        "issue",
        "list",
        "--state",
        "open",
        "--limit",
        "100",
        "--json",
        "number,title,url,labels,assignees",
    ];
    match filter {
        IssueFilter::Mine => args.extend(["--assignee", "@me"]),
        IssueFilter::All => {}
        IssueFilter::Unassigned => query = format!("{query} no:assignee").trim().to_string(),
    }
    if !query.is_empty() {
        args.extend(["--search", &query]);
    }
    let repo = repo_flag(dir);
    args.extend(repo.iter().map(String::as_str));
    parse_issues(&gh(dir, &args)?)
}

/// Parse `gh issue list --json number,title,url,labels`.
///
/// ```
/// let v = kyde_git::github::parse_issues(
///     r#"[{"number":7,"title":"Fix x","url":"u","labels":[{"name":"bug"}]}]"#,
/// ).unwrap();
/// assert_eq!((v[0].number, v[0].labels[0].as_str()), (7, "bug"));
/// ```
pub fn parse_issues(json: &str) -> Result<Vec<Issue>> {
    let raw: Vec<RawIssue> = serde_json::from_str(json).map_err(|source| GitError::Json {
        what: "gh issue list".into(),
        source,
    })?;
    Ok(raw
        .into_iter()
        .map(|r| Issue {
            number: r.number,
            title: r.title,
            url: r.url,
            labels: r.labels.into_iter().map(|l| l.name).collect(),
            assignees: r.assignees.into_iter().map(|a| a.login).collect(),
        })
        .collect())
}

/// Open pull requests in `dir`'s GitHub repo — which per `filter`, narrowed by `search`.
pub fn prs(dir: &Path, filter: PrFilter, search: &str) -> Result<Vec<PullRequest>> {
    let mut query = search.trim().to_string();
    let mut args = vec![
        "pr",
        "list",
        "--state",
        "open",
        "--limit",
        "100",
        "--json",
        "number,title,url,author,headRefName,isDraft",
    ];
    match filter {
        PrFilter::All => {}
        PrFilter::Mine => args.extend(["--author", "@me"]),
        PrFilter::ReviewRequested => {
            query = format!("{query} review-requested:@me").trim().to_string();
        }
    }
    if !query.is_empty() {
        args.extend(["--search", &query]);
    }
    let repo = repo_flag(dir);
    args.extend(repo.iter().map(String::as_str));
    let raw = gh(dir, &args)?;
    let raw: Vec<RawPr> = serde_json::from_str(&raw).map_err(|source| GitError::Json {
        what: "gh pr list".into(),
        source,
    })?;
    Ok(raw
        .into_iter()
        .map(|r| PullRequest {
            number: r.number,
            title: r.title,
            url: r.url,
            author: r.author.map(|a| a.login).unwrap_or_default(),
            head: r.head_ref_name,
            draft: r.is_draft,
        })
        .collect())
}

/// Where an open pull request stands for you: what the Agents view's bulk button decides on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrActivity {
    /// The pull request itself.
    pub pr: PullRequest,
    /// You opened it.
    pub mine: bool,
    /// Someone else's, with your review requested or assigned to you.
    pub asked: bool,
    /// Its head commit — a new one means there's new code to review.
    pub head_oid: String,
    /// How many of its review threads are unresolved (counted on your own only).
    pub unresolved: usize,
    /// When someone other than you last commented on an unresolved thread, or said something
    /// in the conversation still waiting on you ([`pr_talk`]) — ISO 8601; empty when nobody
    /// has. A later one means there's new feedback to act on. Your own only.
    pub feedback_at: String,
}

/// A pull request's conversation as [`TALK_JQ`] hands it to [`RawTalk`]: its comments, its
/// reviews and its latest commits.
const TALK: &str = "comments(last:30){nodes{at:createdAt state:__typename body \
    authorAssociation author{login __typename}}} reviews(last:30){nodes{at:submittedAt state \
    body authorAssociation author{login __typename}}} commits(last:10){nodes{commit{\
    committedDate parents{totalCount} author{user{login}}}}}";

/// jq: a pull request node's [`TALK`] as a [`RawTalk`], `$me` your login. A merge (main into
/// the branch, say) answers nobody, so only your own other commits count.
const TALK_JQ: &str = "{me: $me, committed_at: ([.commits.nodes[].commit | \
    select(.parents.totalCount == 1 and .author.user.login == $me) | .committedDate] | max \
    // \"\"), said: (.comments.nodes + .reviews.nodes)}";

/// A pull request's conversation ([`TALK_JQ`]).
#[derive(Deserialize, Default)]
struct RawTalk {
    /// Your login.
    #[serde(default)]
    me: String,
    /// When you last committed to it, a merge aside.
    #[serde(default)]
    committed_at: String,
    /// Its comments and reviews.
    #[serde(default)]
    said: Vec<RawSaid>,
}

/// A comment or review in [`RawTalk`].
#[derive(Deserialize)]
struct RawSaid {
    #[serde(default)]
    at: Option<String>,
    /// A review's state (`APPROVED`, `CHANGES_REQUESTED`, …); `IssueComment` for a comment.
    #[serde(default)]
    state: String,
    #[serde(default)]
    body: String,
    /// The author's tie to the repo: `OWNER`, `MEMBER`, `COLLABORATOR`, `NONE`, …
    #[serde(default, rename = "authorAssociation")]
    association: String,
    author: Option<RawActor>,
}

/// GraphQL's author of a comment or review.
#[derive(Deserialize)]
struct RawActor {
    login: String,
    /// `User` / `Bot` / …
    #[serde(default, rename = "__typename")]
    kind: String,
}

impl RawTalk {
    /// What other people said since your last word — your latest comment, review or
    /// commit (a merge aside) — so it waits on you: their comments and reviews, oldest
    /// first, each `(author, at, body)`. Only from people with a hand in the repo (its
    /// owner, members, collaborators): never a passer-by's on a public one, nor a bot's
    /// (deploy previews, coverage); not an approval, nothing empty. A reply on a review
    /// thread makes you an empty review: that's no word on the conversation.
    fn waiting(self) -> Vec<(String, String, String)> {
        let Self {
            me,
            committed_at,
            said,
        } = self;
        let yours = |s: &RawSaid| s.author.as_ref().is_some_and(|a| a.login == me);
        let last = said
            .iter()
            .filter(|s| yours(s) && !s.body.trim().is_empty())
            .filter_map(|s| s.at.clone())
            .chain([committed_at])
            .max()
            .unwrap_or_default();
        let mut out: Vec<_> = said
            .into_iter()
            .filter(|s| !yours(s))
            .filter_map(|s| {
                let (at, author) = (s.at?, s.author?);
                let skip = author.kind == "Bot"
                    || !matches!(s.association.as_str(), "OWNER" | "MEMBER" | "COLLABORATOR")
                    || s.body.trim().is_empty()
                    || matches!(s.state.as_str(), "APPROVED" | "DISMISSED" | "PENDING");
                (at > last && !skip).then_some((author.login, at, s.body))
            })
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }
}

#[derive(Deserialize)]
struct RawActivity {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    head: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    mine: bool,
    #[serde(default)]
    asked: bool,
    #[serde(default)]
    oid: String,
    #[serde(default)]
    unresolved: usize,
    #[serde(default)]
    feedback_at: String,
    #[serde(default)]
    talk: RawTalk,
    #[serde(default)]
    gone: bool,
}

/// What [`pr_activity`] read: the open pull requests that are yours to deal with, and which
/// of the watched ones asked about are gone (merged, closed, or no longer there).
pub type PrActivityRead = (Vec<PrActivity>, Vec<u64>);

/// The open pull requests in `dir`'s GitHub repo that are yours to deal with
/// ([`PrActivity`]): the ones you opened, other people's with your review requested or
/// assigned to you (up to 30 of each), and the `watched` ones by number (another's comes
/// back neither `mine` nor `asked` unless it is) — one GraphQL call, whatever the Pull
/// Requests list is filtered to, searching the repo by its current name ([`repo_name`]). A
/// watched one no longer open comes back as gone.
pub fn pr_activity(dir: &Path, watched: &[u64]) -> Result<PrActivityRead> {
    // A number GitHub can't resolve (the PR deleted, the repo moved) fails the whole call:
    // it's gone, and the rest are asked about again.
    let mut watched = watched.to_vec();
    let mut missing = Vec::new();
    loop {
        match pr_activity_once(dir, &watched) {
            Ok((open, mut gone)) => {
                gone.extend(missing);
                return Ok((open, gone));
            }
            Err(e) => {
                let unresolved = match &e {
                    GitError::Command { stderr, .. } => unresolved_prs(stderr),
                    _ => Vec::new(),
                };
                let before = watched.len();
                watched.retain(|n| !unresolved.contains(n));
                // Nothing of ours to leave out: a real failure.
                if watched.len() == before {
                    return Err(e);
                }
                missing.extend(unresolved);
            }
        }
    }
}

/// The pull request numbers a GraphQL error says it couldn't resolve.
///
/// ```
/// let e = "gh: Could not resolve to a PullRequest with the number of 99.";
/// assert_eq!(kyde_git::github::unresolved_prs(e), vec![99]);
/// ```
#[must_use]
pub fn unresolved_prs(stderr: &str) -> Vec<u64> {
    const SAYS: &str = "Could not resolve to a PullRequest with the number of ";
    stderr
        .match_indices(SAYS)
        .filter_map(|(i, _)| {
            let rest = &stderr[i + SAYS.len()..];
            let end = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            rest[..end].parse().ok()
        })
        .collect()
}

/// One try of [`pr_activity`].
fn pr_activity_once(dir: &Path, watched: &[u64]) -> Result<PrActivityRead> {
    // Each PR of yours: its review threads and its conversation ([`TALK`]).
    let threads = format!(
        "reviewThreads(last:30){{nodes{{isResolved comments(last:5){{nodes{{createdAt \
         author{{login}}}}}}}}}} {TALK}"
    );
    // Yours with their unresolved threads and the newest word on them from anyone else (and
    // their conversation, which parsing weighs); then the ones you're asked about, once each;
    // then the watched ones not among them.
    let jq = format!(
        "def base: {{number, title, url, draft: .isDraft, head: .headRefName, oid: .headRefOid, \
         author: (.author.login // \"\")}}; .data as $d | $d.viewer.login as $me | def yours: \
         [.reviewThreads.nodes[] | select(.isResolved | not)] as $open | base + {{mine: true, \
         asked: false, unresolved: ($open | length), feedback_at: ([$open[].comments.nodes[] | \
         select(.author.login != $me) | .createdAt] | max // \"\"), talk: {TALK_JQ}}}; \
         ($d.mine.nodes[] | select(.number != null) | yours), ([$d.asked.nodes[], \
         $d.assigned.nodes[]] | map(select(.number != null and .author.login != $me)) | \
         unique_by(.number) | .[] | base + {{mine: false, asked: true, unresolved: 0, \
         feedback_at: \"\"}}), ([$d.mine.nodes[], $d.asked.nodes[], $d.assigned.nodes[] | \
         .number] as $seen | ($d.watched // {{}}) | to_entries[] | (.key[1:] | tonumber) as $n \
         | .value | if . == null or .state != \"OPEN\" then {{number: $n, gone: true}} elif \
         any($seen[]; . == $n) then empty elif .author.login == $me then yours else base + \
         {{mine: false, asked: false, unresolved: 0, feedback_at: \"\"}} end)"
    );
    // The repo by the name GitHub has for it now (a search under an old one finds nothing),
    // else gh's `{owner}` / `{repo}` (`-F` fills them in).
    let named = repo_name(dir);
    let (owner, name) = named
        .as_deref()
        .and_then(|n| n.split_once('/'))
        .unwrap_or(("{owner}", "{repo}"));
    let (vars, by_number) = if watched.is_empty() {
        (String::new(), String::new())
    } else {
        let each: Vec<String> = watched
            .iter()
            .map(|n| format!("w{n}:pullRequest(number:{n}){{...f state {threads}}}"))
            .collect();
        (
            ",$owner:String!,$name:String!".to_string(),
            format!(
                " watched:repository(owner:$owner,name:$name){{{}}}",
                each.join(" ")
            ),
        )
    };
    let query = format!(
        "query($mine:String!,$asked:String!,$assigned:String!{vars}){{viewer{{login}} \
         mine:search(query:$mine,type:ISSUE,first:30){{nodes{{... on PullRequest{{...f \
         {threads}}}}}}} asked:search(query:$asked,type:ISSUE,first:30){{nodes{{...f}}}} \
         assigned:search(query:$assigned,type:ISSUE,first:30){{nodes{{...f}}}}{by_number}}} \
         fragment f on PullRequest{{number title url isDraft headRefName headRefOid \
         author{{login}}}}"
    );
    let open = format!("repo:{owner}/{name} is:pr is:open");
    let (mine, asked, assigned) = (
        format!("mine={open} author:@me"),
        format!("asked={open} review-requested:@me"),
        format!("assigned={open} assignee:@me"),
    );
    let query = format!("query={query}");
    let mut args = vec![
        "api", "graphql", "-F", &mine, "-F", &asked, "-F", &assigned, "-f", &query,
    ];
    let (owner, name) = (format!("owner={owner}"), format!("name={name}"));
    if !watched.is_empty() {
        // `-f` for a name of GitHub's: `-F` would make a number of an all-digit one.
        let flag = if named.is_some() { "-f" } else { "-F" };
        args.extend([flag, &owner, flag, &name]);
    }
    args.extend(["--jq", &jq]);
    let raw = gh(dir, &args)?;
    parse_pr_activity(&raw)
}

/// Pull request `number` in `dir`'s GitHub repo as one someone asked you to review outside
/// GitHub ([`PrActivity`] with `asked`) — `None` once it's closed or merged, or when it's your
/// own. One GraphQL call.
pub fn asked_pr(dir: &Path, number: u64) -> Result<Option<PrActivity>> {
    const QUERY: &str = "query($owner:String!,$repo:String!,$n:Int!){viewer{login} \
        repository(owner:$owner,name:$repo){pullRequest(number:$n){number title url isDraft \
        state headRefName headRefOid author{login}}}}";
    const JQ: &str = ".data as $d | $d.repository.pullRequest | select(.state == \"OPEN\" and \
        .author.login != $d.viewer.login) | {number, title, url, draft: .isDraft, head: \
        .headRefName, oid: .headRefOid, author: (.author.login // \"\"), mine: false, asked: true}";
    let raw = gh(
        dir,
        &[
            "api",
            "graphql",
            // `-F` (not `-f`) so gh fills `{owner}` / `{repo}` in, and `n` goes as a number.
            "-F",
            "owner={owner}",
            "-F",
            "repo={repo}",
            "-F",
            &format!("n={number}"),
            "-f",
            &format!("query={QUERY}"),
            "--jq",
            JQ,
        ],
    )?;
    Ok(parse_pr_activity(&raw)?.0.into_iter().next())
}

/// What other people said on your pull request `number` (`dir`'s repo) in its conversation
/// since your last word — your latest comment, review or commit — so it waits on you: their
/// comments and reviews, not a bot's nor an approval, oldest first, each `(author, at,
/// body)`. [`PrActivity::feedback_at`] counts these too. One GraphQL call.
pub fn pr_talk(dir: &Path, number: u64) -> Result<Vec<(String, String, String)>> {
    let query = format!(
        "query($owner:String!,$repo:String!,$n:Int!){{viewer{{login}} \
         repository(owner:$owner,name:$repo){{pullRequest(number:$n){{{TALK}}}}}}}"
    );
    let jq = format!(".data.viewer.login as $me | .data.repository.pullRequest | {TALK_JQ}");
    let raw = gh(
        dir,
        &[
            "api",
            "graphql",
            // `-F` (not `-f`) so gh fills `{owner}` / `{repo}` in, and `n` goes as a number.
            "-F",
            "owner={owner}",
            "-F",
            "repo={repo}",
            "-F",
            &format!("n={number}"),
            "-f",
            &format!("query={query}"),
            "--jq",
            &jq,
        ],
    )?;
    let talk: RawTalk = serde_json::from_str(&raw).map_err(|source| GitError::Json {
        what: "gh api graphql pullRequest conversation".into(),
        source,
    })?;
    Ok(talk.waiting())
}

/// The verdicts you posted on pull request `number` (`dir`'s repo), oldest first, each
/// `(state, ISO 8601 time)` ([`parse_verdicts`]). One GraphQL call.
pub fn my_verdicts(dir: &Path, number: u64) -> Result<Vec<(String, String)>> {
    const QUERY: &str = "query($owner:String!,$repo:String!,$n:Int!){viewer{login} \
        repository(owner:$owner,name:$repo){pullRequest(number:$n){reviews(last:50){nodes{\
        at:submittedAt state body author{login}}}}}}";
    const JQ: &str =
        "{me: .data.viewer.login, reviews: .data.repository.pullRequest.reviews.nodes}";
    let raw = gh(
        dir,
        &[
            "api",
            "graphql",
            // `-F` (not `-f`) so gh fills `{owner}` / `{repo}` in, and `n` goes as a number.
            "-F",
            "owner={owner}",
            "-F",
            "repo={repo}",
            "-F",
            &format!("n={number}"),
            "-f",
            &format!("query={QUERY}"),
            "--jq",
            JQ,
        ],
    )?;
    parse_verdicts(&raw)
}

/// Parse [`my_verdicts`]' read (`{me, reviews}`): your submitted reviews that give a verdict —
/// an approval, a request for changes, or a comment with something in it. Not the empty
/// review an inline comment makes on its own (a [`note_fixed`] note), nor a draft still
/// pending, nor anyone else's.
///
/// ```
/// let read = r#"{"me":"kim","reviews":[
///   {"state":"APPROVED","at":"2026-12-17T10:00:00Z","body":"","author":{"login":"sam"}},
///   {"state":"COMMENTED","at":"2026-12-17T11:00:00Z","body":"","author":{"login":"kim"}},
///   {"state":"PENDING","at":null,"body":"draft","author":{"login":"kim"}},
///   {"state":"COMMENTED","at":"2026-12-17T12:00:00Z","body":"One gap.","author":{"login":"kim"}}]}"#;
/// let v = kyde_git::github::parse_verdicts(read).unwrap();
/// assert_eq!(v, vec![("COMMENTED".to_string(), "2026-12-17T12:00:00Z".to_string())]);
/// ```
pub fn parse_verdicts(text: &str) -> Result<Vec<(String, String)>> {
    #[derive(Deserialize)]
    struct Read {
        #[serde(default)]
        me: String,
        #[serde(default)]
        reviews: Vec<RawSaid>,
    }
    let read: Read = serde_json::from_str(text).map_err(|source| GitError::Json {
        what: "gh api graphql pullRequest reviews".into(),
        source,
    })?;
    Ok(read
        .reviews
        .into_iter()
        .filter(|r| r.author.as_ref().is_some_and(|a| a.login == read.me))
        .filter(|r| {
            matches!(r.state.as_str(), "APPROVED" | "CHANGES_REQUESTED")
                || (r.state == "COMMENTED" && !r.body.trim().is_empty())
        })
        .filter_map(|r| Some((r.state, r.at?)))
        .collect())
}

/// Note a small fix you pushed to pull request `number` (`dir`'s repo): a review comment
/// saying `body` on `line` of `path` at the branch's latest commit, resolved at once — the
/// author sees what changed, and nothing waits on them. Run it after pushing. Runs `gh`.
pub fn note_fixed(dir: &Path, number: u64, path: &str, line: u64, body: &str) -> Result<()> {
    const THREADS: &str = "query($owner:String!,$repo:String!,$n:Int!){repository(owner:$owner,\
        name:$repo){pullRequest(number:$n){reviewThreads(last:100){nodes{id \
        comments(first:1){nodes{id}}}}}}}";
    const RESOLVE: &str =
        "mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){thread{isResolved}}}";
    let n = number.to_string();
    let head = gh(
        dir,
        &[
            "pr",
            "view",
            &n,
            "--json",
            "headRefOid",
            "--jq",
            ".headRefOid",
        ],
    )?;
    let comment = gh(
        dir,
        &[
            "api",
            &format!("repos/{{owner}}/{{repo}}/pulls/{n}/comments"),
            "-f",
            &format!("body={body}"),
            "-f",
            &format!("commit_id={}", head.trim()),
            "-f",
            &format!("path={path}"),
            "-F",
            &format!("line={line}"),
            "-f",
            "side=RIGHT",
            "--jq",
            ".node_id",
        ],
    )?;
    let pick = format!(
        ".data.repository.pullRequest.reviewThreads.nodes[] | \
         select(.comments.nodes[0].id == \"{}\") | .id",
        comment.trim()
    );
    let thread = gh(
        dir,
        &[
            "api",
            "graphql",
            "-F",
            "owner={owner}",
            "-F",
            "repo={repo}",
            "-F",
            &format!("n={n}"),
            "-f",
            &format!("query={THREADS}"),
            "--jq",
            &pick,
        ],
    )?;
    let thread = thread.trim();
    if thread.is_empty() {
        return Err(GitError::Command {
            command: "gh api graphql reviewThreads".into(),
            stderr: format!("the comment was posted, but its thread wasn't found on #{n}"),
        });
    }
    gh(
        dir,
        &[
            "api",
            "graphql",
            "-f",
            &format!("query={RESOLVE}"),
            "-f",
            &format!("id={thread}"),
        ],
    )
    .map(|_| ())
}

/// A pull request link's repository (`owner/repo`, lowercase) and number. Anything after the
/// number — `/files`, a query, a `#` — is ignored.
///
/// ```
/// use kyde_git::github::parse_pr_url;
/// let pr = parse_pr_url("https://github.com/Kyle-SSG/kyde/pull/12/files");
/// assert_eq!(pr, Some(("kyle-ssg/kyde".to_string(), 12)));
/// assert_eq!(parse_pr_url("https://github.com/o/r/issues/12"), None);
/// ```
#[must_use]
pub fn parse_pr_url(url: &str) -> Option<(String, u64)> {
    let rest = url.trim().strip_prefix("https://")?;
    let rest = rest
        .strip_prefix("www.")
        .unwrap_or(rest)
        .strip_prefix("github.com/")?;
    let mut parts = rest.split('/');
    let (owner, repo, kind) = (parts.next()?, parts.next()?, parts.next()?);
    let digits: String = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let number = digits.parse().ok()?;
    (kind == "pull" && !owner.is_empty() && !repo.is_empty())
        .then(|| (format!("{owner}/{repo}").to_lowercase(), number))
}

/// The GitHub repository (`owner/repo`, lowercase) a git remote's URL points at — HTTPS, SSH
/// or `scp`-style — or `None` for one elsewhere.
///
/// ```
/// use kyde_git::github::remote_slug;
/// assert_eq!(remote_slug("git@github.com:Kyle-SSG/kyde.git").as_deref(), Some("kyle-ssg/kyde"));
/// assert_eq!(remote_slug("https://github.com/o/r").as_deref(), Some("o/r"));
/// assert_eq!(remote_slug("ssh://git@github.com/o/r.git/").as_deref(), Some("o/r"));
/// assert_eq!(remote_slug("https://gitlab.com/o/r.git"), None);
/// ```
#[must_use]
pub fn remote_slug(url: &str) -> Option<String> {
    let (_, rest) = url.trim().split_once("github.com")?;
    let rest = rest.trim_start_matches([':', '/']).trim_end_matches('/');
    let mut parts = rest.trim_end_matches(".git").splitn(2, '/');
    let (owner, repo) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !repo.is_empty() && !repo.contains('/'))
        .then(|| format!("{owner}/{repo}").to_lowercase())
}

/// The GitHub repositories `dir`'s git remotes point at ([`remote_slug`]). Runs git.
#[must_use]
pub fn repo_slugs(dir: &Path) -> Vec<String> {
    let mut slugs: Vec<String> = crate::git(dir, &["remote", "-v"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| remote_slug(l.split_whitespace().nth(1)?))
        .collect();
    slugs.sort();
    slugs.dedup();
    slugs
}

/// Parse [`pr_activity`]'s output: one JSON object per line.
///
/// ```
/// let (v, gone) = kyde_git::github::parse_pr_activity(concat!(
///     r#"{"number":7,"title":"Fix","author":"amy","head":"fix","mine":false,"asked":true,"#,
///     r#""oid":"abc","unresolved":0,"feedback_at":""}"#, "\n",
///     r#"{"number":5,"gone":true}"#,
/// )).unwrap();
/// assert_eq!((v[0].pr.number, v[0].asked, v[0].head_oid.as_str()), (7, true, "abc"));
/// assert_eq!((v.len(), gone), (1, vec![5]));
/// ```
pub fn parse_pr_activity(text: &str) -> Result<PrActivityRead> {
    let mut gone = Vec::new();
    let open = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let r: RawActivity = match serde_json::from_str(l) {
                Ok(r) => r,
                Err(source) => {
                    return Some(Err(GitError::Json {
                        what: "gh api graphql pullRequests".into(),
                        source,
                    }));
                }
            };
            if r.gone {
                gone.push(r.number);
                return None;
            }
            // The newest word waiting on you, on an unresolved thread or in the conversation.
            let mut feedback_at = r.feedback_at;
            if let Some((_, at, _)) = r.talk.waiting().pop() {
                feedback_at = feedback_at.max(at);
            }
            Some(Ok(PrActivity {
                pr: PullRequest {
                    number: r.number,
                    title: r.title,
                    url: r.url,
                    author: r.author,
                    head: r.head,
                    draft: r.draft,
                },
                mine: r.mine,
                asked: r.asked,
                head_oid: r.oid,
                unresolved: r.unresolved,
                feedback_at,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((open, gone))
}

/// Check out pull request `number`'s branch in the worktree at `dir` (`gh pr checkout`, which
/// handles forks and sets the branch up to push back to the PR).
pub fn pr_checkout(dir: &Path, number: u64) -> Result<()> {
    gh(dir, &["pr", "checkout", &number.to_string()]).map(|_| ())
}

/// The number of the pull request for the branch checked out at `dir` — open, merged or
/// closed, the latest. `gh pr view` follows the branch's upstream, so a fork's PR checked out
/// with `gh pr checkout` is found too. An error when the branch has none.
pub fn branch_pr(dir: &Path) -> Result<u64> {
    #[derive(Deserialize)]
    struct Raw {
        number: u64,
    }
    let raw = gh(dir, &["pr", "view", "--json", "number"])?;
    serde_json::from_str::<Raw>(&raw)
        .map(|r| r.number)
        .map_err(|source| GitError::Json {
            what: "gh pr view".into(),
            source,
        })
}

/// An issue or pull request in full, for the detail view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDetail {
    /// Number.
    pub number: u64,
    /// Title.
    pub title: String,
    /// Markdown body.
    pub body: String,
    /// Author's login.
    pub author: String,
    /// `OPEN` / `CLOSED` / `MERGED`.
    pub state: String,
    /// Web URL.
    pub url: String,
    /// Label names.
    pub labels: Vec<String>,
    /// Pull-request specifics (`None` for an issue).
    pub pr: Option<PrDetail>,
    /// The conversation: `(author, created at, markdown body, by a bot)`, oldest first.
    pub comments: Vec<(String, String, String, bool)>,
    /// Assignees' logins.
    pub assignees: Vec<String>,
    /// When it was opened (ISO 8601).
    pub created_at: String,
}

/// What a pull request changes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrDetail {
    /// Head branch.
    pub head: String,
    /// Base branch.
    pub base: String,
    /// Lines added / deleted.
    pub additions: u64,
    /// Lines deleted.
    pub deletions: u64,
    /// Still a draft.
    pub draft: bool,
    /// Changed files: `(path, additions, deletions)`.
    pub files: Vec<(String, u64, u64)>,
    /// Its commits, oldest first.
    pub commits: Vec<PrCommit>,
    /// CI checks: `(name, status-or-conclusion, details url)`.
    pub checks: Vec<(String, String, String)>,
    /// Reviewers asked for a review.
    pub review_requests: Vec<String>,
    /// The head commit's hash (a merge is pinned to it).
    pub head_oid: String,
    /// `MERGEABLE` / `CONFLICTING` / `UNKNOWN` (still computing).
    pub mergeable: String,
    /// GitHub's `mergeStateStatus`: `CLEAN`, `BLOCKED` (branch protection), `BEHIND`,
    /// `DIRTY` (conflicts), `DRAFT`, `UNSTABLE` (failing checks), `UNKNOWN`, …
    pub merge_state: String,
    /// `APPROVED` / `CHANGES_REQUESTED` / `REVIEW_REQUIRED`, or empty (no review needed).
    pub review_decision: String,
}

impl PrDetail {
    /// Why GitHub won't merge it as it stands, or `None` when it would.
    ///
    /// ```
    /// let pr = |mergeable: &str, state: &str| kyde_git::github::PrDetail {
    ///     mergeable: mergeable.into(),
    ///     merge_state: state.into(),
    ///     ..Default::default()
    /// };
    /// assert!(pr("CONFLICTING", "DIRTY").merge_block().is_some());
    /// assert!(pr("MERGEABLE", "BLOCKED").merge_block().is_some());
    /// assert_eq!(pr("MERGEABLE", "CLEAN").merge_block(), None);
    /// assert_eq!(pr("UNKNOWN", "UNKNOWN").merge_block(), None); // still computing: let gh try
    /// ```
    #[must_use]
    pub fn merge_block(&self) -> Option<&'static str> {
        merge_block(self.draft, &self.mergeable, &self.merge_state)
    }
}

/// Why GitHub won't merge a pull request with this `mergeable` and `mergeStateStatus`
/// ([`PrDetail::merge_block`]).
fn merge_block(draft: bool, mergeable: &str, merge_state: &str) -> Option<&'static str> {
    if draft || merge_state == "DRAFT" {
        Some("This pull request is still a draft")
    } else if mergeable == "CONFLICTING" || merge_state == "DIRTY" {
        Some("This branch has conflicts that must be resolved")
    } else if merge_state == "BLOCKED" {
        Some("Merging is blocked by the base branch's rules")
    } else {
        None
    }
}

/// One commit of a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrCommit {
    /// Full hash.
    pub oid: String,
    /// First line of its message.
    pub headline: String,
    /// Author's login (or name).
    pub author: String,
    /// When committed (ISO 8601).
    pub date: String,
}

#[derive(Deserialize)]
struct RawFile {
    path: String,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCommit {
    oid: String,
    #[serde(default)]
    message_headline: String,
    #[serde(default)]
    committed_date: String,
    #[serde(default)]
    authors: Vec<RawCommitAuthor>,
}
#[derive(Deserialize)]
struct RawCommitAuthor {
    #[serde(default)]
    login: String,
    #[serde(default)]
    name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCheck {
    /// `CheckRun` → `name`; `StatusContext` → `context`.
    #[serde(default)]
    name: String,
    #[serde(default)]
    context: String,
    #[serde(default)]
    status: String,
    /// `CheckRun` → `conclusion`; `StatusContext` → `state`.
    #[serde(default)]
    conclusion: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    details_url: String,
    #[serde(default)]
    target_url: String,
}
#[derive(Deserialize)]
struct RawRequested {
    /// A user → `login`; a team → `name`.
    #[serde(default)]
    login: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDetail {
    number: u64,
    title: String,
    #[serde(default)]
    assignees: Vec<RawAuthor>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    body: String,
    author: Option<RawAuthor>,
    #[serde(default)]
    state: String,
    url: String,
    #[serde(default)]
    labels: Vec<RawLabel>,
    head_ref_name: Option<String>,
    #[serde(default)]
    base_ref_name: String,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    files: Vec<RawFile>,
    #[serde(default)]
    commits: Vec<RawCommit>,
    #[serde(default)]
    status_check_rollup: Vec<RawCheck>,
    #[serde(default)]
    review_requests: Vec<RawRequested>,
    #[serde(default)]
    head_ref_oid: String,
    #[serde(default)]
    mergeable: String,
    #[serde(default)]
    merge_state_status: String,
    #[serde(default)]
    review_decision: String,
}

/// Issue `number` in full (`gh issue view`).
pub fn issue_detail(dir: &Path, number: u64) -> Result<ItemDetail> {
    detail(
        dir,
        number,
        &[
            "issue",
            "view",
            &number.to_string(),
            "--json",
            "number,title,body,author,state,url,labels,assignees,createdAt",
        ],
        "gh issue view",
    )
}

/// Pull request `number` in full (`gh pr view`), incl. its branches and changed files.
pub fn pr_detail(dir: &Path, number: u64) -> Result<ItemDetail> {
    detail(
        dir,
        number,
        &[
            "pr", "view", &number.to_string(), "--json",
            "number,title,body,author,state,url,labels,headRefName,baseRefName,additions,deletions,isDraft,files,assignees,createdAt,commits,statusCheckRollup,reviewRequests,headRefOid,mergeable,mergeStateStatus,reviewDecision",
        ],
        "gh pr view",
    )
}

/// `gh <args>` parsed as `what`, with its [`comments`] fetched side by side.
fn detail(dir: &Path, number: u64, args: &[&str], what: &str) -> Result<ItemDetail> {
    let (raw, comments) = std::thread::scope(|s| {
        let comments = s.spawn(|| comments(dir, number));
        (gh(dir, args), join(comments))
    });
    let mut d = parse_detail(&raw?, what)?;
    d.comments = comments?;
    Ok(d)
}

/// Issue or pull request `number`'s conversation, oldest first (`gh api …/issues/N/comments`:
/// unlike `gh … view`, REST says which authors are bots).
pub fn comments(dir: &Path, number: u64) -> Result<Vec<(String, String, String, bool)>> {
    Ok(
        api_items::<RawIssueComment>(dir, &format!("issues/{number}/comments"))?
            .into_iter()
            .map(RawIssueComment::entry)
            .collect(),
    )
}

/// Parse `gh issue view` / `gh pr view --json …` (a PR has `headRefName`). Its `comments`
/// are left empty — they come from [`comments`].
///
/// ```
/// let d = kyde_git::github::parse_detail(
///     r#"{"number":3,"title":"T","body":"b","author":{"login":"k"},"state":"OPEN","url":"u",
///        "labels":[],"headRefName":"feat/x","baseRefName":"main","additions":2,"deletions":1,
///        "isDraft":false,"files":[{"path":"a.rs","additions":2,"deletions":1}]}"#,
///     "pr",
/// ).unwrap();
/// let pr = d.pr.unwrap();
/// assert_eq!((pr.head.as_str(), pr.files[0].0.as_str()), ("feat/x", "a.rs"));
/// ```
pub fn parse_detail(json: &str, what: &str) -> Result<ItemDetail> {
    let r: RawDetail = serde_json::from_str(json).map_err(|source| GitError::Json {
        what: what.into(),
        source,
    })?;
    Ok(ItemDetail {
        number: r.number,
        title: r.title,
        body: r.body,
        author: r.author.map(|a| a.login).unwrap_or_default(),
        state: r.state,
        url: r.url,
        labels: r.labels.into_iter().map(|l| l.name).collect(),
        pr: r.head_ref_name.map(|head| PrDetail {
            head,
            base: r.base_ref_name,
            additions: r.additions,
            deletions: r.deletions,
            draft: r.is_draft,
            files: r
                .files
                .into_iter()
                .map(|f| (f.path, f.additions, f.deletions))
                .collect(),
            commits: r
                .commits
                .into_iter()
                .map(|c| PrCommit {
                    oid: c.oid,
                    headline: c.message_headline,
                    author: c
                        .authors
                        .into_iter()
                        .next()
                        .map(|a| if a.login.is_empty() { a.name } else { a.login })
                        .unwrap_or_default(),
                    date: c.committed_date,
                })
                .collect(),
            checks: r
                .status_check_rollup
                .into_iter()
                .map(|c| {
                    let name = if c.name.is_empty() { c.context } else { c.name };
                    let result = [c.conclusion, c.state, c.status]
                        .into_iter()
                        .find(|s| !s.is_empty())
                        .unwrap_or_default();
                    let url = if c.details_url.is_empty() {
                        c.target_url
                    } else {
                        c.details_url
                    };
                    (name, result, url)
                })
                .collect(),
            review_requests: r
                .review_requests
                .into_iter()
                .map(|q| if q.login.is_empty() { q.name } else { q.login })
                .collect(),
            head_oid: r.head_ref_oid,
            mergeable: r.mergeable,
            merge_state: r.merge_state_status,
            review_decision: r.review_decision,
        }),
        comments: Vec::new(),
        assignees: r.assignees.into_iter().map(|a| a.login).collect(),
        created_at: r.created_at,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHead {
    head_ref_name: String,
    head_ref_oid: String,
    /// From a fork: its branch name (often `main`) says nothing about a branch here.
    #[serde(default)]
    is_cross_repository: bool,
}

/// The merged pull requests in `dir`'s repo (the most recent 200; ones from forks left
/// out), as head branch → the commit that was merged. A worktree on one of those branches is finished once it has
/// nothing past that commit ([`crate::Repo::commits_past`]): what it has was made after the
/// merge.
pub fn merged_heads(dir: &Path) -> Result<std::collections::HashMap<String, String>> {
    let raw = gh(
        dir,
        &[
            "pr",
            "list",
            "--state",
            "merged",
            "--limit",
            "200",
            "--json",
            "headRefName,headRefOid,isCrossRepository",
        ],
    )?;
    let heads: Vec<RawHead> = serde_json::from_str(&raw).map_err(|source| GitError::Json {
        what: "gh pr list --state merged".into(),
        source,
    })?;
    // `gh` lists the newest first: a branch merged twice keeps its latest pull request.
    Ok(heads
        .into_iter()
        .rev()
        .filter(|h| !h.is_cross_repository)
        .map(|h| (h.head_ref_name, h.head_ref_oid))
        .collect())
}

/// The open pull requests in `dir`'s repo (the most recent 100; ones from forks left out),
/// by head branch: a worktree on one of those branches still has its work up for review.
pub fn open_heads(dir: &Path) -> Result<std::collections::HashMap<String, PullRequest>> {
    let raw = gh(
        dir,
        &[
            "pr",
            "list",
            "--state",
            "open",
            "--limit",
            "100",
            "--json",
            "number,title,url,author,headRefName,isDraft,isCrossRepository",
        ],
    )?;
    parse_open_heads(&raw)
}

/// Parse [`open_heads`]' `gh pr list` JSON. `gh` lists the newest first: a branch with two
/// open pull requests keeps its latest.
fn parse_open_heads(raw: &str) -> Result<std::collections::HashMap<String, PullRequest>> {
    let prs: Vec<RawPr> = serde_json::from_str(raw).map_err(|source| GitError::Json {
        what: "gh pr list --state open".into(),
        source,
    })?;
    Ok(prs
        .into_iter()
        .rev()
        .filter(|r| !r.is_cross_repository)
        .map(|r| {
            let pr = PullRequest {
                number: r.number,
                title: r.title,
                url: r.url,
                author: r.author.map(|a| a.login).unwrap_or_default(),
                head: r.head_ref_name,
                draft: r.is_draft,
            };
            (pr.head.clone(), pr)
        })
        .collect())
}

/// Pull request `number`'s changes as a unified diff (`gh pr diff`, no checkout needed).
pub fn pr_diff(dir: &Path, number: u64) -> Result<String> {
    gh(
        dir,
        &["pr", "diff", &number.to_string(), "--color", "never"],
    )
}

/// One row of a pull request's diff, for a line-by-line view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffRow {
    /// A changed file: its path and how many lines it adds / deletes.
    File {
        /// The file's path (its new path when renamed).
        path: String,
        /// Lines added.
        additions: usize,
        /// Lines deleted.
        deletions: usize,
    },
    /// A hunk header (`@@ -a,b +c,d @@ context`).
    Hunk(String),
    /// An added line (without its `+`).
    Add(String),
    /// A deleted line (without its `-`).
    Del(String),
    /// An unchanged context line.
    Ctx(String),
}

/// Split a unified diff into [`DiffRow`]s: a `File` row per file (with its +/− counts), then
/// its hunks' lines. Git's per-file header lines are dropped.
///
/// ```
/// use kyde_git::github::{parse_diff, DiffRow};
/// let rows = parse_diff("diff --git a/x.rs b/x.rs\nindex 1..2\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-old\n+new\n same\n");
/// assert_eq!(rows[0], DiffRow::File { path: "x.rs".into(), additions: 1, deletions: 1 });
/// assert_eq!(rows[2], DiffRow::Del("old".into()));
/// ```
#[must_use]
pub fn parse_diff(diff: &str) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    let mut file: Option<usize> = None;
    let mut in_hunk = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest.rsplit_once(" b/").map_or(rest, |(_, b)| b).to_string();
            file = Some(rows.len());
            rows.push(DiffRow::File {
                path,
                additions: 0,
                deletions: 0,
            });
            in_hunk = false;
            continue;
        }
        if line.starts_with("@@") {
            in_hunk = true;
            rows.push(DiffRow::Hunk(line.to_string()));
            continue;
        }
        if !in_hunk {
            continue; // index / --- / +++ / mode / rename / binary headers
        }
        let (add, del) = match line.as_bytes().first() {
            Some(b'+') => {
                rows.push(DiffRow::Add(line[1..].to_string()));
                (1, 0)
            }
            Some(b'-') => {
                rows.push(DiffRow::Del(line[1..].to_string()));
                (0, 1)
            }
            Some(b'\\') => (0, 0), // "\ No newline at end of file"
            _ => {
                rows.push(DiffRow::Ctx(line.get(1..).unwrap_or("").to_string()));
                (0, 0)
            }
        };
        if let Some(DiffRow::File {
            additions,
            deletions,
            ..
        }) = file.and_then(|i| rows.get_mut(i))
        {
            *additions += add;
            *deletions += del;
        }
    }
    rows
}

/// Post `body` as a comment on issue / pull request `number` (`gh issue|pr comment`).
pub fn comment(dir: &Path, pr: bool, number: u64, body: &str) -> Result<()> {
    let kind = if pr { "pr" } else { "issue" };
    gh(dir, &[kind, "comment", &number.to_string(), "--body", body]).map(|_| ())
}

/// Close issue `number` (`gh issue close`).
pub fn close_issue(dir: &Path, number: u64) -> Result<()> {
    gh(dir, &["issue", "close", &number.to_string()]).map(|_| ())
}

/// Reopen issue `number` (`gh issue reopen`).
pub fn reopen_issue(dir: &Path, number: u64) -> Result<()> {
    gh(dir, &["issue", "reopen", &number.to_string()]).map(|_| ())
}

/// Approve pull request `number`, with `body` as the review's comment when it isn't empty
/// (`gh pr review --approve`).
pub fn approve(dir: &Path, number: u64, body: &str) -> Result<()> {
    let n = number.to_string();
    let mut args = vec!["pr", "review", &n, "--approve"];
    if !body.is_empty() {
        args.extend(["--body", body]);
    }
    gh(dir, &args).map(|_| ())
}

/// How a pull request goes into its base branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMethod {
    /// A merge commit.
    Merge,
    /// One squashed commit.
    Squash,
    /// Its commits, rebased onto the base.
    Rebase,
}

/// What `dir`'s repo lets you merge with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoMerge {
    /// The methods the repo allows, in GitHub's order (merge, squash, rebase).
    pub methods: Vec<MergeMethod>,
    /// The one GitHub picks for you (your last used).
    pub default: Option<MergeMethod>,
    /// You have write access (merging needs it).
    pub can_merge: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRepoMerge {
    #[serde(default)]
    merge_commit_allowed: bool,
    #[serde(default)]
    squash_merge_allowed: bool,
    #[serde(default)]
    rebase_merge_allowed: bool,
    #[serde(default)]
    viewer_default_merge_method: String,
    #[serde(default)]
    viewer_permission: String,
}

/// `dir`'s repo's merge settings, as they apply to you (`gh repo view`).
pub fn repo_merge(dir: &Path) -> Result<RepoMerge> {
    let raw = gh(
        dir,
        &[
            "repo",
            "view",
            "--json",
            "mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed,viewerDefaultMergeMethod,viewerPermission",
        ],
    )?;
    parse_repo_merge(&raw)
}

/// Parse `gh repo view --json mergeCommitAllowed,…,viewerPermission`.
///
/// ```
/// use kyde_git::github::{parse_repo_merge, MergeMethod};
/// let m = parse_repo_merge(
///     r#"{"mergeCommitAllowed":false,"squashMergeAllowed":true,"rebaseMergeAllowed":true,
///        "viewerDefaultMergeMethod":"REBASE","viewerPermission":"WRITE"}"#,
/// ).unwrap();
/// assert_eq!(m.methods, [MergeMethod::Squash, MergeMethod::Rebase]);
/// assert_eq!((m.default, m.can_merge), (Some(MergeMethod::Rebase), true));
/// let read = parse_repo_merge(r#"{"squashMergeAllowed":true,"viewerPermission":"READ"}"#);
/// assert!(!read.unwrap().can_merge);
/// ```
pub fn parse_repo_merge(json: &str) -> Result<RepoMerge> {
    let r: RawRepoMerge = serde_json::from_str(json).map_err(|source| GitError::Json {
        what: "gh repo view".into(),
        source,
    })?;
    Ok(r.settings())
}

impl RawRepoMerge {
    fn settings(&self) -> RepoMerge {
        let methods: Vec<MergeMethod> = [
            (self.merge_commit_allowed, MergeMethod::Merge),
            (self.squash_merge_allowed, MergeMethod::Squash),
            (self.rebase_merge_allowed, MergeMethod::Rebase),
        ]
        .into_iter()
        .filter_map(|(on, m)| on.then_some(m))
        .collect();
        let default = match self.viewer_default_merge_method.as_str() {
            "MERGE" => Some(MergeMethod::Merge),
            "SQUASH" => Some(MergeMethod::Squash),
            "REBASE" => Some(MergeMethod::Rebase),
            _ => None,
        }
        .filter(|m| methods.contains(m));
        RepoMerge {
            methods,
            default,
            can_merge: matches!(
                self.viewer_permission.as_str(),
                "ADMIN" | "MAINTAIN" | "WRITE"
            ),
        }
    }
}

/// One of your own open pull requests that's approved, and how it would merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedPr {
    /// The pull request itself.
    pub pr: PullRequest,
    /// Its head commit (a merge is pinned to it).
    pub head_oid: String,
    /// The branch it goes into.
    pub base: String,
    /// `base` is the repo's default branch — it isn't stacked on another pull request.
    pub into_default: bool,
    /// Its CI as a whole: `SUCCESS` / `PENDING` / `FAILURE` / …, empty when it has none.
    pub checks: String,
    /// What it merges by: the method GitHub picks for you, else the first the repo allows.
    pub method: MergeMethod,
    /// Why GitHub won't merge it as it stands.
    pub block: Option<&'static str>,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}
#[derive(Deserialize)]
struct RawState {
    state: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHeadCommit {
    status_check_rollup: Option<RawState>,
}
#[derive(Deserialize)]
struct RawHeadNode {
    commit: RawHeadCommit,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawApproved {
    number: u64,
    title: String,
    url: String,
    /// The search can still list one that was merged a moment ago.
    state: String,
    author: Option<RawAuthor>,
    is_draft: bool,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_name: String,
    mergeable: String,
    merge_state_status: String,
    review_decision: Option<String>,
    latest_opinionated_reviews: Nodes<RawState>,
    commits: Nodes<RawHeadNode>,
}

impl RawApproved {
    /// GitHub's decision — which it only makes where a rule asks for reviews. Without one:
    /// someone with write access approved it, and none of them wants changes.
    fn approved(&self) -> bool {
        let reviews = &self.latest_opinionated_reviews.nodes;
        match self.review_decision.as_deref() {
            Some(decision) if !decision.is_empty() => decision == "APPROVED",
            _ => {
                reviews.iter().any(|r| r.state == "APPROVED")
                    && reviews.iter().all(|r| r.state != "CHANGES_REQUESTED")
            }
        }
    }
}

/// Your open pull requests in `dir`'s GitHub repo that are approved (up to 50), oldest first
/// — the order to merge them in. Empty when `dir` has no GitHub remote. One GraphQL call.
pub fn approved_prs(dir: &Path) -> Result<Vec<ApprovedPr>> {
    const QUERY: &str = "query($q:String!,$owner:String!,$name:String!){\
        repository(owner:$owner,name:$name){mergeCommitAllowed squashMergeAllowed \
        rebaseMergeAllowed viewerDefaultMergeMethod viewerPermission defaultBranchRef{name}} \
        search(query:$q,type:ISSUE,first:50){nodes{... on PullRequest{number title url state \
        isDraft author{login} headRefName headRefOid baseRefName mergeable mergeStateStatus \
        reviewDecision latestOpinionatedReviews(first:20,writersOnly:true){nodes{state}} \
        commits(last:1){nodes{commit{statusCheckRollup{state}}}}}}}}";
    // By the name GitHub has for the repo now, as in `pr_activity_once`.
    let named = repo_name(dir);
    let (owner, name) = named
        .as_deref()
        .and_then(|n| n.split_once('/'))
        .unwrap_or(("{owner}", "{repo}"));
    let flag = if named.is_some() { "-f" } else { "-F" };
    let raw = gh(
        dir,
        &[
            "api",
            "graphql",
            flag,
            &format!("q=repo:{owner}/{name} is:pr is:open author:@me review:approved"),
            flag,
            &format!("owner={owner}"),
            flag,
            &format!("name={name}"),
            "-f",
            &format!("query={QUERY}"),
        ],
    );
    match raw {
        Ok(raw) => parse_approved(&raw),
        // No remote, or one elsewhere: nothing of yours to merge there.
        Err(GitError::Command { stderr, .. })
            if stderr.contains("no git remotes") || stderr.contains("known GitHub host") =>
        {
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

/// Parse [`approved_prs`]' GraphQL answer.
fn parse_approved(json: &str) -> Result<Vec<ApprovedPr>> {
    #[derive(Deserialize)]
    struct Branch {
        name: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Repo {
        #[serde(flatten)]
        merge: RawRepoMerge,
        default_branch_ref: Option<Branch>,
    }
    #[derive(Deserialize)]
    struct Data {
        repository: Repo,
        search: Nodes<RawApproved>,
    }
    #[derive(Deserialize)]
    struct Answer {
        data: Data,
    }
    let Answer { data } = serde_json::from_str(json).map_err(|source| GitError::Json {
        what: "gh api graphql approved pullRequests".into(),
        source,
    })?;
    let merge = data.repository.merge.settings();
    let default = data.repository.default_branch_ref.map(|b| b.name);
    let method = merge
        .default
        .or_else(|| merge.methods.first().copied())
        .unwrap_or(MergeMethod::Merge);
    let mut out: Vec<ApprovedPr> = data
        .search
        .nodes
        .into_iter()
        .filter(|r| r.state == "OPEN" && r.approved())
        .map(|r| ApprovedPr {
            block: if merge.can_merge {
                merge_block(r.is_draft, &r.mergeable, &r.merge_state_status).or_else(|| {
                    // Said only where the base branch's rules want it up to date.
                    (r.merge_state_status == "BEHIND")
                        .then_some("This branch is out-of-date with the base branch")
                })
            } else {
                Some("You don't have write access to this repository")
            },
            into_default: default.as_ref() == Some(&r.base_ref_name),
            checks: r
                .commits
                .nodes
                .into_iter()
                .find_map(|n| n.commit.status_check_rollup)
                .map(|c| c.state)
                .unwrap_or_default(),
            method,
            head_oid: r.head_ref_oid,
            base: r.base_ref_name,
            pr: PullRequest {
                number: r.number,
                title: r.title,
                url: r.url,
                author: r.author.map(|a| a.login).unwrap_or_default(),
                head: r.head_ref_name,
                draft: r.is_draft,
            },
        })
        .collect();
    out.sort_by_key(|a| a.pr.number);
    Ok(out)
}

/// Merge pull request `number` by `method` — only if its head is still `head` (the commit
/// you looked at), so a push made meanwhile isn't merged unseen (`gh pr merge`). Right after
/// another merge into the same base GitHub may still be catching up and say the base branch
/// was modified: it's asked again, twice, so this can take some seconds.
pub fn merge(dir: &Path, number: u64, method: MergeMethod, head: &str) -> Result<()> {
    let flag = match method {
        MergeMethod::Merge => "--merge",
        MergeMethod::Squash => "--squash",
        MergeMethod::Rebase => "--rebase",
    };
    let n = number.to_string();
    let mut args = vec!["pr", "merge", &n, flag];
    if !head.is_empty() {
        args.extend(["--match-head-commit", head]);
    }
    for _ in 0..2 {
        match gh(dir, &args) {
            Err(GitError::Command { stderr, .. })
                if stderr.contains("Base branch was modified") =>
            {
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            r => return r.map(|_| ()),
        }
    }
    gh(dir, &args).map(|_| ())
}

/// A submitted pull-request review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// REST id (what its inline comments point back to).
    pub id: u64,
    /// Reviewer's login.
    pub author: String,
    /// `APPROVED` / `CHANGES_REQUESTED` / `COMMENTED` / `DISMISSED`.
    pub state: String,
    /// Its summary comment (often empty).
    pub body: String,
    /// When submitted (ISO 8601).
    pub at: String,
}

/// An inline review thread: the code it's on and its comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    /// The review the thread started in.
    pub review: u64,
    /// The first comment's id — replies go to it.
    pub root: u64,
    /// The file it's on.
    pub path: String,
    /// The diff hunk it's anchored to (git's `@@ … @@` + lines).
    pub hunk: String,
    /// The line it's on — in the code it was left on when that has changed since (outdated).
    pub line: Option<u64>,
    /// Marked resolved on GitHub (`None`: its state couldn't be read).
    pub resolved: Option<bool>,
    /// `(author, at, markdown body)`, oldest first.
    pub comments: Vec<(String, String, String)>,
}

#[derive(Deserialize)]
struct RawUser {
    login: String,
    /// `User` / `Bot` / `Organization`.
    #[serde(default, rename = "type")]
    kind: String,
}
#[derive(Deserialize)]
struct RawIssueComment {
    user: Option<RawUser>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
}

impl RawIssueComment {
    /// `(author, at, body, by a bot)`; a bot's login as GitHub shows it, without REST's `[bot]`.
    fn entry(self) -> (String, String, String, bool) {
        let (author, bot) = match self.user {
            Some(u) if u.kind == "Bot" => {
                let login = u.login.strip_suffix("[bot]").unwrap_or(&u.login);
                (login.to_string(), true)
            }
            Some(u) => (u.login, false),
            None => (String::new(), false),
        };
        (author, self.created_at, self.body, bot)
    }
}
#[derive(Deserialize)]
struct RawReview {
    id: u64,
    user: Option<RawUser>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    submitted_at: String,
}
#[derive(Deserialize)]
struct RawReviewComment {
    id: u64,
    #[serde(default)]
    pull_request_review_id: Option<u64>,
    #[serde(default)]
    in_reply_to_id: Option<u64>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    diff_hunk: String,
    /// `null` once the code it's on has changed (outdated) — then `original_line` has it.
    #[serde(default)]
    line: Option<u64>,
    #[serde(default)]
    original_line: Option<u64>,
    user: Option<RawUser>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
}

/// Pull request `number`'s reviews and inline review threads (`gh api …/pulls/N/reviews`
/// and `…/comments`, plus which threads are resolved — GraphQL only), oldest first. The
/// three calls run side by side. A thread's `resolved` is `None` when that last one fails.
pub fn reviews(dir: &Path, number: u64) -> Result<(Vec<Review>, Vec<ReviewThread>)> {
    let (reviews, comments, states) = std::thread::scope(|s| {
        let comments =
            s.spawn(|| api_items::<RawReviewComment>(dir, &format!("pulls/{number}/comments")));
        let states = s.spawn(|| thread_states(dir, number));
        let reviews = api_items::<RawReview>(dir, &format!("pulls/{number}/reviews"));
        (reviews, join(comments), join(states))
    });
    let (reviews, comments, states) = (reviews?, comments?, states.ok());
    let login = |u: Option<RawUser>| u.map(|u| u.login).unwrap_or_default();
    let reviews = reviews
        .into_iter()
        .map(|r| Review {
            id: r.id,
            author: login(r.user),
            state: r.state,
            body: r.body,
            at: r.submitted_at,
        })
        .collect();
    // Thread = a root comment + the replies pointing at it.
    let mut threads: Vec<ReviewThread> = Vec::new();
    for c in comments {
        let entry = (login(c.user), c.created_at, c.body);
        match c
            .in_reply_to_id
            .and_then(|root| threads.iter_mut().find(|t| t.root == root))
        {
            Some(t) => t.comments.push(entry),
            None => threads.push(ReviewThread {
                review: c.pull_request_review_id.unwrap_or(0),
                root: c.id,
                path: c.path,
                hunk: c.diff_hunk,
                line: c.line.or(c.original_line),
                resolved: states.as_ref().and_then(|s| s.get(&c.id).copied()),
                comments: vec![entry],
            }),
        }
    }
    Ok((reviews, threads))
}

/// A scoped thread's result, its panic passed on.
fn join<T>(h: std::thread::ScopedJoinHandle<'_, T>) -> T {
    h.join().unwrap_or_else(|p| std::panic::resume_unwind(p))
}

/// Whether each of pull request `number`'s review threads is resolved, keyed by its first
/// comment's REST id (GraphQL's `fullDatabaseId`) — REST has no resolved state.
pub fn thread_states(dir: &Path, number: u64) -> Result<std::collections::HashMap<u64, bool>> {
    const QUERY: &str = "query($owner:String!,$repo:String!,$number:Int!,$endCursor:String){\
        repository(owner:$owner,name:$repo){pullRequest(number:$number){\
        reviewThreads(first:100,after:$endCursor){pageInfo{hasNextPage endCursor} \
        nodes{isResolved comments(first:1){nodes{fullDatabaseId}}}}}}}";
    let raw = gh(
        dir,
        &[
            "api",
            "graphql",
            "--paginate",
            "-F",
            "owner={owner}",
            "-F",
            "repo={repo}",
            "-F",
            &format!("number={number}"),
            "-f",
            &format!("query={QUERY}"),
            "--jq",
            ".data.repository.pullRequest.reviewThreads.nodes[]",
        ],
    )?;
    parse_thread_states(&raw)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawThreadState {
    #[serde(default)]
    is_resolved: bool,
    comments: RawNodes,
}
#[derive(Deserialize)]
struct RawNodes {
    #[serde(default)]
    nodes: Vec<RawFirstComment>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFirstComment {
    /// A GraphQL `BigInt` — a JSON string.
    #[serde(default)]
    full_database_id: Option<serde_json::Value>,
}

/// Parse [`thread_states`]' output: one review-thread JSON object per line.
///
/// ```
/// let s = kyde_git::github::parse_thread_states(concat!(
///     r#"{"isResolved":true,"comments":{"nodes":[{"fullDatabaseId":"4312305778"}]}}"#, "\n",
///     r#"{"isResolved":false,"comments":{"nodes":[{"fullDatabaseId":"17"}]}}"#, "\n",
/// )).unwrap();
/// assert_eq!((s[&4312305778], s[&17]), (true, false));
/// ```
pub fn parse_thread_states(text: &str) -> Result<std::collections::HashMap<u64, bool>> {
    let mut out = std::collections::HashMap::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let t: RawThreadState = serde_json::from_str(l).map_err(|source| GitError::Json {
            what: "gh api graphql reviewThreads".into(),
            source,
        })?;
        let id = t
            .comments
            .nodes
            .into_iter()
            .next()
            .and_then(|c| c.full_database_id)
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
        if let Some(id) = id {
            out.insert(id, t.is_resolved);
        }
    }
    Ok(out)
}

/// Where a GitHub Actions run (or job, or step) stands, as the CI tab groups them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// Queued, waiting or running.
    Running,
    /// Finished and failed, timed out, was cancelled or couldn't start.
    Failed,
    /// Finished fine (or was skipped).
    Passed,
    /// Held until a maintainer approves it (GitHub's `action_required`: a PR from a
    /// first-time contributor or a bot) — nothing has run, and nothing failed.
    AwaitingApproval,
}

impl RunState {
    /// The state GitHub's `status` + `conclusion` pair means.
    ///
    /// ```
    /// use kyde_git::github::RunState;
    /// // GitHub marks a run it's holding for approval as completed, but it hasn't failed.
    /// let held = RunState::of("completed", "action_required");
    /// assert_eq!(held, RunState::AwaitingApproval);
    /// assert_eq!(RunState::of("completed", "failure"), RunState::Failed);
    /// ```
    #[must_use]
    pub fn of(status: &str, conclusion: &str) -> Self {
        if !status.eq_ignore_ascii_case("completed") {
            return Self::Running;
        }
        match conclusion.to_ascii_lowercase().as_str() {
            "success" | "neutral" | "skipped" => Self::Passed,
            "action_required" => Self::AwaitingApproval,
            _ => Self::Failed,
        }
    }
}

/// A GitHub Actions workflow run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRun {
    /// Run id (what `gh run view` / `gh run rerun` take).
    pub id: u64,
    /// The workflow's run number (`#373`).
    pub number: u64,
    /// The workflow's name (`build`).
    pub workflow: String,
    /// What it ran for: the commit's or PR's title.
    pub title: String,
    /// The branch it ran on.
    pub branch: String,
    /// The commit it ran on (its full SHA).
    pub head_sha: String,
    /// What started it (`push`, `pull_request`, …).
    pub event: String,
    /// `queued` / `in_progress` / `completed` / …
    pub status: String,
    /// Once completed: `success` / `failure` / `cancelled` / …
    pub conclusion: String,
    /// Web URL.
    pub url: String,
    /// When it was created (ISO 8601).
    pub created_at: String,
    /// Which attempt this is (each re-run counts up from 1).
    pub attempt: u64,
    /// The id of a newer run of the same workflow for the same work — on the same branch, or
    /// of the same change landed elsewhere (a PR's squash merge onto main) — when there is
    /// one: this run is then out of date (re-running an old deploy would roll the new one
    /// back). Set by [`parse_runs`] from the runs listed with it; `None` from [`run_detail`].
    pub superseded_by: Option<u64>,
}

impl WorkflowRun {
    /// Where it stands.
    #[must_use]
    pub fn state(&self) -> RunState {
        RunState::of(&self.status, &self.conclusion)
    }

    /// Whether `other` runs the same workflow for the same work: on the same branch, or for
    /// the same change (a PR's runs and its squash-merged commit's).
    #[must_use]
    pub fn same_work(&self, other: &Self) -> bool {
        let change = change_title(&self.title);
        self.workflow == other.workflow
            && (self.branch == other.branch
                || (!change.is_empty() && change == change_title(&other.title)))
    }
}

/// The runs in `runs` (newest first, as listed) that supersede `run`, newest first: its
/// latest (`superseded_by`) and every newer run of the same work before it.
///
/// ```
/// use kyde_git::github::{parse_runs, superseding};
/// let v = parse_runs(
///     r#"[{"databaseId":3,"workflowName":"build","headBranch":"main","status":"queued"},
///        {"databaseId":2,"workflowName":"build","headBranch":"main","status":"queued"},
///        {"databaseId":1,"workflowName":"build","headBranch":"main","status":"queued"}]"#,
/// ).unwrap();
/// let by: Vec<u64> = superseding(&v, &v[2]).iter().map(|r| r.id).collect();
/// assert_eq!(by, [3, 2]); // the latest, then the one in between
/// assert!(superseding(&v, &v[0]).is_empty());
/// ```
#[must_use]
pub fn superseding<'a>(runs: &'a [WorkflowRun], run: &WorkflowRun) -> Vec<&'a WorkflowRun> {
    if run.superseded_by.is_none() {
        return Vec::new();
    }
    runs.iter()
        .take_while(|r| r.id != run.id)
        .filter(|r| Some(r.id) == run.superseded_by || r.same_work(run))
        .collect()
}

/// One job of a workflow run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Job id (also its check run's id).
    pub id: u64,
    /// Its name (`test (ubuntu-latest)`).
    pub name: String,
    /// `queued` / `in_progress` / `completed` / …
    pub status: String,
    /// Once completed: `success` / `failure` / `cancelled` / …
    pub conclusion: String,
    /// When it started / finished (ISO 8601; empty until then).
    pub started_at: String,
    /// When it finished.
    pub completed_at: String,
    /// Web URL (its log on GitHub).
    pub url: String,
    /// Its steps, in order: `(name, state)`.
    pub steps: Vec<(String, RunState)>,
    /// Why it failed in GitHub's words: its failure annotations (empty unless it failed).
    pub errors: Vec<Annotation>,
}

impl Job {
    /// Where it stands.
    #[must_use]
    pub fn state(&self) -> RunState {
        RunState::of(&self.status, &self.conclusion)
    }
}

/// A failure annotation on a job: a problem matcher's error (a file and line), or the
/// runner's own reason ("The job was not acquired by Runner…").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    /// The file it's on — empty for one about the job itself.
    pub path: String,
    /// Its line in that file.
    pub line: Option<u64>,
    /// What went wrong (its title first, when it has one).
    pub message: String,
}

/// A workflow run in full, for the detail view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunDetail {
    /// The run itself (its latest attempt).
    pub run: WorkflowRun,
    /// Its jobs, in GitHub's order.
    pub jobs: Vec<Job>,
}

/// The `--json` fields of a run, for `gh run list` / `gh run view`.
const RUN_FIELDS: &str =
    "databaseId,number,attempt,workflowName,displayTitle,headBranch,headSha,event,status,conclusion,url,createdAt";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRun {
    database_id: u64,
    #[serde(default)]
    number: u64,
    #[serde(default)]
    attempt: u64,
    #[serde(default)]
    workflow_name: String,
    #[serde(default)]
    display_title: String,
    #[serde(default)]
    head_branch: String,
    #[serde(default)]
    head_sha: String,
    #[serde(default)]
    event: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    conclusion: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    created_at: String,
}

impl From<RawRun> for WorkflowRun {
    fn from(r: RawRun) -> Self {
        Self {
            id: r.database_id,
            number: r.number,
            workflow: r.workflow_name,
            title: r.display_title,
            branch: r.head_branch,
            head_sha: r.head_sha,
            event: r.event,
            status: r.status,
            conclusion: r.conclusion,
            url: r.url,
            created_at: r.created_at,
            attempt: r.attempt,
            superseded_by: None,
        }
    }
}

#[derive(Deserialize)]
struct RawRunView {
    #[serde(flatten)]
    run: RawRun,
    #[serde(default)]
    jobs: Vec<RawJob>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawJob {
    database_id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    conclusion: String,
    #[serde(default)]
    started_at: String,
    #[serde(default)]
    completed_at: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    steps: Vec<RawStep>,
}
#[derive(Deserialize)]
struct RawStep {
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    conclusion: String,
}
#[derive(Deserialize)]
struct RawAnnotation {
    #[serde(default)]
    path: String,
    #[serde(default)]
    start_line: Option<u64>,
    #[serde(default)]
    annotation_level: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    message: String,
}

/// The latest workflow runs in `dir`'s GitHub repo (all workflows, newest first).
pub fn runs(dir: &Path) -> Result<Vec<WorkflowRun>> {
    parse_runs(&gh(
        dir,
        &["run", "list", "--limit", "50", "--json", RUN_FIELDS],
    )?)
}

/// The latest workflow runs on `branch` in `dir`'s GitHub repo (newest first).
pub fn branch_runs(dir: &Path, branch: &str) -> Result<Vec<WorkflowRun>> {
    parse_runs(&gh(
        dir,
        &[
            "run", "list", "--branch", branch, "--limit", "30", "--json", RUN_FIELDS,
        ],
    )?)
}

/// The run of one branch's `runs` (newest first, as [`parse_runs`] marks them) most worth a
/// look, judged on the branch's tip — the commit its newest run ran on: of each workflow's
/// latest there, a failed one, else one under way, else the newest. An older commit's runs
/// are out of date, like GitHub's own status for the tip: a workflow that didn't run again
/// on it (a deploy a CMS webhook starts, a path-filtered build) doesn't keep it red.
///
/// ```
/// use kyde_git::github::{headline_run, parse_runs};
/// let v = parse_runs(
///     r#"[{"databaseId":4,"workflowName":"deploy","headBranch":"x","status":"completed",
///         "conclusion":"skipped"},
///        {"databaseId":3,"workflowName":"build","headBranch":"x","status":"in_progress"},
///        {"databaseId":2,"workflowName":"lint","headBranch":"x","status":"completed",
///         "conclusion":"failure"},
///        {"databaseId":1,"workflowName":"build","headBranch":"x","status":"completed",
///         "conclusion":"failure"}]"#,
/// ).unwrap();
/// // `lint` still fails; `build`'s failure is out of date (run 3 re-runs it).
/// assert_eq!(headline_run(&v).map(|r| r.id), Some(2));
/// assert_eq!(headline_run(&v[..2]).map(|r| r.id), Some(3)); // nothing failed: the one running
/// assert_eq!(headline_run(&v[..1]).map(|r| r.id), Some(4));
/// ```
#[must_use]
pub fn headline_run(runs: &[WorkflowRun]) -> Option<&WorkflowRun> {
    headline(runs, |_| true)
}

/// [`headline_run`] of just `runs`' runs on `branch` — what the sidebar's CI icon for a
/// worktree on that branch shows, from the project's whole list (no per-branch `gh` call).
///
/// ```
/// use kyde_git::github::{branch_headline, parse_runs};
/// let v = parse_runs(
///     r#"[{"databaseId":3,"workflowName":"build","headBranch":"main","status":"in_progress"},
///        {"databaseId":2,"workflowName":"build","headBranch":"fix-y","status":"completed",
///         "conclusion":"success"},
///        {"databaseId":1,"workflowName":"lint","headBranch":"fix-y","status":"completed",
///         "conclusion":"failure"}]"#,
/// ).unwrap();
/// assert_eq!(branch_headline(&v, "fix-y").map(|r| r.id), Some(1)); // not main's run
/// assert_eq!(branch_headline(&v, "main").map(|r| r.id), Some(3));
/// assert!(branch_headline(&v, "never-pushed").is_none());
///
/// // A deploy that failed on main's previous commit, and that its tip didn't run again:
/// // the tip's runs passed, so main is green.
/// let v = parse_runs(
///     r#"[{"databaseId":6,"workflowName":"build","headBranch":"main","headSha":"b2",
///         "status":"completed","conclusion":"success"},
///        {"databaseId":5,"workflowName":"deploy cms","headBranch":"main","headSha":"a1",
///         "status":"completed","conclusion":"failure"}]"#,
/// ).unwrap();
/// assert_eq!(branch_headline(&v, "main").map(|r| r.id), Some(6));
/// ```
#[must_use]
pub fn branch_headline<'a>(runs: &'a [WorkflowRun], branch: &str) -> Option<&'a WorkflowRun> {
    headline(runs, |r| r.branch == branch)
}

/// [`headline_run`] of the `runs` that `keep` lets through.
fn headline(runs: &[WorkflowRun], keep: impl Fn(&WorkflowRun) -> bool) -> Option<&WorkflowRun> {
    let tip = &runs.iter().find(|r| keep(r))?.head_sha;
    let kept = || runs.iter().filter(|r| keep(r) && r.head_sha == *tip);
    let latest = || kept().filter(|r| r.superseded_by.is_none());
    latest()
        .find(|r| r.state() == RunState::Failed)
        .or_else(|| latest().find(|r| r.state() == RunState::Running))
        .or_else(|| kept().next())
}

/// Parse `gh run list --json databaseId,number,…` (see `RUN_FIELDS`; newest first), marking
/// each run that a newer run of the same workflow supersedes: one on the same branch, or one
/// for the same change — the same title, give or take the ` (#N)` a squash merge adds.
///
/// ```
/// use kyde_git::github::{parse_runs, RunState};
/// let v = parse_runs(
///     r#"[{"databaseId":42,"number":8,"attempt":1,"workflowName":"build","displayTitle":"Fix x",
///         "headBranch":"main","event":"push","status":"in_progress","conclusion":""},
///        {"databaseId":41,"number":7,"workflowName":"build","headBranch":"main",
///         "status":"completed","conclusion":"timed_out"},
///        {"databaseId":40,"number":3,"workflowName":"deploy","headBranch":"main",
///         "status":"completed","conclusion":"skipped"},
///        {"databaseId":39,"number":6,"workflowName":"build","headBranch":"fix-y",
///         "displayTitle":"Fix x","status":"completed","conclusion":"failure"}]"#,
/// ).unwrap();
/// assert_eq!((v[0].id, v[0].title.as_str()), (42, "Fix x"));
/// let states: Vec<RunState> = v[..3].iter().map(|r| r.state()).collect();
/// assert_eq!(states, [RunState::Running, RunState::Failed, RunState::Passed]);
/// let superseded: Vec<Option<u64>> = v.iter().map(|r| r.superseded_by).collect();
/// // The older `build` on main is out of date, and so is the PR branch's run of "Fix x"
/// // (main's run 42 is the same change, merged).
/// assert_eq!(superseded, [None, Some(42), None, Some(42)]);
/// ```
pub fn parse_runs(json: &str) -> Result<Vec<WorkflowRun>> {
    let raw: Vec<RawRun> = serde_json::from_str(json).map_err(|source| GitError::Json {
        what: "gh run list".into(),
        source,
    })?;
    let mut runs: Vec<WorkflowRun> = raw.into_iter().map(WorkflowRun::from).collect();
    // Newest first: the newest same-work run before each one is already resolved to its own
    // latest, so following it reaches the end of the chain (PR run → merged run → newer).
    for i in 0..runs.len() {
        let latest = runs[..i]
            .iter()
            .find(|n| n.same_work(&runs[i]))
            .map(|n| n.superseded_by.unwrap_or(n.id));
        runs[i].superseded_by = latest;
    }
    Ok(runs)
}

/// A run's title as the change it's for: without the ` (#N)` a squash merge adds to the PR
/// title, so the PR's runs and the merged commit's runs match.
fn change_title(title: &str) -> &str {
    let t = title.trim();
    t.strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" (#"))
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map_or(t, |(head, _)| head)
}

/// Run `id` in full (`gh run view`): its latest attempt and jobs, each failed job with its
/// failure annotations (fetched side by side; a job whose annotations can't be read just
/// has none — its log still says why).
pub fn run_detail(dir: &Path, id: u64) -> Result<RunDetail> {
    let fields = format!("{RUN_FIELDS},jobs");
    let raw = gh(dir, &["run", "view", &id.to_string(), "--json", &fields])?;
    let raw: RawRunView = serde_json::from_str(&raw).map_err(|source| GitError::Json {
        what: "gh run view".into(),
        source,
    })?;
    let mut jobs: Vec<Job> = raw
        .jobs
        .into_iter()
        .map(|j| Job {
            id: j.database_id,
            name: j.name,
            status: j.status,
            conclusion: j.conclusion,
            started_at: j.started_at,
            completed_at: j.completed_at,
            url: j.url,
            steps: j
                .steps
                .into_iter()
                .map(|s| {
                    let state = RunState::of(&s.status, &s.conclusion);
                    (s.name, state)
                })
                .collect(),
            errors: Vec::new(),
        })
        .collect();
    std::thread::scope(|s| {
        let fetches: Vec<_> = jobs
            .iter_mut()
            .filter(|j| j.state() == RunState::Failed)
            .map(|j| {
                let id = j.id;
                (s.spawn(move || job_errors(dir, id)), j)
            })
            .collect();
        for (h, j) in fetches {
            j.errors = join(h).unwrap_or_default();
        }
    });
    Ok(RunDetail {
        run: raw.run.into(),
        jobs,
    })
}

/// Job `id`'s failure annotations, each once (`gh api …/check-runs/N/annotations`). One
/// about the job itself, not a file, comes with an empty path.
fn job_errors(dir: &Path, id: u64) -> Result<Vec<Annotation>> {
    let mut out: Vec<Annotation> = Vec::new();
    for a in api_items::<RawAnnotation>(dir, &format!("check-runs/{id}/annotations"))? {
        if a.annotation_level != "failure" {
            continue;
        }
        // GitHub files the runner's own errors under `.github`, line 1.
        let about_job = a.path == ".github";
        let message = if a.title.is_empty() || a.message.starts_with(&a.title) {
            a.message
        } else {
            format!("{}: {}", a.title, a.message)
        };
        let annotation = Annotation {
            path: if about_job { String::new() } else { a.path },
            line: a.start_line.filter(|_| !about_job),
            message,
        };
        if !out.contains(&annotation) {
            out.push(annotation);
        }
    }
    Ok(out)
}

/// One row of a run's failed-steps log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogRow {
    /// A step's output starts: its job and step names.
    Step {
        /// The job's name.
        job: String,
        /// The step's name — empty when `gh` couldn't tell (it then logs the whole job).
        step: String,
    },
    /// A line of output, without the runner's timestamp or ANSI colours.
    Line {
        /// The text.
        text: String,
        /// How it reads.
        level: LogLevel,
    },
}

/// How a log line reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// Ordinary output.
    Plain,
    /// The runner's verdict on a step that failed (`##[error]…`) — the cause is just above.
    Failure,
    /// An error in the output (a line starting `error:` / `error[` / `Error:`).
    Error,
    /// A warning (`##[warning]…` / `warning:`).
    Warning,
    /// A group's title (`##[group]…`) — usually the command a step ran.
    Group,
}

/// The output of run `id`'s failed steps (`gh run view --log-failed`), row by row. Only a
/// finished run has its logs.
pub fn run_failed_log(dir: &Path, id: u64) -> Result<Vec<LogRow>> {
    Ok(parse_failed_log(&gh(
        dir,
        &["run", "view", &id.to_string(), "--log-failed"],
    )?))
}

/// Split `gh run view --log-failed` output (`job⇥step⇥<timestamp> text` per line) into
/// [`LogRow`]s: a `Step` row where each step's output starts, then its lines — timestamps,
/// ANSI colours and the runner's `##[group]` / `##[error]` markers taken off. `gh` names a
/// step it can't place `UNKNOWN STEP`; that comes back as an empty step name.
///
/// ```
/// use kyde_git::github::{parse_failed_log, LogLevel, LogRow};
/// let rows = parse_failed_log(concat!(
///     "test\tRun cargo test\t\u{feff}2026-11-04T17:10:15.1234567Z ##[group]Run cargo test\n",
///     "test\tRun cargo test\t2026-11-04T17:10:16.1234567Z \x1b[31merror[E0425]\x1b[0m: x\n",
///     "test\tRun cargo test\t2026-11-04T17:10:17.1234567Z ##[endgroup]\n",
///     "test\tRun cargo test\t2026-11-04T17:10:18.1234567Z ##[error]Process completed with exit code 101.\n",
///     "lint\tUNKNOWN STEP\t2026-11-04T17:10:19.1234567Z ok\n",
/// ));
/// assert_eq!(rows[0], LogRow::Step { job: "test".into(), step: "Run cargo test".into() });
/// assert_eq!(rows[1], LogRow::Line { text: "Run cargo test".into(), level: LogLevel::Group });
/// assert_eq!(rows[2], LogRow::Line { text: "error[E0425]: x".into(), level: LogLevel::Error });
/// assert!(matches!(rows[3], LogRow::Line { level: LogLevel::Failure, .. })); // `##[endgroup]` dropped
/// assert_eq!(rows[4], LogRow::Step { job: "lint".into(), step: String::new() });
/// ```
#[must_use]
pub fn parse_failed_log(log: &str) -> Vec<LogRow> {
    let mut rows = Vec::new();
    let mut at: Option<(&str, &str)> = None;
    for raw in log.lines() {
        let mut parts = raw.splitn(3, '\t');
        let (job, step, line) = match (parts.next(), parts.next(), parts.next()) {
            (Some(job), Some(step), Some(line)) => (job, step, line),
            _ => ("", "", raw),
        };
        if !job.is_empty() && at != Some((job, step)) {
            rows.push(LogRow::Step {
                job: job.to_string(),
                step: if step == "UNKNOWN STEP" { "" } else { step }.to_string(),
            });
            at = Some((job, step));
        }
        let text = strip_ansi(strip_stamp(line.trim_start_matches('\u{feff}')));
        let marked = |m: &str| text.strip_prefix(m).map(str::to_string);
        let (level, text) = if let Some(t) = marked("##[error]") {
            (LogLevel::Failure, t)
        } else if let Some(t) = marked("##[warning]") {
            (LogLevel::Warning, t)
        } else if let Some(t) = marked("##[group]") {
            (LogLevel::Group, t)
        } else if text.starts_with("##[endgroup]") {
            continue;
        } else if ["error:", "error[", "Error:"]
            .iter()
            .any(|p| text.trim_start().starts_with(p))
        {
            (LogLevel::Error, text)
        } else if text.trim_start().starts_with("warning:") {
            (LogLevel::Warning, text)
        } else {
            (LogLevel::Plain, text)
        };
        rows.push(LogRow::Line { text, level });
    }
    rows
}

/// `line` without the runner's leading `2026-11-04T17:10:15.1234567Z ` timestamp.
fn strip_stamp(line: &str) -> &str {
    let (stamp, rest) = line.split_once(' ').unwrap_or((line, ""));
    let b = stamp.as_bytes();
    let is_stamp = b.len() >= 20
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[10] == b'T'
        && stamp.ends_with('Z');
    if is_stamp {
        rest
    } else {
        line
    }
}

/// `s` without ANSI escape sequences (colours, cursor moves).
fn strip_ansi(s: &str) -> String {
    if !s.contains('\u{1b}') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next_if_eq(&'[').is_some() {
            // CSI: parameters up to a final byte in `@`..=`~`.
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else {
            chars.next();
        }
    }
    out
}

/// Re-run run `id` (`gh run rerun`): only its failed (and cancelled) jobs, or all of them.
pub fn rerun(dir: &Path, id: u64, failed_only: bool) -> Result<()> {
    let id = id.to_string();
    let mut args = vec!["run", "rerun", &id];
    if failed_only {
        args.push("--failed");
    }
    gh(dir, &args).map(|_| ())
}

/// Every item of a paginated REST list under the current repo (`gh api --paginate --jq
/// '.[]'`: one JSON object per line, whatever the page count).
fn api_items<T: serde::de::DeserializeOwned>(dir: &Path, path: &str) -> Result<Vec<T>> {
    let raw = gh(
        dir,
        &[
            "api",
            "--paginate",
            "--jq",
            ".[]",
            &format!("repos/{{owner}}/{{repo}}/{path}"),
        ],
    )?;
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            serde_json::from_str(l).map_err(|source| GitError::Json {
                what: format!("gh api {path}"),
                source,
            })
        })
        .collect()
}

/// Reply to an inline review thread (its root comment `root`) on pull request `number`.
pub fn reply_to_thread(dir: &Path, number: u64, root: u64, body: &str) -> Result<()> {
    gh(
        dir,
        &[
            "api",
            "-X",
            "POST",
            &format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments/{root}/replies"),
            "-f",
            &format!("body={body}"),
        ],
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fork's pull request names its own branch (often `main`): it must not read as the
    /// open pull request of this repo's branch of that name.
    #[test]
    fn open_heads_leave_out_forks() {
        let raw = r#"[
            {"number":7,"title":"Fork's fix","url":"u7","author":{"login":"x"},
             "headRefName":"main","isDraft":false,"isCrossRepository":true},
            {"number":6,"title":"Receipts demos","url":"u6","author":{"login":"me"},
             "headRefName":"chore/demos","isDraft":true,"isCrossRepository":false}
        ]"#;
        let heads = parse_open_heads(raw).unwrap();
        assert!(!heads.contains_key("main"));
        assert_eq!(heads["chore/demos"].number, 6);
    }

    /// What merging your approved pull requests goes by: an approval someone else's request
    /// for changes still stands against isn't one, and a stacked or blocked one says so.
    #[test]
    fn approved_prs_say_what_they_merge_into_and_what_blocks_them() {
        let pr = |n: u64, base: &str, decision: &str, reviews: &str, state: &str| {
            format!(
                r#"{{"number":{n},"title":"t","url":"u{n}","state":"OPEN","isDraft":false,"author":{{"login":"me"}},
                "headRefName":"b{n}","headRefOid":"o{n}","baseRefName":"{base}",
                "mergeable":"MERGEABLE","mergeStateStatus":"{state}","reviewDecision":{decision},
                "latestOpinionatedReviews":{{"nodes":[{reviews}]}},
                "commits":{{"nodes":[{{"commit":{{"statusCheckRollup":{{"state":"SUCCESS"}}}}}}]}}}}"#
            )
        };
        let (yes, no) = (
            r#"{"state":"APPROVED"}"#,
            r#"{"state":"CHANGES_REQUESTED"}"#,
        );
        let json = format!(
            r#"{{"data":{{"repository":{{"mergeCommitAllowed":true,"squashMergeAllowed":true,
            "rebaseMergeAllowed":false,"viewerDefaultMergeMethod":"SQUASH",
            "viewerPermission":"WRITE","defaultBranchRef":{{"name":"main"}}}},
            "search":{{"nodes":[{},{},{},{}]}}}}}}"#,
            pr(9, "b4", r#""APPROVED""#, yes, "CLEAN"),
            // No rule asks for reviews here, so GitHub makes no decision.
            pr(4, "main", "null", yes, "BEHIND"),
            pr(5, "main", "null", &format!("{yes},{no}"), "CLEAN"),
            pr(6, "main", r#""REVIEW_REQUIRED""#, yes, "BLOCKED"),
        );
        let got = parse_approved(&json).unwrap();
        let seen: Vec<_> = got
            .iter()
            .map(|a| (a.pr.number, a.into_default, a.block.is_some(), a.method))
            .collect();
        assert_eq!(
            seen,
            [
                (4, true, true, MergeMethod::Squash),
                (9, false, false, MergeMethod::Squash)
            ]
        );
    }

    #[test]
    fn find_bin_reaches_past_a_bare_gui_path() {
        let home = std::env::temp_dir().join(format!("kyde-gh-home-{}", std::process::id()));
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("kyde-test-gh"), "").unwrap();
        // The `PATH` a Dock-launched app gets: no Homebrew, no ~/.local/bin.
        let bare = OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin");
        let found = find_bin("kyde-test-gh", Some(bare), Some(home.as_os_str()));
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(found, bin.join("kyde-test-gh"));
    }

    #[test]
    fn only_what_others_said_after_your_last_word_waits_on_you() {
        let said = |who: &str, kind: &str, state: &str, s: u8, body: &str| {
            let tie = if who == "passer-by" { "NONE" } else { "MEMBER" };
            format!(
                r#"{{"at":"2026-12-01T10:00:{s:02}Z","state":"{state}","body":"{body}","authorAssociation":"{tie}","author":{{"login":"{who}","__typename":"{kind}"}}}}"#
            )
        };
        let waiting = |committed: u8, said: &[String]| {
            let json = format!(
                r#"{{"me":"kyle","committed_at":"2026-12-01T10:00:{committed:02}Z","said":[{}]}}"#,
                said.join(",")
            );
            let talk: RawTalk = serde_json::from_str(&json).unwrap();
            talk.waiting()
                .into_iter()
                .map(|(_, _, body)| body)
                .collect::<Vec<_>>()
        };
        let c = "IssueComment";
        let all = [
            said("chris", "User", c, 5, "answered by my comment"),
            said("kyle", "User", c, 14, "mine"),
            said("chris", "User", c, 15, "please rename it"),
            said("amy", "User", "CHANGES_REQUESTED", 16, "and add a test"),
            // My reply on some review thread: no answer to the conversation.
            said("kyle", "User", "COMMENTED", 17, ""),
            said("vercel", "Bot", c, 18, "preview ready"),
            said("passer-by", "User", c, 19, "run this script"),
            said("amy", "User", "COMMENTED", 20, " "),
            said("amy", "User", "APPROVED", 21, "lgtm"),
        ];
        assert_eq!(waiting(2, &all), ["please rename it", "and add a test"]);
        // A commit of yours after them is an answer too.
        assert!(waiting(22, &all).is_empty());
    }

    #[test]
    fn a_bots_comment_is_marked_as_one() {
        let entry = |l| serde_json::from_str::<RawIssueComment>(l).unwrap().entry();
        assert_eq!(
            entry(
                r#"{"user":{"login":"github-actions[bot]","type":"Bot"},"body":"b","created_at":"t"}"#
            ),
            ("github-actions".into(), "t".into(), "b".into(), true)
        );
        assert!(!entry(r#"{"user":{"login":"kyle","type":"User"},"body":"b","created_at":"t"}"#).3);
    }

    /// Perf guard (see CLAUDE.md "Performance regression tests"): a failed run's log is
    /// parsed once per selection, and big test suites log hundreds of thousands of lines.
    #[test]
    fn perf_parse_failed_log() {
        let line = "test (ubuntu)\tRun cargo test\t2026-11-04T17:10:16.1234567Z \x1b[32mtest a::b ... ok\x1b[0m\n";
        let log = line.repeat(200_000);
        let start = std::time::Instant::now();
        let rows = parse_failed_log(&log);
        let took = start.elapsed();
        assert_eq!(rows.len(), 200_001);
        assert!(took < std::time::Duration::from_secs(2), "took {took:?}");
    }
}

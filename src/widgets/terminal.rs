//! Embedded terminal — a real PTY-backed VTE terminal, gated behind the `terminal`
//! Cargo feature (so the whole module + alacritty's ~2MB of parse tables leave the
//! binary when the feature is off, exactly like a language pack).
//!
//! Architecture (mirrors the `editor` module's entity + custom-Element split):
//!   - `TerminalView` is an Entity owning the alacritty `Term` grid, the PTY notifier,
//!     and the background IO thread's `EventLoop`. It is the focusable widget: typed
//!     text + control keys are translated to bytes and written to the PTY here.
//!   - `EventProxy` is alacritty's `EventListener` — the IO thread calls it on new
//!     output (`Wakeup`), title changes, child exit, etc. It forwards each event over a
//!     `futures` channel to a gpui foreground task, which repaints / writes-back / etc.
//!     (gpui entities aren't `Send`, so the IO thread can't touch them directly.)
//!   - `TerminalElement` is the custom `Element` that locks the grid each frame, shapes
//!     one line per visible row with per-cell fg/bg, and paints the block cursor.
//!
//! The shell itself (zsh/bash) owns command history (Up arrow), tab-completion, line
//! editing — all we do is faithfully relay keystrokes and render the bytes back. So
//! Up-arrow history "just works" once we send the correct `ESC [ A` for the Up key.
use crate::editor::{CodeEditor, EditorEvent};
use crate::theme;
use alacritty_terminal::event::{Event as AlacEvent, EventListener, Notify, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::{Cell, Flags, LineLength};
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::{test::TermSize, Config, Term, TermMode};
use alacritty_terminal::tty::{self, Options as PtyOptions, Shell};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape, NamedColor, Rgb};
use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui::{
    div, fill, point, prelude::*, px, relative, svg, App, Bounds, ContentMask, Context,
    DispatchPhase, ElementId, Entity, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla,
    KeyDownEvent, LayoutId, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, ScrollWheelEvent, ShapedLine, Style, TextRun, UnderlineStyle, Window,
};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default grid until the first paint measures the real cell size and resizes.
const INIT_COLS: u16 = 80;
const INIT_ROWS: u16 = 24;
/// How long a pane size must hold, mid-burst, before the grid + PTY follow it. A live window
/// drag changes the size every frame; resizing on each one has the app (Claude Code) redraw
/// for a width the grid has already left — its absolute-column moves clamp at the narrower
/// edge and the text lands scrambled in history. One resize when the drag settles, like
/// kitty's `resize_debounce_time`.
const RESIZE_SETTLE: Duration = Duration::from_millis(100);

/// Scrollbar gutter width, thumb thickness and end inset — the editor panes' (`with_scrollbars`).
const SB_BAR: f32 = 12.0;
const SB_THUMB: f32 = 6.0;
const SB_END: f32 = 8.0;

/// How often an open find re-counts while output streams in.
const FIND_RESCAN: Duration = Duration::from_millis(500);

/// Opacity of SGR-dim (faint) text, e.g. Claude's greyed prompt suggestion.
const DIM_ALPHA: f32 = 0.5;

#[cfg(target_os = "windows")]
fn default_shell() -> String {
    windows_shell_from_comspec(std::env::var("COMSPEC").ok())
}

#[cfg(target_os = "windows")]
fn windows_shell_from_comspec(comspec: Option<String>) -> String {
    comspec
        .filter(|shell| !shell.trim().is_empty())
        .unwrap_or_else(|| "cmd.exe".to_string())
}

#[cfg(target_os = "macos")]
pub(crate) fn default_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn default_shell() -> String {
    shell_from(std::env::var("SHELL").ok(), passwd_shell)
}

/// Off macOS: `$SHELL`, else the login shell in the user database, else `/bin/sh`. A launch
/// from a desktop entry can arrive without `SHELL`, and zsh isn't installed on most Linux
/// systems (Ubuntu ships bash), so `/bin/zsh` would leave a dead tab. Pure; `passwd` is the
/// user-database lookup.
#[cfg(all(unix, not(target_os = "macos")))]
fn shell_from(env: Option<String>, passwd: impl FnOnce() -> Option<String>) -> String {
    env.filter(|s| !s.trim().is_empty())
        .or_else(passwd)
        .unwrap_or_else(|| "/bin/sh".to_string())
}

/// The current user's login shell from the user database (`/etc/passwd`, LDAP, …).
#[cfg(all(unix, not(target_os = "macos")))]
fn passwd_shell() -> Option<String> {
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buf: Vec<libc::c_char> = vec![0; 4096];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: `entry`, `buf` and `found` are live, writable and passed with `buf`'s real
    // length; getpwuid_r fills `entry` (its strings point into `buf`) and sets `found` to
    // `entry` on success, or leaves it null when there is no entry or on error.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            entry.as_mut_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut found,
        )
    };
    if rc != 0 || found.is_null() {
        return None;
    }
    // SAFETY: `found` is non-null, so `entry` was filled; `pw_shell` is null or a
    // NUL-terminated string inside `buf`, which outlives this read.
    let shell = unsafe {
        let p = (*found).pw_shell;
        if p.is_null() {
            return None;
        }
        std::ffi::CStr::from_ptr(p)
            .to_str()
            .ok()?
            .trim()
            .to_string()
    };
    (!shell.is_empty()).then_some(shell)
}

/// Forwards alacritty IO-thread events to the gpui foreground over an unbounded channel.
/// `Clone` because both the `Term` and the `EventLoop` need a handle to the same sink.
#[derive(Clone)]
struct EventProxy(UnboundedSender<AlacEvent>);

impl EventListener for EventProxy {
    fn send_event(&self, event: AlacEvent) {
        // Best-effort: if the receiver (the view) is gone, the terminal is closing.
        let _ = self.0.unbounded_send(event);
    }
}

/// Where a terminal's bytes go and come from.
enum Backend {
    /// Its own PTY, driven by alacritty's IO thread.
    Local {
        notifier: Notifier,
        /// IO-thread handle, kept for lifetime ownership. On `Drop` we send `Msg::Shutdown`
        /// so the thread drains + exits and the PTY/child are torn down.
        _io: std::thread::JoinHandle<(
            EventLoop<tty::Pty, EventProxy>,
            alacritty_terminal::event_loop::State,
        )>,
    },
    /// An agent host's PTY (see `agent_host`), over its socket — it outlives this view. Shared
    /// with the reader thread, which swaps in a new connection when it reattaches.
    #[cfg(unix)]
    Host {
        stream: Arc<std::sync::Mutex<std::os::unix::net::UnixStream>>,
    },
}

impl Backend {
    fn write(&self, bytes: std::borrow::Cow<'static, [u8]>) {
        match self {
            Self::Local { notifier, .. } => notifier.notify(bytes),
            #[cfg(unix)]
            Self::Host { stream, .. } => {
                let mut s = stream
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let _ = crate::agent_host::write_frame(&mut *s, crate::agent_host::INPUT, &bytes);
            }
        }
    }

    fn resize(&mut self, ws: WindowSize) {
        match self {
            Self::Local { notifier, .. } => notifier.on_resize(ws),
            #[cfg(unix)]
            Self::Host { stream, .. } => {
                let mut s = stream
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let _ = crate::agent_host::write_frame(
                    &mut *s,
                    crate::agent_host::RESIZE,
                    &crate::agent_host::resize_payload(ws),
                );
            }
        }
    }
}

/// One terminal tab: the grid + the PTY plumbing + render state.
pub struct TerminalView {
    focus: FocusHandle,
    term: Arc<FairMutex<Term<EventProxy>>>,
    backend: Backend,
    /// Window/tab title as set by the shell (OSC 0/2). Falls back to "Local".
    pub title: String,
    /// Child process has exited — the tab shows a closed marker.
    pub exited: bool,
    /// Last grid size pushed to the PTY (cols, rows), so we only resize on a real change.
    last_size: (u16, u16),
    /// A pane size waiting out [`RESIZE_SETTLE`], and since when (see `resize`).
    pending_size: Option<((u16, u16), Instant)>,
    /// When the grid + PTY last changed size (`None` = never; the first size doesn't wait).
    resized_at: Option<Instant>,
    /// Measured cell size in px, cached from the most recent paint (for wheel/mouse math).
    cell: (f32, f32),
    bounds: Option<Bounds<Pixels>>,
    /// True while a left-drag text selection is in progress.
    selecting: bool,
    /// Right-click context menu anchor (window-space), `None` = closed.
    menu_at: Option<gpui::Point<Pixels>>,
    /// Rows the content is pushed down by bottom-anchoring (see `prepaint`), so mouse
    /// positions map back onto the grid.
    shift: u16,
    /// Bottom-anchor content that hasn't filled the pane yet (agent tabs — their input box
    /// sits at the bottom). Off for the IDE's bottom terminal panel.
    pub anchor_bottom: bool,
    /// The shell's process id — what runs under it (an agent) can be probed. Shared: a host
    /// reports it in its first frame.
    pid: Arc<std::sync::atomic::AtomicU32>,
    /// When you last typed or pasted into it.
    pub last_input: Option<std::time::Instant>,
    /// Claude Code in it has finished its turn (Kyde's hook says so; see `set_claude_done`) —
    /// the only time it shows a prompt suggestion, which then acts as typed text: the cursor
    /// is drawn at its end, and typing there accepts it first (`accept_suggestion`). Its
    /// other greyed hints in the box come while it starts up or works.
    claude_done: bool,
    /// The suggestion last accepted or cleared (Backspace) for you. Claude greys it back in
    /// whenever the box is emptied; that time it's left out, so the box shows empty.
    taken_suggestion: Option<String>,
    /// Input held back while Claude takes in an accepted suggestion, then written in order.
    held: Option<Vec<u8>>,
    /// Wheel pixels short of a whole line, carried to the next event (a trackpad sends a few
    /// px at a time; rounding each event alone dropped every one under half a line).
    scroll_px: f32,
    /// A scrollbar thumb drag in progress.
    sb_drag: Option<SbDrag>,
    /// Find (⌘F), built the first time it opens.
    find: Option<TermFind>,
    /// Agent tabs: the find reaches the other tabs too — this worktree's, or every
    /// worktree's ([`FindScope`]). Kyde does the reaching ([`TerminalEvent::FindOut`]).
    pub scoped_find: bool,
    /// The key that opens that find on every worktree, for its tip (none off macOS, where it's
    /// the terminal's own find key).
    pub find_all_key: Option<String>,
    /// The link under the mouse while ⌘ (Ctrl off macOS) is held: drawn underlined, with
    /// a pointing hand, so you can see a click will open it.
    link: Option<Link>,
    /// File paths a link broken short of the grid's edge would spell, read on down the rows
    /// under it (see [`broken_short`]): whether each was on disk, and when that was last
    /// looked up — off the UI thread, by [`Self::look_up`].
    on_disk: std::collections::HashMap<String, (bool, Instant)>,
}

/// A link in the grid: the columns it spans on each row it's on — more than one when it
/// wrapped — and where it goes.
#[derive(Clone, Debug, PartialEq)]
struct Link {
    rows: Vec<(Line, std::ops::Range<usize>)>,
    target: Target,
}

impl Link {
    /// Whether the link takes in column `col` of grid row `line`.
    fn covers(&self, line: Line, col: usize) -> bool {
        self.rows
            .iter()
            .any(|(l, c)| *l == line && c.contains(&col))
    }
}

/// Where a link goes: a web page, or a file to open (at a line, if it named one).
#[derive(Clone, Debug, PartialEq)]
enum Target {
    Url(String),
    File { path: PathBuf, line: Option<u32> },
}

impl Target {
    /// What a link's text points at: an http(s) URL, else a file path — `~` expanded, a
    /// shell's `\ ` read as the space it stands for, and a trailing `:line` or `:line:col`
    /// taken as the line to open it at.
    fn parse(text: &str) -> Self {
        if text.starts_with("http://") || text.starts_with("https://") {
            return Self::Url(text.to_string());
        }
        let text = text.replace("\\ ", " ");
        let (mut path, mut line) = (text.as_str(), None);
        for _ in 0..2 {
            match path.rsplit_once(':').map(|(p, n)| (p, n.parse::<u32>())) {
                Some((p, Ok(n))) => (path, line) = (p, Some(n)),
                _ => break,
            }
        }
        let path = match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
            (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
            _ => PathBuf::from(path),
        };
        Self::File { path, line }
    }

    /// An OSC-8 hyperlink's target: a `file://` URI is a file, an http(s) one a URL, and
    /// anything else no link at all. The program printing it picks the target and the text
    /// shown over it, so a "GitHub" link could be a `.command` file in the repo, an `smb://`
    /// share or another app's URL scheme. `open` would launch any of them.
    fn from_uri(uri: &str) -> Option<Self> {
        if uri.starts_with("http://") || uri.starts_with("https://") {
            return Some(Self::Url(uri.to_string()));
        }
        let rest = uri.strip_prefix("file://")?;
        // `file://host/path` — the path starts at the first `/` after the host.
        let path = rest.find('/').map_or("", |i| &rest[i..]);
        Some(Self::File {
            path: PathBuf::from(percent_decode(path)),
            line: None,
        })
    }
}

/// `%XX` escapes in a URI path decoded (a `%` that isn't one is kept as is).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A scrollbar drag: the cursor y it started at, and how many lines sat above the view then.
#[derive(Clone, Copy)]
struct SbDrag {
    start_y: f32,
    start_top: f32,
}

/// The scrollbar as drawn: thumb length and top in its track, lines of scrollback, and how
/// many of them sit above the view.
struct Sb {
    track: f32,
    len: f32,
    pos: f32,
    hist: usize,
    top: usize,
}

/// Terminal find: the query box and the match it's on.
struct TermFind {
    open: bool,
    query: Entity<CodeEditor>,
    _query_sub: gpui::Subscription,
    /// The query as last searched for, and compiled (`None` while empty).
    text: String,
    regex: Option<RegexSearch>,
    /// Where a scoped find looks ([`TerminalView::scoped_find`]).
    scope: FindScope,
    /// "Replies" is ticked: a scoped find takes in everything, not just your messages.
    replies: bool,
    /// Whether the last scan kept to your messages ([`TermFind::keeps_to_yours`]).
    mine: bool,
    /// Matches in the scope's other tabs before and after this one, as Kyde last counted them
    /// (`None` = not counted yet for this query + scope).
    elsewhere: Option<(usize, usize)>,
    /// It was opened here from another tab: the query box takes focus as this tab is shown.
    claim_focus: bool,
    /// The current match where it was found, with the scrollback size and scroll offset then
    /// (the offset adjusted for our own scrolling since) — see [`shifted`].
    cur: Option<(Match, usize, isize)>,
    /// Matches in the whole buffer at the last scan, and which is current (1 = newest; 0 =
    /// none).
    count: usize,
    index: usize,
    scanned: Option<Instant>,
    /// The re-count held back by [`FIND_RESCAN`], so one still follows the last output.
    rescan: Option<gpui::Task<()>>,
}

impl TermFind {
    /// Whether a scoped find of `term` keeps to the messages you sent: unless "Replies" is
    /// ticked, or it's on just this tab and that holds none (a shell's), which it searches
    /// whole.
    fn keeps_to_yours<T>(&self, term: &Term<T>) -> bool {
        !self.replies && (self.scope != FindScope::Tab || last_prompt(term).is_some())
    }
}

/// Which match a find scan lands on.
#[derive(Clone, Copy)]
enum Pick {
    /// The query changed: the newest match at or above the bottom of the view.
    Fresh,
    /// Toward the top of the scrollback (Enter, ⌘G).
    Older,
    /// Toward the live screen (⇧Enter, ⇧⌘G).
    Newer,
    /// Just re-count, staying on the current match.
    Keep,
    /// The oldest / newest match: a find stepping in from the tab above / below.
    Oldest,
    Newest,
}

/// Where an agent tab's find looks: only this tab (⌘F), its worktree's tabs, or every
/// worktree's (⌘⇧F). Past a tab's first / last match the wider two go on into the next tab
/// that has one.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FindScope {
    #[default]
    Tab,
    Worktree,
    All,
}

/// What a scoped find looks for, in every tab it searches.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct FindQuery {
    pub text: String,
    /// Only in the messages you sent, not in the replies.
    pub mine: bool,
}

/// A step went past this tab's first / last match (a scoped find hands it on instead).
struct AtEdge;

/// A terminal's buffer, to search off the UI thread (Kyde counts a scoped find's matches in
/// the other tabs).
#[derive(Clone)]
pub struct Searcher(Arc<FairMutex<Term<EventProxy>>>);

/// How many times each of `terms` holds `query`, as the find bar matches it (literal,
/// smart-case). Locks each in turn — run it off the UI thread.
pub fn count_matches(terms: &[Searcher], query: &FindQuery) -> Vec<usize> {
    let Ok(mut regex) = RegexSearch::new(&literal_regex(&query.text)) else {
        return vec![0; terms.len()];
    };
    terms
        .iter()
        .map(|s| scan_all(&s.0.lock(), &mut regex, query.mine).len())
        .collect()
}

impl TerminalView {
    pub fn new(working_dir: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        Self::with_env(working_dir, std::collections::HashMap::new(), cx)
    }

    /// A terminal whose shell gets `env` on top of Kyde's own environment.
    pub fn with_env(
        working_dir: Option<PathBuf>,
        env: std::collections::HashMap<String, String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = unbounded::<AlacEvent>();
        let proxy = EventProxy(tx);

        let shell = default_shell();
        #[cfg(target_os = "macos")]
        let env = crate::platform::locale::with_lang(env);
        let options = PtyOptions {
            shell: Some(Shell::new(shell, Vec::new())),
            working_directory: working_dir,
            drain_on_exit: false,
            env,
            #[cfg(target_os = "windows")]
            escape_args: true,
        };

        let window_size = WindowSize {
            num_lines: INIT_ROWS,
            num_cols: INIT_COLS,
            cell_width: 8,
            cell_height: 16,
        };

        let config = Config::default();
        let term = Term::new(
            config,
            &TermSize::new(INIT_COLS as usize, INIT_ROWS as usize),
            proxy.clone(),
        );
        let term = Arc::new(FairMutex::new(term));

        // Blessed expects: spawning the PTY + its event loop can only fail on a fatal OS
        // condition (exhausted fds / no pty device). The terminal can't exist without them and
        // this constructor returns `Self`, not `Result`, so a clear panic is the right call.
        // (Promoting the whole terminal-spawn path to `Result` is a tracked scaffold follow-up.)
        // `tty::new` is safe; the PTY fd is owned by the returned Pty.
        #[allow(clippy::expect_used)]
        let pty = tty::new(&options, window_size, 0).expect("failed to spawn PTY");
        let pid = Arc::new(std::sync::atomic::AtomicU32::new(pty.child().id()));

        #[allow(clippy::expect_used)]
        let event_loop = EventLoop::new(term.clone(), proxy, pty, false, false)
            .expect("failed to create terminal event loop");
        let notifier = Notifier(event_loop.channel());
        let io = event_loop.spawn();
        Self::pump_events(rx, cx);
        Self::build(term, Backend::Local { notifier, _io: io }, pid, cx)
    }

    /// Connect to agent host `id` as a viewer (for [`Self::attach`]). Fails when the host
    /// isn't running.
    #[cfg(unix)]
    pub fn connect_host(
        id: &str,
    ) -> std::io::Result<(
        std::os::unix::net::UnixStream,
        std::os::unix::net::UnixStream,
    )> {
        use crate::agent_host as host;
        let mut stream = std::os::unix::net::UnixStream::connect(host::sock_path(id))?;
        host::write_frame(&mut stream, host::ATTACH, &[])?;
        let reader = stream.try_clone()?;
        Ok((stream, reader))
    }

    /// A view on agent host `id`'s terminal (see `agent_host`), over a [`Self::connect_host`]
    /// connection: its recent output is replayed, then it streams live.
    #[cfg(unix)]
    pub fn attach(
        id: &str,
        conn: (
            std::os::unix::net::UnixStream,
            std::os::unix::net::UnixStream,
        ),
        cx: &mut Context<Self>,
    ) -> Self {
        let id = id.to_string();
        Self::attach_with(conn, move || Self::connect_host(&id), cx)
    }

    /// [`Self::attach`], reattaching with `reconnect` when the host hangs up without `EXIT` —
    /// it drops a view that falls behind (`agent_host::broadcast`). The tab closes only once
    /// the agent's terminal has, or its host is gone.
    #[cfg(unix)]
    fn attach_with(
        (stream, mut reader): (
            std::os::unix::net::UnixStream,
            std::os::unix::net::UnixStream,
        ),
        mut reconnect: impl FnMut() -> std::io::Result<(
                std::os::unix::net::UnixStream,
                std::os::unix::net::UnixStream,
            )> + Send
            + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        use crate::agent_host as host;
        type Parser =
            alacritty_terminal::vte::ansi::Processor<alacritty_terminal::vte::ansi::StdSyncHandler>;
        let (tx, rx) = unbounded::<AlacEvent>();
        let proxy = EventProxy(tx);
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &TermSize::new(INIT_COLS as usize, INIT_ROWS as usize),
            proxy.clone(),
        )));
        let pid = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let stream = Arc::new(std::sync::Mutex::new(stream));
        {
            let (term, pid) = (term.clone(), pid.clone());
            // Weak: once the view (and its backend) is gone, nothing reattaches.
            let writer = Arc::downgrade(&stream);
            std::thread::spawn(move || {
                let mut parser = Parser::new();
                let mut frames = host::FrameReader::default();
                // This connection got its HELLO: a hang-up after that is worth reattaching.
                let mut served = false;
                loop {
                    // A synchronized update left open is flushed at its deadline.
                    let wait = parser.sync_timeout().sync_timeout().map(|d| {
                        d.saturating_duration_since(std::time::Instant::now())
                            .max(std::time::Duration::from_millis(1))
                    });
                    let _ = reader.set_read_timeout(wait);
                    match frames.next(&mut reader) {
                        Ok(Some((host::HELLO, json))) => {
                            served = true;
                            if let Ok(h) = serde_json::from_slice::<host::HostHello>(&json) {
                                pid.store(h.pid, std::sync::atomic::Ordering::Relaxed);
                                // Replay at the size it was drawn at.
                                term.lock()
                                    .resize(TermSize::new(h.cols as usize, h.rows as usize));
                            }
                        }
                        Ok(Some((host::OUT, bytes))) => {
                            parser.advance(&mut *term.lock(), &bytes);
                            proxy.send_event(AlacEvent::Wakeup);
                        }
                        // The agent's terminal closed: so does the tab.
                        Ok(Some((host::EXIT, _))) => {
                            proxy.send_event(AlacEvent::Exit);
                            break;
                        }
                        Ok(Some(_)) => {}
                        Ok(None) => {
                            parser.stop_sync(&mut *term.lock());
                            proxy.send_event(AlacEvent::Wakeup);
                        }
                        // Hung up on: attach again for a fresh replay. Only a host that's gone
                        // (or never served this connection) closes the tab.
                        Err(_) => {
                            let again = writer
                                .upgrade()
                                .filter(|_| served)
                                .and_then(|w| Some((w, reconnect().ok()?)));
                            let Some((w, (s, r))) = again else {
                                proxy.send_event(AlacEvent::Exit);
                                break;
                            };
                            *w.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = s;
                            reader = r;
                            frames = host::FrameReader::default();
                            parser = Parser::new();
                            served = false;
                            // The replay draws everything again, onto a clean slate (RIS).
                            parser.advance(&mut *term.lock(), b"\x1bc");
                        }
                    }
                }
            });
        }
        Self::pump_events(rx, cx);
        Self::build(term, Backend::Host { stream }, pid, cx)
    }

    /// Foreground pump: drain IO-thread events into entity updates (repaint, write-back).
    fn pump_events(
        mut rx: futures::channel::mpsc::UnboundedReceiver<AlacEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                let alive = this
                    .update(cx, |view, cx| view.on_event(ev, cx))
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    fn build(
        term: Arc<FairMutex<Term<EventProxy>>>,
        backend: Backend,
        pid: Arc<std::sync::atomic::AtomicU32>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            term,
            backend,
            title: "Local".into(),
            exited: false,
            last_size: (INIT_COLS, INIT_ROWS),
            pending_size: None,
            resized_at: None,
            cell: (8.0, 16.0),
            bounds: None,
            selecting: false,
            menu_at: None,
            link: None,
            on_disk: std::collections::HashMap::new(),
            shift: 0,
            anchor_bottom: false,
            pid,
            last_input: None,
            claude_done: false,
            taken_suggestion: None,
            held: None,
            scroll_px: 0.0,
            sb_drag: None,
            find: None,
            scoped_find: false,
            find_all_key: None,
        }
    }

    /// The shell's process id (0 until a host has reported it).
    pub fn shell_pid(&self) -> u32 {
        self.pid.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether it shows an agent host's terminal (which outlives this view) rather than a PTY
    /// of its own.
    pub fn hosted(&self) -> bool {
        #[cfg(unix)]
        {
            matches!(self.backend, Backend::Host { .. })
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// End a hosted terminal's agent for good (closing its tab). A local terminal ends when
    /// the view drops.
    pub fn kill_host(&self, id: &str) {
        #[cfg(unix)]
        if let Backend::Host { stream, .. } = &self.backend {
            use crate::agent_host as host;
            let mut s = stream
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // Over a fresh connection if this one's gone: a close that never arrives leaves
            // the agent running with no tab.
            if host::write_frame(&mut *s, host::KILL, &[]).is_err() {
                let _ = host::send(id, host::KILL, &[]);
            }
        }
        #[cfg(not(unix))]
        let _ = id;
    }

    /// Handle one event from the IO thread. Returns `false` once the pump should stop.
    fn on_event(&mut self, ev: AlacEvent, cx: &mut Context<Self>) -> bool {
        match ev {
            AlacEvent::Wakeup => {
                // Shell output may mean files changed (touch/mkdir/git …) — let the
                // app schedule a debounced git/tree refresh. Emitted per output
                // batch; the subscriber debounces, so a build's stream of wakeups
                // costs one refresh after it quiets down.
                cx.emit(TerminalEvent::Output);
                // An open find re-counts now and then as output streams in, and once more
                // after it stops.
                if let Some(f) = self.find.as_mut().filter(|f| f.open && f.regex.is_some()) {
                    let since = f.scanned.map_or(FIND_RESCAN, |t| t.elapsed());
                    if since >= FIND_RESCAN {
                        self.find_scan(Pick::Keep);
                    } else if f.rescan.is_none() {
                        f.rescan = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(FIND_RESCAN.saturating_sub(since))
                                .await;
                            let _ = this.update(cx, |this, cx| {
                                if let Some(f) = this.find.as_mut() {
                                    f.rescan = None;
                                }
                                if this.find_open() {
                                    this.find_scan(Pick::Keep);
                                    cx.notify();
                                }
                            });
                        }));
                    }
                }
                cx.notify();
            }
            AlacEvent::MouseCursorDirty => cx.notify(),
            // The emulator wants bytes written back to the PTY (query replies, etc.).
            AlacEvent::PtyWrite(text) => self.backend.write(text.into_bytes().into()),
            AlacEvent::Title(t) => {
                self.title = t;
                cx.emit(TerminalEvent::TitleChanged);
                cx.notify();
            }
            AlacEvent::ResetTitle => {
                self.title = "Local".into();
                cx.emit(TerminalEvent::TitleChanged);
                cx.notify();
            }
            AlacEvent::ClipboardStore(_, text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
            AlacEvent::ClipboardLoad(_, format) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    self.backend.write(format(&text).into_bytes().into());
                }
            }
            AlacEvent::ChildExit(_) | AlacEvent::Exit => {
                // Shell exited (e.g. `exit` / ^D) → close the tab, like hitting its ×. Kyde's
                // subscription removes it and hides the panel when it was the last tab.
                self.exited = true;
                cx.emit(TerminalEvent::CloseRequested);
                cx.notify();
                return false;
            }
            AlacEvent::Bell | AlacEvent::CursorBlinkingChange | AlacEvent::ColorRequest(..) => {}
            AlacEvent::TextAreaSizeRequest(format) => {
                let (cols, rows) = self.last_size;
                let ws = WindowSize {
                    num_lines: rows,
                    num_cols: cols,
                    cell_width: self.cell.0 as u16,
                    cell_height: self.cell.1 as u16,
                };
                self.backend.write(format(ws).into_bytes().into());
            }
        }
        true
    }

    /// The last `max_lines` non-blank lines of the live screen, as plain text (what the agent
    /// last showed — fed to the cleanup's AI check).
    pub fn tail_text(&self, max_lines: usize) -> String {
        tail_text(&*self.term.lock(), max_lines)
    }

    /// Everything it has shown — scrollback and screen — as plain text (trailing blanks
    /// trimmed), for reading in an editor.
    pub fn scrollback_text(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let (history, rows, cols) = (grid.history_size(), grid.screen_lines(), grid.columns());
        let top = -i32::try_from(history).unwrap_or(0);
        let bottom = i32::try_from(rows).unwrap_or(0);
        let mut lines: Vec<String> = (top..bottom)
            .map(|l| {
                let row = &grid[Line(l)];
                (0..cols)
                    .map(|c| row[Column(c)].c)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// The widget's focus handle (so the panel can focus the active tab).
    pub fn handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Write raw bytes to the PTY (typed text, pasted text, key escape sequences) — after
    /// any input still held back for an accepted suggestion.
    fn write<B: Into<std::borrow::Cow<'static, [u8]>>>(&mut self, bytes: B) {
        let bytes = bytes.into();
        match &mut self.held {
            Some(held) => held.extend_from_slice(&bytes),
            None => self.backend.write(bytes),
        }
    }

    /// Feed a string to the shell as if typed (used by the screenshot harness to seed a
    /// realistic session). The PTY buffers it until the shell is ready, so it's race-free.
    pub fn send_input(&self, text: &str) {
        self.backend.write(text.as_bytes().to_vec().into());
    }

    /// Hand the program in it `text` as one bracketed paste (so its line breaks don't submit
    /// early) and — when `enter` — press Enter a beat later (in the same read a TUI may take it
    /// as part of the paste), reporting `Submitted`. Control characters other than line breaks
    /// are dropped: an ESC could end the paste early.
    pub fn submit_prompt(&mut self, text: &str, enter: bool, cx: &mut Context<Self>) {
        let text: String = text
            .chars()
            .filter(|&c| c == '\n' || !c.is_control())
            .collect();
        self.scroll(Scroll::Bottom);
        self.write(format!("\x1b[200~{text}\x1b[201~").into_bytes());
        if enter {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                let _ = this.update(cx, |v, cx| {
                    v.write(b"\r".to_vec());
                    v.taken_suggestion = None;
                    cx.emit(TerminalEvent::Submitted);
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Whether Claude Code in it has finished its turn, from Kyde's hook. A new turn forgets
    /// the suggestion accepted in the last one (however its prompt was sent).
    pub fn set_claude_done(&mut self, done: bool, cx: &mut Context<Self>) {
        if !done {
            self.taken_suggestion = None;
        }
        if self.claude_done != done {
            self.claude_done = done;
            cx.notify();
        }
    }

    /// Whether Claude Code's input box is empty — a greyed suggestion or hint doesn't count —
    /// so a command sent now arrives on its own rather than added to a draft. `None` when the
    /// cursor isn't in the box: a dialog (a permission prompt, a picker) stands in for it.
    pub fn claude_box_empty(&self) -> Option<bool> {
        let term = self.term.lock();
        let grid = term.grid();
        let at = grid.cursor.point;
        if !term.mode().contains(TermMode::SHOW_CURSOR) {
            return None;
        }
        // Up from the cursor to the box's `❯ ` row, over the indented rows of a draft.
        let mut line = at.line;
        while grid[line][Column(0)].c != PROMPT_MARK {
            if grid[line][Column(0)].c != ' ' || line <= grid.topmost_line() {
                return None;
            }
            line = Line(line.0 - 1);
        }
        let cell = &grid[at.line][at.column];
        Some(
            line == at.line
                && at.column.0 == 2
                && (matches!(cell.c, ' ' | '\0' | '\u{a0}') || cell.flags.contains(Flags::DIM)),
        )
    }

    /// Claude's prompt suggestion on screen, unless it's the one already accepted for you.
    fn open_suggestion(&self, term: &Term<EventProxy>) -> Option<(String, GridPoint)> {
        if !self.claude_done {
            return None;
        }
        prompt_suggestion(term).filter(|(text, _)| self.taken_suggestion.as_ref() != Some(text))
    }

    /// The rows of Claude's input box holding a suggestion already accepted or cleared, which
    /// Claude has greyed back into the emptied box. They're drawn as the empty box they are.
    fn cleared_suggestion_rows(&self, term: &Term<EventProxy>) -> Option<RangeInclusive<Line>> {
        if !self.claude_done {
            return None;
        }
        let (text, end) = prompt_suggestion(term)?;
        (self.taken_suggestion.as_ref() == Some(&text))
            .then(|| term.grid().cursor.point.line..=end.line)
    }

    /// Backspace on Claude's prompt suggestion: clear it whole, not its last character.
    /// Nothing reaches Claude (its box is empty, the suggestion only greyed in) — the
    /// suggestion is just left out from then on, and typing replaces it as Claude does.
    fn clear_suggestion(&mut self) -> bool {
        let Some((text, _)) = self.open_suggestion(&self.term.lock()) else {
            return false;
        };
        self.taken_suggestion = Some(text);
        true
    }

    /// Before a key that edits Claude's input: accept its prompt suggestion with →, Claude's
    /// own key for that, so the key lands at the suggestion's end, where the cursor is drawn.
    /// The key waits a moment — arriving in the same read as the →, Claude applies it to the
    /// box as it was before the accept, and the suggestion is lost.
    fn accept_suggestion(&mut self, cx: &mut Context<Self>) {
        if self.held.is_some() {
            return;
        }
        let Some((text, _)) = self.open_suggestion(&self.term.lock()) else {
            return;
        };
        self.taken_suggestion = Some(text);
        self.backend.write(b"\x1b[C".to_vec().into());
        self.held = Some(Vec::new());
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(25))
                .await;
            let _ = this.update(cx, |v, _| {
                if let Some(held) = v.held.take().filter(|h| !h.is_empty()) {
                    v.backend.write(held.into());
                }
            });
        })
        .detach();
    }

    /// Relay a key's raw bytes to the PTY (typed keys from `on_key`; Enter / backspace / escape
    /// from their action handlers): jump to the live screen, accept or clear Claude's prompt
    /// suggestion first when the key acts on it, write, repaint.
    fn send_key(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.last_input = Some(std::time::Instant::now());
        self.scroll(Scroll::Bottom);
        cx.notify();
        match on_suggestion(&bytes) {
            Some(OnSuggestion::Accept) => self.accept_suggestion(cx),
            Some(OnSuggestion::Clear) if self.clear_suggestion() => return,
            _ => {}
        }
        self.write(bytes);
    }

    /// Re-size the grid + PTY when the panel geometry changes, always together. A change after
    /// a quiet spell applies at once (a sidebar toggle stays instant); one that follows within
    /// [`RESIZE_SETTLE`] — a live window drag — waits until the size holds that long. Returns
    /// whether a size is still settling, so the caller paints again to apply it.
    fn resize(&mut self, cols: u16, rows: u16, cell_w: f32, cell_h: f32, now: Instant) -> bool {
        self.cell = (cell_w, cell_h);
        if cols == 0 || rows == 0 {
            return false;
        }
        let mut term = self.term.lock();
        if (cols, rows) == self.last_size {
            self.pending_size = None;
            // The grid is checked too: an agent host's HELLO resizes it back to the host's
            // size from the reader thread, and when that lands after the first paint the grid
            // stays narrower than the PTY — the agent's lines wrap — until a resize.
            if (term.columns(), term.screen_lines()) == (cols as usize, rows as usize) {
                return false;
            }
        } else {
            let quiet = self
                .resized_at
                .is_none_or(|t| now.duration_since(t) >= RESIZE_SETTLE);
            match self.pending_size {
                None if quiet => {}
                Some((size, since))
                    if size == (cols, rows) && now.duration_since(since) >= RESIZE_SETTLE => {}
                Some((size, _)) if size == (cols, rows) => return true,
                _ => {
                    self.pending_size = Some(((cols, rows), now));
                    return true;
                }
            }
        }
        self.pending_size = None;
        self.resized_at = Some(now);
        self.last_size = (cols, rows);
        term.resize(TermSize::new(cols as usize, rows as usize));
        drop(term);
        self.backend.resize(WindowSize {
            num_lines: rows,
            num_cols: cols,
            cell_width: cell_w as u16,
            cell_height: cell_h as u16,
        });
        false
    }

    /// Translate a key event to PTY bytes. Returns whether it was handled.
    fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let key = ks.key.as_str();

        // Cmd-V paste / Cmd-C copy-selection (Ctrl-C still sends SIGINT, handled below).
        if m.platform && key == "v" {
            self.paste(cx);
            return;
        }
        if m.platform && key == "c" {
            self.copy_selection(cx);
            return;
        }
        // Any other ⌘-combo (⌘T new tab, ⌘W, …) is an app shortcut, never PTY input — let it
        // bubble to the action system instead of typing a stray character.
        if m.platform {
            return;
        }

        if let Some(bytes) = key_bytes(key, m.control, ks.key_char.as_deref()) {
            if !bytes.is_empty() {
                self.send_key(bytes, cx);
            }
        }
    }

    /// Paste clipboard text, honouring bracketed-paste mode when the program enabled it.
    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.paste_text(text, cx);
        }
    }

    /// Linux: a middle click pastes the PRIMARY selection (the last text selected with the
    /// mouse, here or in any other app), as every Linux terminal does.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn paste_primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        if let Some(text) = cx.read_from_primary().and_then(|i| i.text()) {
            self.paste_text(text, cx);
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    fn paste_primary(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Linux: a finished mouse selection also becomes the PRIMARY selection.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn selection_to_primary(&self, cx: &mut Context<Self>) {
        if let Some(text) = selected_text(&self.term.lock()) {
            if !text.is_empty() {
                cx.write_to_primary(gpui::ClipboardItem::new_string(text));
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    fn selection_to_primary(&self, _: &mut Context<Self>) {}

    /// Send pasted `text` to the shell, honouring bracketed-paste mode.
    fn paste_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.last_input = Some(std::time::Instant::now());
        self.accept_suggestion(cx);
        let text = pasteable(&text);
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        if bracketed {
            self.write(b"\x1b[200~".to_vec());
            self.write(text.into_bytes());
            self.write(b"\x1b[201~".to_vec());
        } else {
            self.write(text.replace('\n', "\r").into_bytes());
        }
        cx.notify();
    }

    /// In Claude Code: clear what it has written above its input box, scrollback included, and
    /// leave its conversation be ([`clear_above_claude_box`]). `false` when its box isn't on
    /// screen — another program, or a Claude dialog — and nothing was cleared.
    fn clear_claude_text(&mut self, cx: &mut Context<Self>) -> bool {
        if !clear_above_claude_box(&mut self.term.lock()) {
            return false;
        }
        if let Some(f) = self.find.as_mut() {
            f.cur = None;
        }
        cx.notify();
        true
    }

    /// Clear the scrollback + screen (iTerm "Clear Buffer"): drop history, scroll to the live
    /// region, and send Ctrl-L so the shell redraws a fresh prompt (keeping any typed input).
    /// Claude Code only repaints its last screenful on Ctrl-L, so there the text above its
    /// input box is cleared instead ([`Self::clear_claude_text`]).
    fn clear_screen(&mut self, cx: &mut Context<Self>) {
        if self.clear_claude_text(cx) {
            return;
        }
        {
            let mut t = self.term.lock();
            t.grid_mut().clear_history();
            t.scroll_display(Scroll::Bottom);
        }
        if let Some(f) = self.find.as_mut() {
            f.cur = None;
        }
        self.write(b"\x0c".to_vec());
        cx.notify();
    }

    /// Clear the current (unsubmitted) command-line input — the shell's "kill whole line".
    /// Sends Ctrl-E (→ end of line) then Ctrl-U (kill line) so the entire input is wiped in
    /// both zsh (Ctrl-U = kill-whole-line) and bash (Ctrl-U = kill-to-start, hence Ctrl-E
    /// first), regardless of cursor position. A no-op at an empty prompt. The shell echoes the
    /// erase, so no manual repaint of the grid is needed.
    fn clear_input(&mut self, cx: &mut Context<Self>) {
        self.write(vec![0x05, 0x15]); // Ctrl-E, Ctrl-U
        cx.notify();
    }

    /// Scroll the scrollback buffer by a number of lines (positive = up/back in history).
    fn scroll_lines(&mut self, lines: i32, cx: &mut Context<Self>) {
        if lines != 0 {
            self.scroll(Scroll::Delta(lines));
            cx.notify();
        }
    }

    /// Scroll the view. Everything that scrolls comes through here, so an open find can tell
    /// its own scrolling from output pushing lines up (see [`shifted`]).
    fn scroll(&mut self, s: Scroll) {
        let mut t = self.term.lock();
        let before = t.grid().display_offset();
        t.scroll_display(s);
        let after = t.grid().display_offset();
        drop(t);
        if let Some((_, _, off)) = self.find.as_mut().and_then(|f| f.cur.as_mut()) {
            *off += after as isize - before as isize;
        }
    }

    /// The scrollbar, when there's scrollback to scroll through and the pane has painted.
    fn scrollbar(&self) -> Option<Sb> {
        let b = self.bounds?;
        let t = self.term.lock();
        let (hist, off) = (t.grid().history_size(), t.grid().display_offset());
        drop(t);
        if hist == 0 {
            return None;
        }
        let ch = self.cell.1.max(1.0);
        let track = f32::from(b.size.height);
        let top = hist.saturating_sub(off);
        let (len, pos) =
            crate::ui::scrollbar_thumb(track, hist as f32 * ch, -(top as f32) * ch, SB_END);
        Some(Sb {
            track,
            len,
            pos,
            hist,
            top,
        })
    }

    /// Press in the scrollbar gutter at window `y`: on the thumb, grab it; elsewhere, jump
    /// the thumb's middle there first — either way it then follows the cursor.
    fn sb_press(&mut self, y: f32, cx: &mut Context<Self>) {
        let (Some(sb), Some(b)) = (self.scrollbar(), self.bounds) else {
            return;
        };
        let rel = y - f32::from(b.top());
        let on_thumb = rel >= sb.pos && rel <= sb.pos + sb.len;
        let mut start_top = sb.top as f32;
        if !on_thumb {
            let span = sb.track - sb.len - 2.0 * SB_END;
            if span > 0.0 {
                let frac = ((rel - SB_END - sb.len / 2.0) / span).clamp(0.0, 1.0);
                start_top = frac * sb.hist as f32;
                self.scroll_to_top_lines(start_top);
            }
        }
        self.sb_drag = Some(SbDrag {
            start_y: y,
            start_top,
        });
        cx.notify();
    }

    /// The thumb follows a drag to window `y`.
    fn sb_drag_to(&mut self, y: f32, cx: &mut Context<Self>) {
        let (Some(d), Some(sb)) = (self.sb_drag, self.scrollbar()) else {
            return;
        };
        let span = sb.track - sb.len - 2.0 * SB_END;
        if span <= 0.0 {
            return;
        }
        self.scroll_to_top_lines(d.start_top + (y - d.start_y) * sb.hist as f32 / span);
        cx.notify();
    }

    /// Scroll so `top` lines of scrollback sit above the view.
    fn scroll_to_top_lines(&mut self, top: f32) {
        let t = self.term.lock();
        let (hist, off) = (t.grid().history_size(), t.grid().display_offset());
        drop(t);
        let top = (top.round().max(0.0) as usize).min(hist);
        let delta = (hist - top) as i32 - off as i32;
        if delta != 0 {
            self.scroll(Scroll::Delta(delta));
        }
    }

    /// Whether the find bar is open.
    fn find_open(&self) -> bool {
        self.find.as_ref().is_some_and(|f| f.open)
    }

    /// Open the find bar with its query selected, so typing replaces it — a scoped one on
    /// `scope` (⌘F this tab, ⌘⇧F every worktree), in just your messages to begin with.
    fn open_find(&mut self, scope: FindScope, window: &mut Window, cx: &mut Context<Self>) {
        let scoped = self.scoped_find;
        let f = self.find_state(cx);
        if !f.open {
            f.replies = false;
        }
        f.open = true;
        if scoped && f.scope != scope {
            f.scope = scope;
            f.elsewhere = None;
        }
        let query = f.query.clone();
        query.update(cx, |e, cx| {
            let n = e.text().len();
            e.select_range(0..n, cx);
        });
        window.focus(&query.read(cx).focus_handle);
        if let Some(m) = self.find_scan(Pick::Fresh) {
            self.reveal(&m);
        }
        self.find_changed(cx);
        cx.notify();
    }

    /// The find state, built the first time it's needed.
    fn find_state(&mut self, cx: &mut Context<Self>) -> &mut TermFind {
        self.find.get_or_insert_with(|| {
            let query = cx.new(|cx| {
                let mut e = CodeEditor::single_line(cx, "Find");
                // Enter / ⇧Enter / Escape: the find bar's keys, ahead of the terminal's.
                e.ctx_override = Some("FindBar");
                e
            });
            let sub = cx.subscribe(&query, |this, _q, ev: &EditorEvent, cx| {
                if matches!(ev, EditorEvent::Changed) {
                    this.find_query_changed(cx);
                }
            });
            TermFind {
                open: false,
                query,
                _query_sub: sub,
                text: String::new(),
                regex: None,
                scope: FindScope::default(),
                replies: false,
                mine: false,
                elsewhere: None,
                claim_focus: false,
                cur: None,
                count: 0,
                index: 0,
                scanned: None,
                rescan: None,
            }
        })
    }

    /// Close the find bar and hand the keyboard back to the shell.
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_find(cx);
        window.focus(&self.focus);
    }

    /// Close the find bar (a scoped find moved on to another tab).
    pub fn end_find(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.find.as_mut() {
            f.open = false;
            f.cur = None;
            f.claim_focus = false;
        }
        cx.notify();
    }

    /// The query was edited: search for it afresh.
    fn find_query_changed(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.find.as_mut() else {
            return;
        };
        let q = f.query.read(cx).text().to_string();
        // Already searched for (a find carried in from another tab sets the box itself).
        if q == f.text {
            return;
        }
        f.regex = (!q.is_empty())
            .then(|| RegexSearch::new(&literal_regex(&q)).ok())
            .flatten();
        f.text = q;
        f.cur = None;
        f.elsewhere = None;
        if let Some(m) = self.find_scan(Pick::Fresh) {
            self.reveal(&m);
        }
        self.find_changed(cx);
        cx.notify();
    }

    /// A find that reaches other tabs changed query or scope: Kyde counts them again.
    fn find_changed(&self, cx: &mut Context<Self>) {
        if self.find_reaches_out() {
            cx.emit(TerminalEvent::FindChanged);
        }
    }

    /// The find searches other tabs too (a scoped find wider than this tab).
    fn find_reaches_out(&self) -> bool {
        self.scoped_find
            && self
                .find
                .as_ref()
                .is_some_and(|f| f.scope != FindScope::Tab)
    }

    /// Search only this tab, its worktree's or every worktree's (the bar's scope pills).
    fn set_find_scope(&mut self, scope: FindScope, cx: &mut Context<Self>) {
        if let Some(f) = self.find.as_mut().filter(|f| f.scope != scope) {
            f.scope = scope;
            self.find_refilter(cx);
        }
    }

    /// Search the replies too, or just your messages (the bar's "Replies" tick).
    fn toggle_find_replies(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.find.as_mut() {
            f.replies = !f.replies;
            self.find_refilter(cx);
        }
    }

    /// What the find takes in changed, its query didn't: stay on the current match if it still
    /// counts, else land afresh.
    fn find_refilter(&mut self, cx: &mut Context<Self>) {
        self.find_scan(Pick::Keep);
        let lost = self.find.as_mut().is_some_and(|f| {
            f.elsewhere = None;
            f.cur.is_none()
        });
        if let Some(m) = lost.then(|| self.find_scan(Pick::Fresh)).flatten() {
            self.reveal(&m);
        }
        self.find_changed(cx);
        cx.notify();
    }

    /// Step to the next match up or down the buffer and bring it into view. Past the first /
    /// last match a scoped find goes on into the next tab that has one (Kyde picks it) —
    /// unless none has, when it wraps around here.
    fn find_step(&mut self, pick: Pick, cx: &mut Context<Self>) {
        let hand_on = self.find_reaches_out()
            && self
                .find
                .as_ref()
                .is_some_and(|f| f.elsewhere != Some((0, 0)));
        match self.find_scan_to(pick, !hand_on) {
            Ok(Some(m)) => self.reveal(&m),
            Ok(None) => {}
            Err(AtEdge) => cx.emit(TerminalEvent::FindOut {
                older: matches!(pick, Pick::Older),
            }),
        }
        cx.notify();
    }

    /// No other tab had a match for a scoped find stepping past this tab's first / last:
    /// wrap around here after all.
    pub fn find_wrap(&mut self, older: bool, cx: &mut Context<Self>) {
        if let Some(f) = self.find.as_mut() {
            f.elsewhere = Some((0, 0));
        }
        self.find_step(if older { Pick::Older } else { Pick::Newer }, cx);
    }

    /// A scoped find stepping on from another tab: search for `query` on `scope` here, and
    /// land on the newest match (stepping `older`, up from the tab below) or the oldest.
    /// `false` (nothing changed) when this tab has no match.
    pub fn find_land(
        &mut self,
        query: &FindQuery,
        scope: FindScope,
        older: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Ok(mut regex) = RegexSearch::new(&literal_regex(&query.text)) else {
            return false;
        };
        if scan_all(&self.term.lock(), &mut regex, query.mine).is_empty() {
            return false;
        }
        let text = query.text.clone();
        let f = self.find_state(cx);
        let input = f.query.clone();
        (f.open, f.claim_focus, f.scope, f.elsewhere, f.cur) = (true, true, scope, None, None);
        f.replies = !query.mine;
        f.text.clone_from(&text);
        f.regex = Some(regex);
        input.update(cx, |e, cx| {
            let n = text.len();
            if e.text() != text {
                e.set_content(text, crate::Lang::PlainText, cx);
            }
            e.select_range(0..n, cx);
        });
        let pick = if older { Pick::Newest } else { Pick::Oldest };
        if let Some(m) = self.find_scan(pick) {
            self.reveal(&m);
        }
        self.find_changed(cx);
        cx.notify();
        true
    }

    /// An open scoped find's query and scope (`None` when closed or empty).
    pub fn find_query(&self) -> Option<(FindQuery, FindScope)> {
        self.find
            .as_ref()
            .filter(|f| f.open && self.scoped_find && f.regex.is_some())
            .map(|f| {
                let (text, mine) = (f.text.clone(), f.mine);
                (FindQuery { text, mine }, f.scope)
            })
    }

    /// Kyde counted the scope's other tabs: `before` / `after` this one, in its order.
    pub fn set_find_elsewhere(&mut self, before: usize, after: usize, cx: &mut Context<Self>) {
        if let Some(f) = self.find.as_mut() {
            f.elsewhere = Some((before, after));
            cx.notify();
        }
    }

    /// What to focus as this tab is shown: the find's query box when a find just stepped in
    /// from another tab, else the terminal.
    pub fn focus_target(&mut self, cx: &App) -> FocusHandle {
        match self.find.as_mut().filter(|f| f.open && f.claim_focus) {
            Some(f) => {
                f.claim_focus = false;
                f.query.read(cx).focus_handle.clone()
            }
            None => self.focus.clone(),
        }
    }

    /// Its buffer, to count a scoped find's matches in off the UI thread.
    pub fn searcher(&self) -> Searcher {
        Searcher(self.term.clone())
    }

    /// Print `text` straight into the grid, as if the program in it had.
    #[cfg(test)]
    pub(crate) fn feed(&self, text: &str) {
        let mut parser: alacritty_terminal::vte::ansi::Processor =
            alacritty_terminal::vte::ansi::Processor::new();
        parser.advance(&mut *self.term.lock(), text.as_bytes());
    }

    /// Search the whole buffer for the query and land on the match `pick` says — returned,
    /// for scrolling to (`None` with no match, or for a [`Pick::Keep`] re-count).
    fn find_scan(&mut self, pick: Pick) -> Option<Match> {
        self.find_scan_to(pick, true).ok().flatten()
    }

    /// [`Self::find_scan`]; a step past the first / last match wraps around with `wrap`, else
    /// it's an [`AtEdge`] (nothing changed).
    fn find_scan_to(&mut self, pick: Pick, wrap: bool) -> Result<Option<Match>, AtEdge> {
        let Some(f) = self.find.as_mut() else {
            return Ok(None);
        };
        f.scanned = Some(Instant::now());
        let term = self.term.lock();
        f.mine = self.scoped_find && f.keeps_to_yours(&term);
        let Some(regex) = f.regex.as_mut() else {
            (f.cur, f.count, f.index) = (None, 0, 0);
            return Ok(None);
        };
        let all = scan_all(&term, regex, f.mine);
        let grid = term.grid();
        let (hist, off) = (grid.history_size(), grid.display_offset());
        let now = f.cur.as_ref().and_then(|c| shifted(&term, c));
        let bottom = Line(term.screen_lines() as i32 - 1 - off as i32);
        drop(term);
        let n = all.len();
        let last = n.checked_sub(1);
        let stepping = matches!(pick, Pick::Older | Pick::Newer);
        let i = match (pick, &now) {
            _ if n == 0 => None,
            (Pick::Keep, Some(c)) => all.iter().position(|m| m == c),
            (Pick::Keep, None) => None,
            (Pick::Fresh, _) => all.iter().rposition(|m| m.start().line <= bottom).or(last),
            (Pick::Older, Some(c)) => all.iter().rposition(|m| m.start() < c.start()),
            (Pick::Newer, Some(c)) => all.iter().position(|m| m.start() > c.start()),
            (Pick::Older | Pick::Newer, None) | (Pick::Newest, _) => last,
            (Pick::Oldest, _) => Some(0),
        };
        // Stepped off the end: wrap around to the other end, or tell the caller.
        let i = match i {
            None if stepping && !wrap => return Err(AtEdge),
            None if stepping && n > 0 => Some(if matches!(pick, Pick::Older) {
                n - 1
            } else {
                0
            }),
            i => i,
        };
        f.count = n;
        f.index = i.map_or(0, |i| n - i);
        let m = i.map(|i| all[i].clone());
        // A re-count that can't find the current match any more (cleared, scrolled off the
        // top, or lost track of once the scrollback is full) drops it.
        f.cur = m.clone().map(|m| (m, hist, off as isize));
        Ok(m.filter(|_| !matches!(pick, Pick::Keep)))
    }

    /// Scroll `m` to the middle of the view, unless it's already all on screen.
    fn reveal(&mut self, m: &Match) {
        let t = self.term.lock();
        let rows = t.screen_lines() as i32;
        let (hist, off) = (
            t.grid().history_size() as i32,
            t.grid().display_offset() as i32,
        );
        drop(t);
        let (first, last) = (m.start().line.0, m.end().line.0);
        if first >= -off && last < rows - off {
            return;
        }
        let target = (rows / 2 - first).clamp(0, hist);
        self.scroll(Scroll::Delta(target - off));
    }

    /// The open find's matches on screen, and its current match if it's one of them.
    fn visible_matches(&mut self) -> (Vec<Match>, Option<Match>) {
        let Some(f) = self.find.as_mut().filter(|f| f.open) else {
            return (Vec::new(), None);
        };
        let Some(regex) = f.regex.as_mut() else {
            return (Vec::new(), None);
        };
        let term = self.term.lock();
        let off = term.grid().display_offset() as i32;
        let top = GridPoint::new(Line(-off), Column(0));
        let bottom = GridPoint::new(
            Line(term.screen_lines() as i32 - 1 - off),
            term.last_column(),
        );
        let on_screen = scan(&term, regex, top, bottom, f.mine);
        // Only outlined where a match still is: with the scrollback full, output scrolls the
        // text without moving any count `shifted` can follow.
        let cur = f
            .cur
            .as_ref()
            .and_then(|c| shifted(&term, c))
            .filter(|c| on_screen.contains(c));
        (on_screen, cur)
    }

    /// Bring the prompt you sent before (`older`) or after the one at the top of the view to
    /// the top (⌘↑ / ⌘↓). Past the newest, back to the live screen.
    fn jump_prompt(&mut self, older: bool, cx: &mut Context<Self>) {
        let t = self.term.lock();
        let (hist, off) = (
            i32::try_from(t.grid().history_size()).unwrap_or(0),
            i32::try_from(t.grid().display_offset()).unwrap_or(0),
        );
        let prompts = prompt_lines(&t);
        drop(t);
        // The view can't scroll past the live screen: a prompt already on it is as far down
        // as a jump gets.
        match prompt_jump(&prompts, -off, older).map(|top| (-top).clamp(0, hist)) {
            Some(want) if want != off => self.scroll(Scroll::Delta(want - off)),
            Some(_) | None if !older => self.scroll(Scroll::Bottom),
            _ => {}
        }
        cx.notify();
    }

    /// The prompt ⌘↑ would land on, for the pill that jumps to it: its text. So each click
    /// steps one prompt further back. On the live screen only once your newest prompt has
    /// scrolled off (while it's on screen, the turn you're reading is right there); at the
    /// top of the scrollback, none.
    fn prompt_above(&self) -> Option<String> {
        let t = self.term.lock();
        let (hist, off) = (
            i32::try_from(t.grid().history_size()).unwrap_or(0),
            i32::try_from(t.grid().display_offset()).unwrap_or(0),
        );
        if off >= hist {
            return None;
        }
        let to = prompt_before(&t, Line(-off))?;
        (off > 0 || last_prompt(&t) == Some(to)).then(|| prompt_text(&t, to))
    }

    /// Map a window-space cursor position to a grid point + which half of the cell it's in.
    /// Accounts for the current scrollback offset so a selection in history stays anchored.
    fn point_at(&self, pos: gpui::Point<Pixels>) -> Option<(GridPoint, Side)> {
        let b = self.bounds?;
        let (cw, ch) = self.cell;
        if cw <= 0.0 || ch <= 0.0 {
            return None;
        }
        let lx = f32::from(pos.x - b.left());
        let ly = f32::from(pos.y - b.top());
        let t = self.term.lock();
        let cols = t.columns() as i32;
        let off = t.grid().display_offset() as i32;
        drop(t);
        let col_f = (lx / cw).floor();
        let row = ((ly / ch).floor() as i32 - i32::from(self.shift)).max(0);
        let col = (col_f as i32).clamp(0, (cols - 1).max(0)) as usize;
        let side = if lx - col_f * cw < cw / 2.0 {
            Side::Left
        } else {
            Side::Right
        };
        Some((GridPoint::new(Line(row - off), Column(col)), side))
    }

    /// Begin a text selection (Simple drag / Semantic double-click / Lines triple-click).
    fn start_selection(
        &mut self,
        pos: gpui::Point<Pixels>,
        ty: SelectionType,
        cx: &mut Context<Self>,
    ) {
        if let Some((p, side)) = self.point_at(pos) {
            self.term.lock().selection = Some(Selection::new(ty, p, side));
            self.selecting = true;
            cx.notify();
        }
    }

    /// Extend the in-progress selection to the current cursor position.
    fn update_selection(&mut self, pos: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        if let Some((p, side)) = self.point_at(pos) {
            let mut t = self.term.lock();
            if let Some(sel) = t.selection.as_mut() {
                sel.update(p, side);
                drop(t);
                cx.notify();
            }
        }
    }

    /// Copy the current selection to the clipboard (Cmd-C). No-op with no selection.
    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = selected_text(&self.term.lock()) {
            if !text.is_empty() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        }
    }

    /// The link at a window-space position — an OSC-8 hyperlink if the cell carries one,
    /// else a URL or file path scanned out of the grid, followed onto the rows above and
    /// below it wrapped onto. `None` off the drawn rows.
    fn link_at(&self, pos: gpui::Point<Pixels>) -> Option<Link> {
        if !self.bounds?.contains(&pos) {
            return None;
        }
        let (p, _) = self.point_at(pos)?;
        let t = self.term.lock();
        let grid = t.grid();
        let off = i32::try_from(grid.display_offset()).unwrap_or(0);
        if p.line.0 + off >= i32::try_from(t.screen_lines()).unwrap_or(0) {
            return None;
        }
        let (cols, at) = (t.columns(), p.column.0);
        let last = cols.saturating_sub(1);
        let top = Line((p.line.0 - LINK_REACH).max(t.topmost_line().0));
        let bottom = Line((p.line.0 + LINK_REACH).min(t.bottommost_line().0));
        let cell = |l: Line, c: usize| &grid[l][Column(c)];
        if let Some(h) = cell(p.line, at).hyperlink() {
            // The hyperlink's run of cells — on into the rows before and after where it
            // carries on over the row's edge.
            let same = |l: Line, c: usize| cell(l, c).hyperlink().as_ref() == Some(&h);
            let mut first = p.line;
            while first > top && same(first, 0) && same(Line(first.0 - 1), last) {
                first = Line(first.0 - 1);
            }
            let mut end = p.line;
            while end < bottom && same(end, last) && same(Line(end.0 + 1), 0) {
                end = Line(end.0 + 1);
            }
            let run = |l: Line, a: usize| {
                let start = (0..a).rev().take_while(|&c| same(l, c)).last().unwrap_or(a);
                (l, start..(a..cols).take_while(|&c| same(l, c)).count() + a)
            };
            return Some(Link {
                rows: (first.0..=end.0)
                    .map(|l| match l.cmp(&p.line.0) {
                        std::cmp::Ordering::Less => run(Line(l), last),
                        std::cmp::Ordering::Equal => run(Line(l), at),
                        std::cmp::Ordering::Greater => run(Line(l), 0),
                    })
                    .collect(),
                target: Target::from_uri(h.uri())?,
            });
        }
        let rows: Vec<(Vec<char>, bool)> = (top.0..=bottom.0)
            .map(|l| {
                let l = Line(l);
                let chars = (0..cols).map(|c| cell(l, c).c).collect();
                (chars, cell(l, last).flags.contains(Flags::WRAPLINE))
            })
            .collect();
        let scan: Vec<(&[char], bool)> = rows.iter().map(|(c, w)| (c.as_slice(), *w)).collect();
        let row = usize::try_from(p.line.0 - top.0).ok()?;
        let (pieces, target) = link_in(&scan, row, at, &mut |path| self.was_on_disk(path))?;
        Some(Link {
            rows: pieces
                .into_iter()
                .map(|(r, c)| (Line(top.0 + i32::try_from(r).unwrap_or(0)), c))
                .collect(),
            target,
        })
    }

    /// Whether `path` was on disk when last looked up (`false` until it has been).
    fn was_on_disk(&self, path: &str) -> bool {
        self.on_disk.get(path).is_some_and(|(found, _)| *found)
    }

    /// Whether `path` needs looking up: never was, or not since [`ON_DISK_FRESH`] ago.
    fn stale_on_disk(&self, path: &str, now: Instant) -> bool {
        self.on_disk
            .get(path)
            .is_none_or(|(_, at)| now.duration_since(*at) >= ON_DISK_FRESH)
    }

    /// Look `paths` up on disk, off the UI thread, and repaint if any came or went. Until
    /// the answer is in each keeps the one it had, so a link doesn't flicker as it's checked.
    fn look_up(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let now = Instant::now();
        if self.on_disk.len() > ON_DISK_MAX {
            self.on_disk
                .retain(|_, (_, at)| now.duration_since(*at) < ON_DISK_FRESH);
        }
        for path in &paths {
            let found = self.was_on_disk(path);
            self.on_disk.insert(path.clone(), (found, now));
        }
        let found = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .map(|path| {
                    let found = path_on_disk(&path);
                    (path, found)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                let mut changed = false;
                for (path, found) in found {
                    if let Some(known) = this.on_disk.get_mut(&path) {
                        changed |= known.0 != found;
                        known.0 = found;
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Follow the link under the mouse while ⌘ is `held`, repainting only when it changes.
    fn hover_link(&mut self, pos: gpui::Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        let link = if held { self.link_at(pos) } else { None };
        if link != self.link {
            self.link = link;
            cx.notify();
        }
    }
}

/// How many rows above and below the one under the mouse a wrapped link is followed onto.
const LINK_REACH: i32 = 48;

/// How many rows under its own a link broken short of the grid's edge is followed onto.
const BROKEN_ROWS: usize = 3;

/// How long a disk lookup for such a link stands before it's made again (while it's drawn).
const ON_DISK_FRESH: Duration = Duration::from_secs(5);

/// Lookups kept before the ones gone stale are dropped.
const ON_DISK_MAX: usize = 2048;

/// Whether the file a link's text names is on disk. Blocking IO — run it off the UI thread.
fn path_on_disk(text: &str) -> bool {
    matches!(Target::parse(text), Target::File { path, .. } if path.exists())
}

/// A run of grid rows as the link scan sees them: each row's chars, and whether the
/// terminal wrapped it onto the next (alacritty's `WRAPLINE` on its last cell).
type ScanRows<'a> = [(&'a [char], bool)];

/// One link in a [`ScanRows`]: the chars it covers on each row it's on, top to bottom.
type Pieces = Vec<(usize, std::ops::Range<usize>)>;

/// One row's part of rows joined into a line: where it starts in the line, which row it is,
/// and the columns of it taken.
type Part = (usize, usize, std::ops::Range<usize>);

/// The link covering char `col` of row `at` in `rows` — the columns it covers on each row,
/// and where it goes. `on_disk` as for [`row_links`].
fn link_in(
    rows: &ScanRows,
    at: usize,
    col: usize,
    on_disk: &mut dyn FnMut(&str) -> bool,
) -> Option<(Pieces, Target)> {
    let pieces = row_links(rows, on_disk)
        .into_iter()
        .find(|p| p.iter().any(|(r, c)| *r == at && c.contains(&col)))?;
    let text: String = pieces
        .iter()
        .flat_map(|(r, c)| &rows[*r].0[c.clone()])
        .collect();
    Some((pieces, Target::parse(&text)))
}

/// Every link in `rows` (see [`link_spans`]). One that goes on over a row's edge is taken
/// whole: where the terminal wrapped it, and where an app broke it onto the next row with a
/// newline of its own (Claude Code's sign-in URL) — see [`run_on`], and [`broken_short`] for
/// a file path broken short of the edge, which is taken whole when `on_disk` says the path
/// it then spells is there. A path with spaces in its name is taken whole the same way
/// ([`spaced`]).
fn row_links(rows: &ScanRows, on_disk: &mut dyn FnMut(&str) -> bool) -> Vec<Pieces> {
    let mut out = Vec::new();
    // The rows joined into one line, and each one's part of it.
    let mut line: Vec<char> = Vec::new();
    let mut parts: Vec<Part> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        line.clear();
        parts.clear();
        line.extend_from_slice(rows[i].0);
        parts.push((0, i, 0..rows[i].0.len()));
        let mut r = i;
        // The column the link the line ends in begins at: found once, then carried on down
        // the rows an app broke it onto, not looked for again at each.
        let mut begins = None;
        while let Some(&(next, _)) = rows.get(r + 1) {
            let cols = if rows[r].1 {
                begins = None;
                Some(0..next.len())
            } else if line.last().is_some_and(|&c| url_char(c)) {
                begins = begins.or_else(|| link_start(&line).and_then(|at| column_of(at, &parts)));
                begins.and_then(|col| run_on(col, next))
            } else {
                None
            };
            if let Some(cols) = cols {
                parts.push((line.len(), r + 1, cols.clone()));
                line.extend_from_slice(&next[cols]);
                r += 1;
                continue;
            }
            let Some((end, more)) = broken_short(&line, &parts, &rows[r + 1..], on_disk) else {
                break;
            };
            // The blank after the path goes, so it reads on into the rows under it.
            line.truncate(end);
            if let Some((at, _, cols)) = parts.last_mut() {
                cols.end = cols.start + end - *at;
            }
            for cols in more {
                r += 1;
                parts.push((line.len(), r, cols.clone()));
                line.extend_from_slice(&rows[r].0[cols]);
            }
            begins = None;
        }
        // Every link has a `/` in it; most lines have none, and skip the scan.
        if line.contains(&'/') {
            for span in link_spans(&line) {
                let span = spaced(&line, span, on_disk);
                out.push(
                    parts
                        .iter()
                        .filter_map(|(at, row, cols)| {
                            let (a, b) = (span.start.max(*at), span.end.min(at + cols.len()));
                            (a < b).then(|| (*row, cols.start + a - at..cols.start + b - at))
                        })
                        .collect(),
                );
            }
        }
        i = r + 1;
    }
    out
}

/// Where in `line` the link it ends in begins, or `None` when its last word isn't a link.
fn link_start(line: &[char]) -> Option<usize> {
    let word = line
        .iter()
        .rposition(|c| c.is_whitespace())
        .map_or(0, |p| p + 1);
    Some(word + link_spans(&line[word..]).next()?.start)
}

/// The column (in its row) of char `at` of `line` — `line` being rows joined, as `parts`
/// places them.
fn column_of(at: usize, parts: &[Part]) -> Option<usize> {
    let (from, _, cols) = parts.iter().rfind(|(from, ..)| *from <= at)?;
    Some(cols.start + at - from)
}

/// A file path `line` ends in that an app broke onto the rows `below` short of the grid's
/// edge: where `line` ends without the blank after it, and the columns of each row below
/// that carry the path on. Claude Code breaks a long path at the width the pane has as it
/// prints, and what's printed stays that wide when the pane grows — so nothing on the grid
/// tells such a path from one with a word under it. The disk does: the rows are taken when
/// the path they then spell is `on_disk` — the most rows that do, up to [`BROKEN_ROWS`].
/// Each begins no further in than the path did, and holds only more of it — but the last,
/// which may go on with other text (taken too, so the links in it are still found).
fn broken_short(
    line: &[char],
    parts: &[Part],
    below: &ScanRows,
    on_disk: &mut dyn FnMut(&str) -> bool,
) -> Option<(usize, Vec<std::ops::Range<usize>>)> {
    let end = line.iter().rposition(|c| !c.is_whitespace())? + 1;
    // The row right over `below` is the one the path ends on.
    if parts.last().is_none_or(|(at, ..)| *at >= end) {
        return None;
    }
    let start = link_start(&line[..end])?;
    if !matches!(line[start], '/' | '~') {
        return None;
    }
    let begins = column_of(start, parts)?;
    let mut path = line[start..end].to_vec();
    let mut words = Vec::new();
    let mut taken = 0;
    for &(row, wrapped) in below.iter().take(BROKEN_ROWS) {
        let Some(indent) = row.iter().position(|c| !c.is_whitespace()) else {
            break;
        };
        if indent > begins {
            break;
        }
        let word = indent
            + row[indent..]
                .iter()
                .take_while(|c| !c.is_whitespace())
                .count();
        path.extend_from_slice(&row[indent..word]);
        words.push(indent..word);
        // As the scan will read it: without the punctuation around it.
        let text: Option<String> = link_spans(&path).next().map(|s| path[s].iter().collect());
        if text.is_some_and(|t| on_disk(&t)) {
            taken = words.len();
        }
        if wrapped || row[word..].iter().any(|c| !c.is_whitespace()) {
            break;
        }
    }
    words.truncate(taken);
    let last = words.last_mut()?;
    last.end = below[taken - 1].0.len();
    Some((end, words))
}

/// The columns of `next` that carry on a link that ran to the last column of the row above,
/// where an app broke it with a newline rather than letting the terminal wrap it: `next`
/// holds nothing but more of it, set in no further than column `begins`, where the link
/// began — so a line of prose under a URL that happened to reach the edge isn't taken in.
/// From its first char on, so the link reads on without the indent.
fn run_on(begins: usize, next: &[char]) -> Option<std::ops::Range<usize>> {
    let indent = next.iter().position(|c| !c.is_whitespace())?;
    let end = indent + next[indent..].iter().take_while(|&&c| url_char(c)).count();
    (end > indent && indent <= begins && next[end..].iter().all(|c| c.is_whitespace()))
        .then_some(indent..next.len())
}

/// Most words a file path is followed on through the spaces in its name ([`spaced`]).
const SPACED_WORDS: usize = 6;

/// The file path `span` of `line` begins, followed on through the spaces in its name
/// (`/Applications/Adobe Creative Cloud/…`). The scan ends a path at a blank, as it must for
/// every path with a word after it — only the disk tells the two apart. So it's taken on a
/// word at a time (up to [`SPACED_WORDS`]) to the longest text `on_disk` says is there, and
/// only while the path as it stands isn't: a path with prose after it costs one lookup. A
/// URL, or a path cut short by punctuation, is left as it is.
fn spaced(
    line: &[char],
    span: std::ops::Range<usize>,
    on_disk: &mut dyn FnMut(&str) -> bool,
) -> std::ops::Range<usize> {
    if !matches!(line.get(span.start), Some('/' | '~')) || line.get(span.end) != Some(&' ') {
        return span;
    }
    let text = |end: usize| -> String { line[span.start..end].iter().collect() };
    if on_disk(&text(span.end)) {
        return span;
    }
    let (mut best, mut at) = (span.end, span.end);
    for _ in 0..SPACED_WORDS {
        // One blank between words, as a name has them.
        if line.get(at) != Some(&' ') || line.get(at + 1).is_none_or(|c| c.is_whitespace()) {
            break;
        }
        let word = at
            + 1
            + line[at + 1..]
                .iter()
                .take_while(|c| !c.is_whitespace())
                .count();
        // As the scan reads a path's end: without the punctuation after it.
        let mut end = word;
        while end > at + 1 && trails(line[end - 1]) {
            end -= 1;
        }
        if end > at + 1 && on_disk(&text(end)) {
            best = end;
        }
        at = word;
    }
    span.start..best
}

/// Punctuation after a link that isn't part of it: `see (https://x.com).`
fn trails(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ':' | ';' | ')' | ']' | '}' | '"' | '\'' | '>' | '`'
    )
}

/// A char a URL or path holds as is — what one broken onto the next row goes on with.
fn url_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c)
}

/// Every link token in `chars`, as char ranges: http(s) URLs, and absolute (or `~/`) file
/// paths with at least two parts, so `/compact` isn't one — `:line[:col]` included. Pure
/// text, no disk: it runs on every drawn row each frame. Wrapping punctuation is trimmed, so
/// `see (https://x.com).` captures neither bracket nor the period, and `Read(/a/b.rs)` the
/// path alone.
fn link_spans(chars: &[char]) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < chars.len() {
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            let mut start = i;
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
            let mut end = i;
            while start < end && matches!(chars[start], '(' | '[' | '<' | '"' | '\'' | '`') {
                start += 1;
            }
            while end > start && trails(chars[end - 1]) {
                end -= 1;
            }
            let token = &chars[start..end];
            if token.starts_with(&['h', 't', 't', 'p', ':', '/', '/'])
                || token.starts_with(&['h', 't', 't', 'p', 's', ':', '/', '/'])
            {
                return Some(start..end);
            }
            // A path starts the token, or follows a bracket or quote inside it.
            let path_at = (start..end).find(|&s| {
                let lead = s == start || matches!(chars[s - 1], '(' | '[' | '<' | '"' | '\'' | '=');
                let p = &chars[s..end];
                lead && match p {
                    ['/', c, rest @ ..] => *c != '/' && rest.contains(&'/'),
                    ['~', '/', _, ..] => true,
                    _ => false,
                }
            });
            if let Some(s) = path_at {
                return Some(s..end);
            }
        }
        None
    })
}

/// `query` as a regex that matches it literally.
fn literal_regex(query: &str) -> String {
    let mut out = String::with_capacity(query.len() * 2);
    for c in query.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Every match of `regex` in `term` — scrollback and screen — top to bottom; with `mine`, only
/// those in the messages you sent.
fn scan_all<T>(term: &Term<T>, regex: &mut RegexSearch, mine: bool) -> Vec<Match> {
    let start = GridPoint::new(term.topmost_line(), Column(0));
    let end = GridPoint::new(term.bottommost_line(), term.last_column());
    scan(term, regex, start, end, mine)
}

/// [`scan_all`] of just `start` to `end`.
fn scan<T>(
    term: &Term<T>,
    regex: &mut RegexSearch,
    start: GridPoint,
    end: GridPoint,
    mine: bool,
) -> Vec<Match> {
    let mut found: Vec<Match> = RegexIter::new(start, end, Direction::Right, term, regex).collect();
    if mine && !found.is_empty() {
        let rows = usize::try_from(end.line.0 - start.line.0 + 1).unwrap_or(0);
        let yours = prompt_rows(term, start.line, rows);
        found.retain(|m| {
            usize::try_from(m.start().line.0 - start.line.0)
                .ok()
                .and_then(|r| yours.get(r))
                .is_some_and(Option::is_some)
        });
    }
    found
}

/// Where a find's current match `(m, history size, scroll offset)` is now. Output pushes
/// lines up: by as many as the scrollback grew, or — once it's full and stops growing — as
/// many as a scrolled-back view moved to stay on them (our own scrolling is already taken
/// out of the offset). `None` once it's gone off the top or the scrollback shrank (cleared).
fn shifted<T>(term: &Term<T>, (m, hist, off): &(Match, usize, isize)) -> Option<Match> {
    let grid = term.grid();
    let grew = grid.history_size() as isize - *hist as isize;
    if grew < 0 {
        return None;
    }
    let moved = grid.display_offset() as isize - off;
    let up = i32::try_from(grew.max(moved)).ok()?;
    let lift = |p: &GridPoint| GridPoint::new(Line(p.line.0 - up), p.column);
    let (a, b) = (lift(m.start()), lift(m.end()));
    (a.line >= term.topmost_line() && b.line <= term.bottommost_line()).then_some(a..=b)
}

/// Claude Code's prompt marker: on its input box, and on each prompt you sent where it echoes
/// it into the conversation.
const PROMPT_MARK: char = '❯';

/// How far above the view a prompt that runs onto it is looked for.
const PROMPT_LOOKBACK: i32 = 1_000;

/// The tint of `line` when it's Claude Code's echo of a prompt you sent: "❯ " and the text,
/// on a background of its own. Its input box's "❯" is followed by a no-break space and isn't
/// tinted, and neither is a shell prompt's.
fn prompt_tint<T>(term: &Term<T>, line: Line) -> Option<AnsiColor> {
    if term.columns() < 2 {
        return None;
    }
    let row = &term.grid()[line];
    let first = &row[Column(0)];
    (first.c == PROMPT_MARK
        && row[Column(1)].c == ' '
        && first.bg != AnsiColor::Named(NamedColor::Background))
    .then_some(first.bg)
}

/// The tint of `line` when it opens on a tinted blank — how a prompt's wrapped (or further)
/// lines continue, indented under its text on its tint.
fn tinted_blank<T>(term: &Term<T>, line: Line) -> Option<AnsiColor> {
    let first = &term.grid()[line][Column(0)];
    (first.c == ' ' && first.bg != AnsiColor::Named(NamedColor::Background)).then_some(first.bg)
}

/// For each of the `rows` rows from `top`, the tint of the prompt it's part of, if any.
fn prompt_rows<T>(term: &Term<T>, top: Line, rows: usize) -> Vec<Option<AnsiColor>> {
    let end = Line((top.0 + i32::try_from(rows).unwrap_or(0) - 1).min(term.bottommost_line().0));
    // A prompt already under way at the top of the view: start from its first row.
    let mut line = top;
    let floor = Line((top.0 - PROMPT_LOOKBACK).max(term.topmost_line().0));
    while line > floor && tinted_blank(term, line).is_some() {
        line = Line(line.0 - 1);
    }
    let mut tint = None;
    let mut out = Vec::with_capacity(rows);
    while line <= end {
        tint = prompt_tint(term, line)
            .or_else(|| tint.filter(|&t| tinted_blank(term, line) == Some(t)));
        if line >= top {
            out.push(tint);
        }
        line = Line(line.0 + 1);
    }
    out
}

/// Every prompt you sent that's still in the buffer, oldest first.
fn prompt_lines<T>(term: &Term<T>) -> Vec<Line> {
    (term.topmost_line().0..=term.bottommost_line().0)
        .map(Line)
        .filter(|&l| prompt_tint(term, l).is_some())
        .collect()
}

/// The newest prompt you sent that's still in the buffer.
fn last_prompt<T>(term: &Term<T>) -> Option<Line> {
    (term.topmost_line().0..=term.bottommost_line().0)
        .rev()
        .map(Line)
        .find(|&l| prompt_tint(term, l).is_some())
}

/// The rule over Claude Code's input box — the `─` row right above its "❯" row (a no-break
/// space after the mark, unlike a prompt's echo) — when the box is on screen. A dialog stands
/// in for the box, and then there's none.
fn claude_box_top<T>(term: &Term<T>) -> Option<Line> {
    if term.columns() < 2 {
        return None;
    }
    let grid = term.grid();
    let input = (1..i32::try_from(term.screen_lines()).ok()?)
        .rev()
        .map(Line)
        .find(|&l| grid[l][Column(0)].c == PROMPT_MARK && grid[l][Column(1)].c == '\u{a0}')?;
    let top = Line(input.0 - 1);
    (grid[top][Column(0)].c == '─').then_some(top)
}

/// Clear what Claude Code has written above its input box: the scrollback and every row over
/// the box's rule. The box and its status rows stay where Claude goes on redrawing them, and
/// Claude is told nothing, so it keeps the conversation. `false` (nothing cleared) when the box
/// isn't on screen.
fn clear_above_claude_box<T>(term: &mut Term<T>) -> bool {
    let Some(top) = claude_box_top(term) else {
        return false;
    };
    term.selection = None;
    let grid = term.grid_mut();
    grid.clear_history();
    grid.reset_region(..top);
    true
}

/// The prompt ⌘↑ lands on from the view's top line `top`: the newest one at or above it
/// (`prompt_jump` puts the view a row above it). Scans back from `top`, so it stays cheap.
fn prompt_before<T>(term: &Term<T>, top: Line) -> Option<Line> {
    (term.topmost_line().0..=top.0.min(term.bottommost_line().0))
        .rev()
        .map(Line)
        .find(|&l| prompt_tint(term, l).is_some())
}

/// The view's new top line for a jump from top line `top` to the prompt before it (`older`)
/// or after it, among `prompts` (oldest first): the prompt a row down, so it reads as the
/// start of its turn. `None` past the last one either way.
fn prompt_jump(prompts: &[Line], top: i32, older: bool) -> Option<i32> {
    let at = |l: &Line| l.0 - 1;
    if older {
        prompts.iter().rev().map(at).find(|&t| t < top)
    } else {
        prompts.iter().map(at).find(|&t| t > top)
    }
}

/// The text of the prompt at `line` (its first row, after the "❯ ").
fn prompt_text<T>(term: &Term<T>, line: Line) -> String {
    let row = &term.grid()[line];
    (2..term.columns())
        .map(|c| &row[Column(c)])
        .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
        .map(|cell| cell.c)
        .collect::<String>()
        .trim()
        .to_string()
}

/// The bar Claude Code draws down the left of a quote, a space before its text. (A table's
/// `│` is another character, and stays.)
const QUOTE_BAR: char = '▎';

/// The columns Claude Code sets a reply in by: "⏺ " on its first row, blank on the rest.
const REPLY_INDENT: usize = 2;

/// Whether `line` is a row the terminal itself wrapped the one above onto.
fn wrapped_onto<T>(term: &Term<T>, line: Line) -> bool {
    line > term.topmost_line()
        && term.grid()[Line(line.0 - 1)][term.last_column()]
            .flags
            .contains(Flags::WRAPLINE)
}

/// Whether `line` begins one of Claude Code's replies ("⏺ ", or "● " off macOS), or ends the
/// one above it: a tool's output ("  ⎿ "), or anything else at the left edge. `None` for a row
/// that carries on whatever it's under.
fn reply_begins<T>(term: &Term<T>, line: Line) -> Option<bool> {
    let row = &term.grid()[line];
    if wrapped_onto(term, line) {
        return None;
    }
    match (row[Column(0)].c, row[Column(REPLY_INDENT)].c) {
        ('⏺' | '●', _) => Some(true),
        (' ', '⎿') => Some(false),
        (' ', _) => None,
        _ => Some(false),
    }
}

/// A row of a reply of Claude Code's, as it's laid out on the grid.
struct ReplyRow {
    /// Where its text can begin: past the reply's indent and any quote bars.
    frame: usize,
    bars: usize,
    /// Where its text does begin, and the columns its first word takes.
    indent: usize,
    word: usize,
    /// Where a row that carries this one on may begin, other than at `frame`: under the text
    /// of the list item they're in.
    hang: usize,
    /// It opens a list item.
    item: bool,
    /// The column its text ends before.
    end: usize,
}

impl ReplyRow {
    /// `line` as a reply's row — `None` when nothing in it wraps: it's blank, or a table's.
    fn read<T>(term: &Term<T>, line: Line) -> Option<Self> {
        let (row, cols) = (&term.grid()[line], term.columns());
        let blank = |c: usize| {
            row[Column(c)].c == ' ' && !row[Column(c)].flags.contains(Flags::WIDE_CHAR_SPACER)
        };
        let (frame, bars) = reply_frame(term, line);
        let indent = (frame..cols).find(|&c| !blank(c))?;
        if matches!(row[Column(indent)].c, '\u{2500}'..='\u{257f}') {
            return None;
        }
        let word = (indent..cols).take_while(|&c| !blank(c)).count();
        let first: String = (indent..indent + word).map(|c| row[Column(c)].c).collect();
        let item = matches!(first.as_str(), "-" | "*" | "•")
            || first.strip_suffix(['.', ')']).is_some_and(|n| {
                (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
                    || n.len() == 1 && n.bytes().all(|b| b.is_ascii_lowercase())
            });
        Some(Self {
            frame,
            bars,
            indent,
            word,
            hang: if item { indent + word + 1 } else { frame },
            item,
            end: row.line_length().0,
        })
    }

    /// Whether `next`, the row under this one, is the rest of the same line: Claude Code
    /// breaks its text itself, where the next word would go past the last of the `cols`
    /// columns. Text it printed at another width stays broken — nothing on the grid tells
    /// that from lines of their own — and so does a line set in further than the text around
    /// it: that's code, and the row under it is as likely its next line.
    fn runs_onto(&self, next: &Self, cols: usize) -> bool {
        self.end + 1 + next.word > cols
            && self.bars == next.bars
            && !next.item
            && (self.item || self.indent == self.frame || self.indent == self.hang)
            && (next.indent == next.frame || next.indent == self.hang)
    }
}

/// The columns before `line`'s text in a reply of Claude Code's — its indent, and the bars of
/// the quotes it's in — and how many bars those are.
fn reply_frame<T>(term: &Term<T>, line: Line) -> (usize, usize) {
    let row = &term.grid()[line];
    let (mut frame, mut bars) = (REPLY_INDENT, 0);
    while let Some(bar) = (frame..term.columns())
        .find(|&c| row[Column(c)].c != ' ')
        .filter(|&c| row[Column(c)].c == QUOTE_BAR)
    {
        frame = bar + 2;
        bars += 1;
    }
    (frame, bars)
}

/// The selection as text to paste somewhere else. What's in a reply of Claude Code's comes out
/// as it was written, not as it's drawn: without the indent and the bars down a quote, and with
/// the lines it broke to fit the pane whole again. Anything else is copied as it stands.
fn selected_text<T>(term: &Term<T>) -> Option<String> {
    let as_drawn = term.selection_to_string()?;
    let range = term.selection.as_ref()?.to_range(term)?;
    let (start, end) = (range.start, range.end);
    let (cols, last) = (term.columns(), term.last_column());
    if cols <= REPLY_INDENT {
        return Some(as_drawn);
    }
    let mut in_reply = (term.topmost_line().0..=start.line.0)
        .rev()
        .find_map(|l| reply_begins(term, Line(l)))
        .unwrap_or(false);
    let mut out = String::new();
    // The row above, when it's one the next may carry on.
    let mut above: Option<ReplyRow> = None;
    let mut line = start.line;
    while line <= end.line {
        let first = line;
        while line < end.line && wrapped_onto(term, Line(line.0 + 1)) {
            line = Line(line.0 + 1);
        }
        in_reply = reply_begins(term, first).unwrap_or(in_reply);
        let mut from = if first == start.line {
            start
        } else {
            GridPoint::new(first, Column(0))
        };
        let to = if line == end.line {
            end
        } else {
            GridPoint::new(line, last)
        };
        if in_reply && !wrapped_onto(term, first) {
            from.column = from.column.max(Column(reply_frame(term, first).0));
        }
        let text = if from > to || from.column > last {
            String::new()
        } else {
            term.bounds_to_string(from, to)
        };
        let mut row = (in_reply && first == line && !wrapped_onto(term, first))
            .then(|| ReplyRow::read(term, first))
            .flatten();
        match (&above, &mut row) {
            (Some(a), Some(r)) if a.runs_onto(r, cols) => {
                r.hang = a.hang;
                // A word too long for a row of its own is cut at the edge; the rest are moved
                // down whole, and the space before them dropped.
                let cut = out.chars().rev().take_while(|c| !c.is_whitespace()).count();
                if a.end < cols || cut + r.word <= cols - r.indent {
                    out.push(' ');
                }
                out.push_str(text.trim_start());
            }
            _ => {
                if first != start.line {
                    out.push('\n');
                }
                out.push_str(&text);
            }
        }
        above = row;
        line = Line(line.0 + 1);
    }
    // A triple-click's line comes with its line break.
    if as_drawn.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

/// Dropped paths as the terminal's shell takes them: one quoted word each, space-separated,
/// with one trailing space so the next word starts clear of them. A path that isn't UTF-8 or
/// holds a control character types nothing: the tty and line editor act on ESC, CR and Ctrl-C
/// even inside quotes (a crafted name could end a bracketed paste or run a command), and a
/// lossy copy of a non-UTF-8 name points at no file.
fn shell_quoted(paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for p in paths {
        let Some(s) = p.to_str().filter(|s| !s.contains(char::is_control)) else {
            continue;
        };
        // POSIX shells and fish: single quotes, with each `'` and `\` written outside them
        // (`'\''`, `'\\'`). Fish reads `\'` and `\\` as escapes even inside single quotes, so a
        // `\` left inside could end the quote early.
        #[cfg(not(target_os = "windows"))]
        {
            out.push('\'');
            for c in s.chars() {
                match c {
                    '\'' => out.push_str(r"'\''"),
                    '\\' => out.push_str(r"'\\'"),
                    c => out.push(c),
                }
            }
            out.push_str("' ");
        }
        // cmd.exe doesn't quote with `'`; double quotes do, and a Windows path can't hold `"`.
        #[cfg(target_os = "windows")]
        {
            out.push('"');
            out.push_str(s);
            out.push_str("\" ");
        }
    }
    out
}

/// `text` safe to paste: control characters dropped but for tabs and line breaks. The
/// clipboard can hold anything (a web page's copy handler, or a program in this terminal
/// setting it with OSC 52), and a shell acts on a control character before it sees the paste:
/// an ESC can end the bracketed paste early (`ESC[201~`) and a Ctrl-C drops it. Either way,
/// the text after it runs as a command.
fn pasteable(text: &str) -> String {
    text.chars()
        .filter(|&c| matches!(c, '\t' | '\n' | '\r') || !c.is_control())
        .collect()
}

/// Open a URI in the OS default handler.
fn open_uri(uri: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(uri).spawn();
    #[cfg(not(target_os = "macos"))]
    let _ = std::process::Command::new("xdg-open").arg(uri).spawn();
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        // Closing a tab drops this entity. Tell the IO thread to shut down so it drains +
        // exits, closes the PTY (the child shell gets SIGHUP), and frees the grid/scrollback.
        // Without this the thread keeps running detached — leaking MBs of grid + a zombie shell.
        match &self.backend {
            Backend::Local { notifier, .. } => {
                let _ = notifier.0.send(Msg::Shutdown);
            }
            // A hosted terminal keeps running; just hang up (the reader thread ends).
            #[cfg(unix)]
            Backend::Host { stream, .. } => {
                let s = stream
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

/// Emitted so the panel (Kyde) can react: repaint the tab label on a title change, or close
/// this tab when the terminal's own context menu requests it (tabs live on `Kyde`).
pub enum TerminalEvent {
    TitleChanged,
    CloseRequested,
    /// The shell produced output — files may have changed (subscriber debounces).
    Output,
    /// Enter was pressed — a command or prompt was submitted.
    Submitted,
    /// "Open Scrollback in Editor" from its menu.
    OpenScrollback,
    /// A file path in it was ⌘-clicked: open it (at `line`, when it named one).
    OpenFile {
        path: PathBuf,
        line: Option<u32>,
    },
    /// A scoped find's query or scope changed, or it opened ([`TerminalView::scoped_find`]).
    FindChanged,
    /// A scoped find stepped past this tab's oldest (`older`) / newest match: go on into the
    /// next tab with one, or [`TerminalView::find_wrap`] when none has.
    FindOut {
        older: bool,
    },
}
impl EventEmitter<TerminalEvent> for TerminalView {}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let menu_at = self.menu_at;
        div()
            .id("terminal")
            .track_focus(&self.focus)
            .key_context("Terminal")
            .relative()
            .size_full()
            .bg(TermColors::current().bg)
            // Files dropped from a file manager are typed in as shell-quoted paths, sent the
            // way a paste is (bracketed when the program asked for it), so an image dropped on
            // an agent tab reaches Claude as a pasted path. Tinted like a tree folder while
            // they hover.
            .drag_over::<gpui::ExternalPaths>(|s, _, _, _| s.bg(theme::get().selected_bg))
            .on_drop(cx.listener(|this, ep: &gpui::ExternalPaths, window, cx| {
                window.focus(&this.focus);
                let text = shell_quoted(ep.paths());
                if !text.is_empty() {
                    this.paste_text(text, cx);
                }
            }))
            // ⌘K (overriding the global commit binding in this context): in Claude Code, clears
            // what it has written, its conversation kept (⌘⌥K is its `/clear`, from the Agents
            // view); elsewhere, the current (unsubmitted) input line.
            .on_action(cx.listener(|this, _: &crate::ClearTerminal, window, cx| {
                if this.focus.is_focused(window) && !this.clear_claude_text(cx) {
                    this.clear_input(cx);
                }
            }))
            // ⌘F searches the scrollback. While the bar is open, Enter / ⌘G step up to older
            // matches, ⇧Enter / ⇧⌘G back down, Escape closes it; closed, they're the app's.
            // In an agent tab Find in Files (⌘⇧F) opens it on every worktree's tabs; elsewhere
            // that's still the app's.
            .on_action(cx.listener(|this, _: &crate::TerminalFind, window, cx| {
                this.open_find(FindScope::Tab, window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::FindInFiles, window, cx| {
                if this.scoped_find {
                    this.open_find(FindScope::All, window, cx);
                } else {
                    cx.propagate();
                }
            }))
            // ⌘↑ / ⌘↓ step through the prompts you sent an agent (Terminal.app's marks keys).
            .on_action(cx.listener(|this, _: &crate::TerminalPrevPrompt, _w, cx| {
                this.jump_prompt(true, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::TerminalNextPrompt, _w, cx| {
                this.jump_prompt(false, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::FindNext, _w, cx| {
                if this.find_open() {
                    this.find_step(Pick::Older, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &crate::FindPrev, _w, cx| {
                if this.find_open() {
                    this.find_step(Pick::Newer, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &crate::CloseFind, window, cx| {
                if this.find_open() {
                    this.close_find(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            // Enter / Backspace / Escape are also app shortcuts. gpui dispatches
            // binding actions before on_key_down and consumes the key, so we relay the PTY byte
            // here rather than let it fall through to the app action (which deleted the selected
            // file / closed a modal). Mirrors how the editor binds backspace to a buffer action.
            .on_action(cx.listener(|this, _: &crate::TerminalEnter, _w, cx| {
                // An emptied box sends nothing, so a cleared suggestion stays cleared.
                let empty = this.cleared_suggestion_rows(&this.term.lock()).is_some();
                this.send_key(b"\r".to_vec(), cx);
                if !empty {
                    this.taken_suggestion = None;
                }
                cx.emit(TerminalEvent::Submitted);
            }))
            .on_action(cx.listener(|this, _: &crate::TerminalBackspace, _w, cx| {
                this.send_key(vec![0x7f], cx);
            }))
            .on_action(cx.listener(|this, _: &crate::TerminalEscape, _w, cx| {
                this.send_key(vec![0x1b], cx);
            }))
            // ⌘C / ⌘V are the file tree's copy / paste at the app root; here they're the
            // terminal's (selection → clipboard, clipboard → the shell).
            .on_action(cx.listener(|this, _: &crate::TerminalCopy, _w, cx| {
                this.copy_selection(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::TerminalPaste, _w, cx| this.paste(cx)))
            // Pin the mono font + a fixed size so the cell metrics the element measures (the
            // `M` advance) match the glyphs it actually shapes — otherwise the cursor, placed
            // at `col × cell_w`, drifts off the text (it inherits a proportional UI font).
            // The UI size (dense like a real terminal, and the same as the Agents sidebar),
            // unless Match desktop gives the user's own terminal font.
            .font_family(theme::font::terminal_family())
            .text_size(px(theme::font::terminal_size()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    // Cmd-click (Ctrl-click off macOS) opens a URL or file under the cursor; a
                    // plain click starts a selection (double = word, triple = line).
                    if e.modifiers.secondary() {
                        match this.link_at(e.position).map(|l| l.target) {
                            Some(Target::Url(url)) => open_uri(&url),
                            Some(Target::File { path, line }) => {
                                cx.emit(TerminalEvent::OpenFile { path, line });
                            }
                            None => {}
                        }
                        return;
                    }
                    let ty = match e.click_count {
                        2 => SelectionType::Semantic,
                        n if n >= 3 => SelectionType::Lines,
                        _ => SelectionType::Simple,
                    };
                    this.start_selection(e.position, ty, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _w, cx| {
                if this.selecting {
                    this.update_selection(e.position, cx);
                }
                this.hover_link(e.position, e.modifiers.secondary(), cx);
            }))
            // ⌘ pressed or let go over a link shows or hides it as one, without a mouse move.
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, window, cx| {
                this.hover_link(window.mouse_position(), e.modifiers.secondary(), cx);
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _w, cx| {
                if !*hovered {
                    this.hover_link(gpui::Point::default(), false, cx);
                }
            }))
            .when(self.link.is_some(), Styled::cursor_pointer)
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _e: &MouseUpEvent, _w, cx| {
                    if this.selecting {
                        this.selection_to_primary(cx);
                    }
                    this.selecting = false;
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _e: &MouseDownEvent, window, cx| this.paste_primary(window, cx)),
            )
            // Right-click → context menu (Paste / Clear / Close) at the cursor.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    this.menu_at = Some(e.position);
                    cx.notify();
                }),
            )
            // Keys typed in the find box aren't the shell's.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if this.focus.is_focused(window) {
                    this.on_key(e, cx);
                }
            }))
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _w, cx| {
                let ch = this.cell.1.max(1.0);
                if matches!(e.touch_phase, gpui::TouchPhase::Started) {
                    this.scroll_px = 0.0;
                }
                this.scroll_px += f32::from(e.delta.pixel_delta(px(ch)).y);
                let lines = (this.scroll_px / ch).trunc();
                this.scroll_px -= lines * ch;
                this.scroll_lines(lines as i32, cx);
            }))
            .flex()
            .flex_row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(TerminalElement { view }),
            )
            .child(self.render_scrollbar(cx))
            .children(
                self.find
                    .as_ref()
                    .filter(|f| f.open)
                    .map(|f| self.render_find(f, cx)),
            )
            .children(
                (!self.find_open())
                    .then(|| self.prompt_above())
                    .flatten()
                    .map(|text| self.render_prompt_pill(text, cx)),
            )
            .children(menu_at.map(|at| self.render_context_menu(at, window, cx)))
    }
}

impl TerminalView {
    /// The scrollbar's gutter at the right edge — always there, so the grid doesn't reflow
    /// when scrollback first appears; the thumb shows once there's something to scroll.
    fn render_scrollbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::get();
        let sb = self.scrollbar();
        let dragging = self.sb_drag.is_some();
        div()
            .id("term-scrollbar")
            .w(px(SB_BAR))
            .flex_none()
            .h_full()
            .relative()
            .when(sb.is_some(), |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, _w, cx| {
                        cx.stop_propagation();
                        this.sb_press(f32::from(e.position.y), cx);
                    }),
                )
            })
            .children(sb.map(|sb| {
                div()
                    .absolute()
                    .left(px((SB_BAR - SB_THUMB) / 2.0))
                    .top(px(sb.pos))
                    .w(px(SB_THUMB))
                    .h(px(sb.len))
                    .rounded_full()
                    .bg(t.line_number)
                    .opacity(if dragging { 0.85 } else { 0.5 })
                    .hover(|s| s.opacity(0.85))
                    .cursor_pointer()
            }))
    }

    /// The find bar, floated at the top right over the output. A scoped find counts the
    /// other tabs' matches in too, as if their buffers were one: this tab's after those above
    /// it, the current match counted up from the very newest.
    fn render_find(&self, f: &TermFind, cx: &mut Context<Self>) -> impl IntoElement {
        let (next, prev) = crate::FIND_STEP_KEYS;
        let (total, current) = match f.elsewhere.filter(|_| self.find_reaches_out()) {
            Some((before, after)) => (
                before + f.count + after,
                if f.index > 0 { after + f.index } else { 0 },
            ),
            None => (f.count, f.index),
        };
        let mut bar = crate::ui::find::Bar::new(
            "term-find",
            f.query.clone(),
            crate::ui::find::match_label(f.regex.is_some(), total, current),
        );
        if self.scoped_find {
            let here = crate::pretty_key(&format!("{}-f", crate::TERMINAL_MOD));
            let all = self
                .find_all_key
                .as_ref()
                .map_or(String::new(), |k| format!("  ({k})"));
            for (scope, label, tip) in [
                (
                    FindScope::Tab,
                    "This tab",
                    format!("Search this tab  ({here})"),
                ),
                (
                    FindScope::Worktree,
                    "This worktree",
                    "Search this worktree's tabs".to_string(),
                ),
                (
                    FindScope::All,
                    "All worktrees",
                    format!("Search every worktree's tabs{all}"),
                ),
            ] {
                bar = bar.scope(
                    label,
                    f.scope == scope,
                    tip,
                    cx.listener(move |this, _e, _w, cx| this.set_find_scope(scope, cx)),
                );
            }
            // A tab with none of your messages (a shell's) is searched whole: nothing to tick.
            if f.mine || f.replies {
                bar = bar.toggle(
                    "Replies",
                    f.replies,
                    "Search everything, not just your messages",
                    cx.listener(|this, _e, _w, cx| this.toggle_find_replies(cx)),
                );
            }
        }
        let bar = bar
            .on_up(
                format!("Older match  ({next})"),
                cx.listener(|this, _e, _w, cx| this.find_step(Pick::Older, cx)),
            )
            .on_down(
                format!("Newer match  ({prev})"),
                cx.listener(|this, _e, _w, cx| this.find_step(Pick::Newer, cx)),
            )
            .on_close(cx.listener(|this, _e, window, cx| this.close_find(window, cx)));
        crate::ui::find::floating(bar)
    }

    /// The pill showing your last prompt once it has scrolled off the top, floated at the top
    /// right like the find bar; a click scrolls back to it.
    fn render_prompt_pill(&self, text: String, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::get();
        let key = crate::pretty_key(&format!("{}-up", crate::TERMINAL_MOD));
        div()
            .id("term-prompt-pill")
            .absolute()
            .top(px(6.0))
            .right(px(SB_BAR + 6.0))
            .max_w(px(360.0))
            .occlude()
            .tooltip(crate::ui::tip(format!("Back to this prompt  ({key})")))
            .on_mouse_down(MouseButton::Right, |_e, _w, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    cx.stop_propagation();
                    this.jump_prompt(true, cx);
                }),
            )
            .flex()
            .flex_row()
            .items_center()
            .gap_1p5()
            .px_2()
            .py_1()
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.divider)
            .rounded_md()
            .shadow_md()
            .cursor_pointer()
            .hover(|d| d.bg(t.selected_bg))
            .font_family(theme::font::ui_family())
            .text_size(px(t.ui_font_size - 1.0))
            .text_color(t.secondary_text)
            .child(
                svg()
                    .path("icons/arrow-up.svg")
                    .flex_none()
                    .size(px(12.0))
                    .text_color(t.primary),
            )
            .child(div().min_w_0().truncate().child(text))
    }

    /// Right-click menu: a transparent dismiss backdrop + a small box anchored at the click.
    fn render_context_menu(
        &self,
        at: gpui::Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme::get();
        let has_selection = self
            .term
            .lock()
            .selection_to_string()
            .is_some_and(|s| !s.is_empty());
        // A row: its label, the shortcut (muted) on the right; greyed out when `enabled` is off.
        let item = |label: &'static str, key: String, enabled: bool| {
            div()
                .id(label)
                .flex()
                .flex_row()
                .items_center()
                .gap_6()
                .px_3()
                .py_1()
                .text_size(px(13.0))
                .rounded_md()
                .text_color(if enabled { t.text } else { t.line_number })
                .when(enabled, |d| {
                    d.cursor_pointer().hover(|d| d.bg(t.selected_bg))
                })
                .child(div().flex_1().child(label))
                .child(div().text_color(t.line_number).child(key))
        };
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.menu_at = None;
            cx.notify();
        };
        // The terminal's own keys: ⌘C / ⌘V on macOS, Ctrl+Shift+C / V elsewhere.
        let term_key = |key: &str| crate::pretty_key(&format!("{}-{key}", crate::TERMINAL_MOD));
        let scrollback_key = if cfg!(target_os = "macos") {
            "⌥⌘E".to_string()
        } else {
            crate::pretty_key("cmd-alt-e")
        };
        let panel = div()
            .flex()
            .flex_col()
            .min_w(px(220.0))
            .p_1()
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.divider)
            .rounded_md()
            .shadow_md()
            .font_family(theme::font::ui_family())
            .child(
                item("Copy", term_key("c"), has_selection).when(has_selection, |d| {
                    d.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            close(this, cx);
                            this.copy_selection(cx);
                        }),
                    )
                }),
            )
            .child(item("Paste", term_key("v"), true).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, _w, cx| {
                    cx.stop_propagation();
                    close(this, cx);
                    this.paste(cx);
                }),
            ))
            .child(
                item("Open Scrollback in Editor", scrollback_key, true).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        cx.stop_propagation();
                        close(this, cx);
                        cx.emit(TerminalEvent::OpenScrollback);
                    }),
                ),
            )
            .child(item("Clear Screen", String::new(), true).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, _w, cx| {
                    cx.stop_propagation();
                    close(this, cx);
                    this.clear_screen(cx);
                }),
            ))
            .child(item("Close", String::new(), true).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, _w, cx| {
                    cx.stop_propagation();
                    close(this, cx);
                    // Tabs live on Kyde — ask it to close this one.
                    cx.emit(TerminalEvent::CloseRequested);
                }),
            ));
        // Drawn over everything (not clipped by the pane), at the cursor — flipped / nudged
        // back inside the window near an edge — over a window-wide backdrop: any click
        // outside closes it.
        let viewport = window.viewport_size();
        gpui::deferred(
            gpui::anchored().position(point(px(0.0), px(0.0))).child(
                div()
                    .w(viewport.width)
                    .h(viewport.height)
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| close(this, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _e, _w, cx| close(this, cx)),
                    )
                    .child(
                        gpui::anchored()
                            .position(at)
                            .snap_to_window_with_margin(px(8.0))
                            .child(panel),
                    ),
            ),
        )
        .with_priority(1)
    }
}

// ── the painting element ──────────────────────────────────────────
struct TerminalElement {
    view: Entity<TerminalView>,
}

struct Prepaint {
    /// One shaped line per visible grid row (dense, top→bottom).
    lines: Vec<ShapedLine>,
    /// Background quads (cell rects with a non-default bg), painted under the text.
    bg_quads: Vec<gpui::PaintQuad>,
    /// Find matches on screen (the current one outlined), over the backgrounds.
    find_quads: Vec<gpui::PaintQuad>,
    /// Block/bar cursor quad, if visible (not in scrollback, not hidden).
    cursor: Option<gpui::PaintQuad>,
    line_height: Pixels,
    /// Rows to push everything down by (bottom-anchoring).
    shift: f32,
}

impl IntoElement for TerminalElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let style = window.text_style();
        let font = style.font();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();

        // Monospace cell width = advance of a representative glyph.
        let cell_w = window
            .text_system()
            .shape_line(
                "M".into(),
                font_size,
                &[TextRun {
                    len: 1,
                    font: font.clone(),
                    color: theme::get().text.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            )
            .width;
        let cell_w_f = f32::from(cell_w).max(1.0);
        let cell_h_f = f32::from(line_height).max(1.0);

        let cols = (f32::from(bounds.size.width) / cell_w_f).floor().max(1.0) as u16;
        let rows = (f32::from(bounds.size.height) / cell_h_f).floor().max(1.0) as u16;

        // Push geometry changes back to the grid/PTY before reading the content. While a new
        // size settles the old grid is drawn, clipped to the pane (see `paint`).
        let settling = self.view.update(cx, |v, _| {
            v.resize(cols, rows, cell_w_f, cell_h_f, Instant::now())
        });
        if settling {
            window.request_animation_frame();
        }
        let (found, current) = self.view.update(cx, |v, _| v.visible_matches());

        let view = self.view.read(cx);
        let term = view.term.lock();
        let content = term.renderable_content();
        let pal = TermColors::current();
        let (default_fg, default_bg) = (pal.fg, pal.bg);
        // Where the cursor is drawn — only on the live screen (no scrollback offset) and when
        // shown; over a Claude prompt suggestion it's at the suggestion's end, where typing
        // goes — and whether it's a filled block (focused, and not a beam or underline).
        let cursor_at = (content.display_offset == 0
            && content.cursor.shape != CursorShape::Hidden)
            .then(|| {
                view.open_suggestion(&term)
                    .map_or(content.cursor.point, |(_, end)| end)
            });
        let focused = view.focus.is_focused(window);
        let filled_cursor = focused
            && !matches!(
                content.cursor.shape,
                CursorShape::Beam | CursorShape::Underline
            );

        let off = i32::try_from(content.display_offset).unwrap_or(0);
        // Prompts you sent an agent (Claude Code's echo of them) take an accent tint, and their
        // ❯ the accent, so your turns stand out from its replies.
        let prompts = prompt_rows(&term, Line(-off), term.screen_lines());
        let cleared = view.cleared_suggestion_rows(&term);
        let accent: Hsla = theme::get().primary.into();
        // URLs and file paths read as links — in the terminal's blue — so it's plain a
        // ⌘-click opens them.
        let link_fg = resolve(
            AnsiColor::Named(NamedColor::Blue),
            default_fg,
            content.colors,
            &pal.ansi,
        );
        let prompt_bg = default_bg.blend(accent.opacity(0.2));

        let selection = content.selection;
        let sel_bg: Hsla = theme::get().selected_bg.into();
        // Background and selection runs — one quad per run of same-coloured cells, not per
        // cell: a full-width coloured line was ~200 quads, and quads were most of a frame.
        // Laid out once the shift is known.
        let mut bg_runs: Vec<BgRun> = Vec::new();
        let mut sel_runs: Vec<BgRun> = Vec::new();
        // Last row with anything on it, for bottom-anchoring.
        let mut last_used: i32 = -1;
        let mut base_line: Option<i32> = None;
        // Each drawn cell's char, colour, and whether it's in the ⌘-hovered link
        // (underlined), row after row; and each row's cells, and whether the terminal
        // wrapped it onto the next. Shaped once every row is in, as links can span rows.
        let mut cells: Vec<(char, Hsla, bool)> = Vec::new();
        let mut row_cells: Vec<(std::ops::Range<usize>, bool)> = Vec::new();
        let (mut row_start, mut wrapped) = (0, false);
        let last_col = term.columns().saturating_sub(1);
        let mut cur_line_idx: i32 = i32::MIN;

        for cell in content.display_iter {
            let line = cell.point.line.0;
            let col = cell.point.column.0;
            if base_line.is_none() {
                base_line = Some(line);
                cur_line_idx = line;
            }
            // New grid row → close off the accumulated one.
            if line != cur_line_idx {
                row_cells.push((row_start..cells.len(), wrapped));
                (row_start, wrapped) = (cells.len(), false);
                cur_line_idx = line;
            }
            if col == last_col {
                wrapped = cell.flags.contains(Flags::WRAPLINE);
            }
            // Second half of a wide char is a spacer — skip (the wide glyph already shaped).
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let row_idx = line - base_line.unwrap_or(line);
            let mut fg = resolve(cell.fg, default_fg, content.colors, &pal.ansi);
            let mut bg = resolve_opt(cell.bg, content.colors, &pal.ansi);
            // Bold text in the default colour takes the look's bold colour, when it has one.
            if let Some(bold) = pal.bold {
                if cell.flags.contains(Flags::BOLD)
                    && cell.fg == AnsiColor::Named(NamedColor::Foreground)
                {
                    fg = bold;
                }
            }
            let prompt = usize::try_from(row_idx)
                .ok()
                .and_then(|r| prompts.get(r).copied().flatten());
            if let Some(tint) = prompt {
                if cell.bg == tint {
                    bg = Some(prompt_bg);
                }
                if col == 0 && cell.c == PROMPT_MARK {
                    fg = accent;
                }
            }
            if cell.flags.contains(Flags::INVERSE) {
                let f = fg;
                fg = bg.unwrap_or(default_bg);
                bg = Some(f);
            }
            if cell.hyperlink().is_some() {
                fg = link_fg;
            }
            // SGR dim (faint) — how Claude greys its prompt suggestion apart from typed text.
            if cell.flags.contains(Flags::DIM) {
                fg = fg.opacity(DIM_ALPHA);
            }
            if cell.flags.contains(Flags::HIDDEN) {
                fg = bg.unwrap_or(default_bg);
            }
            // The character under a filled block cursor, in the look's cursor text colour.
            if let Some(text) = pal.cursor_text {
                if filled_cursor && cursor_at == Some(cell.point) {
                    fg = text;
                }
            }
            // Selection tint wins over the cell's own bg (its runs paint after).
            let selected = selection.as_ref().is_some_and(|s| s.contains(cell.point));
            let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            if let Some(bg) = bg {
                push_run(&mut bg_runs, row_idx, col, width, bg);
            }
            if selected {
                push_run(&mut sel_runs, row_idx, col, width, sel_bg);
            }
            // A cleared suggestion Claude greyed back into its emptied box is left out.
            let ch = if cell.flags.contains(Flags::DIM)
                && col >= 2
                && cleared
                    .as_ref()
                    .is_some_and(|r| r.contains(&cell.point.line))
            {
                ' '
            } else {
                cell.c
            };
            if (ch != ' ' && ch != '\0') || bg.is_some() {
                last_used = last_used.max(line - base_line.unwrap_or(line));
            }
            let in_link = view
                .link
                .as_ref()
                .is_some_and(|l| l.covers(cell.point.line, col));
            cells.push((if ch == '\0' { ' ' } else { ch }, fg, in_link));
        }
        row_cells.push((row_start..cells.len(), wrapped));

        // Links in the terminal's blue — one wrapped onto more rows, every row of it.
        let chars: Vec<char> = cells.iter().map(|(c, ..)| *c).collect();
        let scan: Vec<(&[char], bool)> = row_cells
            .iter()
            .map(|(r, w)| (&chars[r.clone()], *w))
            .collect();
        let now = Instant::now();
        let mut ask: Vec<String> = Vec::new();
        let mut on_disk = |path: &str| {
            if view.stale_on_disk(path, now) {
                ask.push(path.to_string());
            }
            view.was_on_disk(path)
        };
        for link in row_links(&scan, &mut on_disk) {
            for (row, cols) in link {
                let at = row_cells[row].0.start;
                for (_, color, _) in &mut cells[at + cols.start..at + cols.end] {
                    *color = Hsla {
                        a: color.a,
                        ..link_fg
                    };
                }
            }
        }

        // Each row coalesced into one shaped line with a run per color / underline change.
        let mut lines: Vec<ShapedLine> = Vec::with_capacity(row_cells.len());
        for (range, _) in &row_cells {
            let row = &cells[range.clone()];
            let text: String = row.iter().map(|(c, ..)| *c).collect();
            let mut runs: Vec<TextRun> = Vec::new();
            for &(c, color, link) in row {
                let len = c.len_utf8();
                if let Some(last) = runs.last_mut() {
                    if last.color == color && last.underline.is_some() == link {
                        last.len += len;
                        continue;
                    }
                }
                runs.push(TextRun {
                    len,
                    font: font.clone(),
                    color,
                    background_color: None,
                    underline: link.then(|| UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(color),
                        wavy: false,
                    }),
                    strikethrough: None,
                });
            }
            lines.push(
                window
                    .text_system()
                    .shape_line(text.into(), font_size, &runs, None),
            );
        }

        // Bottom-anchor a terminal that hasn't filled its pane yet — live screen, no
        // scrollback, not a fullscreen (alt-screen) app: push the content down so the prompt
        // or an agent's input box sits at the bottom, herdr-style, rather than floating over
        // an empty lower half. Once output fills the pane the shift is naturally zero.
        let cursor_row = content.cursor.point.line.0 - base_line.unwrap_or(0);
        let anchor = view.anchor_bottom
            && content.display_offset == 0
            && term.grid().history_size() == 0
            && !content.mode.contains(TermMode::ALT_SCREEN);
        let shift_rows = if anchor {
            (i32::from(rows) - (last_used.max(cursor_row) + 1)).max(0)
        } else {
            0
        };
        #[allow(clippy::cast_precision_loss)] // a row count, far below f32's exact range
        let shift = shift_rows as f32;
        let quad = |row: i32, col: usize, len: usize, color: Hsla| {
            let x = bounds.left() + px(col as f32 * cell_w_f);
            let y = bounds.top() + line_height * (row as f32 + shift);
            fill(
                Bounds::new(
                    point(x, y),
                    gpui::size(px(len as f32 * cell_w_f), line_height),
                ),
                color,
            )
        };
        let bg_quads: Vec<gpui::PaintQuad> = bg_runs
            .iter()
            .chain(&sel_runs)
            .map(|r| quad(r.row, r.col, r.len, r.color))
            .collect();
        let find_bg: Hsla = theme::get().find_match_bg.into();
        let mut find_quads: Vec<gpui::PaintQuad> = found
            .iter()
            .flat_map(|m| match_rows(m, off, i32::from(rows), last_col))
            .map(|(row, c0, c1)| quad(row, c0, c1 - c0 + 1, find_bg))
            .collect();
        if let Some(m) = &current {
            let caret: Hsla = theme::get().caret.into();
            find_quads.extend(
                match_rows(m, off, i32::from(rows), last_col)
                    .into_iter()
                    .map(|(row, c0, c1)| {
                        quad(row, c0, c1 - c0 + 1, find_bg)
                            .border_widths(px(1.0))
                            .border_color(caret)
                    }),
            );
        }

        // Block cursor, where `cursor_at` says.
        let cursor = if let Some(at) = cursor_at {
            let base = base_line.unwrap_or(0);
            let row = at.line.0 - base;
            let col = at.column.0.min(usize::from(cols).saturating_sub(1));
            if row >= 0 && (row as u16) < rows {
                let x = bounds.left() + px(col as f32 * cell_w_f);
                let y = bounds.top() + line_height * (row as f32 + shift);
                let color = pal.cursor;
                let rect = match content.cursor.shape {
                    CursorShape::Beam => Bounds::new(point(x, y), gpui::size(px(2.0), line_height)),
                    CursorShape::Underline => Bounds::new(
                        point(x, y + line_height - px(2.0)),
                        gpui::size(px(cell_w_f), px(2.0)),
                    ),
                    // Block: filled when focused, hollow-ish (thin) when not.
                    _ if focused => Bounds::new(point(x, y), gpui::size(px(cell_w_f), line_height)),
                    _ => Bounds::new(point(x, y), gpui::size(px(cell_w_f), px(2.0))),
                };
                Some(fill(rect, color))
            } else {
                None
            }
        } else {
            None
        };

        drop(term);
        let shift_u16 = u16::try_from(shift_rows).unwrap_or(0);
        self.view.update(cx, |v, cx| {
            v.shift = shift_u16;
            v.look_up(ask, cx);
        });
        Prepaint {
            lines,
            bg_quads,
            find_quads,
            cursor,
            line_height,
            shift,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        pre: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Clipped: while a new pane size settles (see `resize`) the grid can be the old,
        // larger one.
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for q in pre.bg_quads.drain(..).chain(pre.find_quads.drain(..)) {
                window.paint_quad(q);
            }
            // Cursor under the glyph so an inverse block still shows the character.
            if let Some(c) = pre.cursor.take() {
                window.paint_quad(c);
            }
            let lh = pre.line_height;
            for (i, line) in pre.lines.iter().enumerate() {
                let origin = point(bounds.left(), bounds.top() + lh * (i as f32 + pre.shift));
                let _ = line.paint(origin, lh, window, cx);
            }
        });
        self.view.update(cx, |v, _| v.bounds = Some(bounds));
        // A scrollbar drag follows the cursor anywhere in the window, until the button's up.
        if self.view.read(cx).sb_drag.is_some() {
            let view = self.view.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _w, cx| {
                if phase == DispatchPhase::Bubble {
                    view.update(cx, |v, cx| v.sb_drag_to(f32::from(e.position.y), cx));
                }
            });
            let view = self.view.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _w, cx| {
                if phase == DispatchPhase::Bubble {
                    view.update(cx, |v, cx| {
                        v.sb_drag = None;
                        cx.notify();
                    });
                }
            });
        }
    }
}

/// A run of same-coloured cell backgrounds on one row (painted as one quad).
struct BgRun {
    row: i32,
    col: usize,
    len: usize,
    color: Hsla,
}

/// Add `width` cells at (`row`, `col`) to `runs`, extending the last run when they continue
/// it in its colour.
fn push_run(runs: &mut Vec<BgRun>, row: i32, col: usize, width: usize, color: Hsla) {
    if let Some(r) = runs.last_mut() {
        if r.row == row && r.col + r.len == col && r.color == color {
            r.len += width;
            return;
        }
    }
    runs.push(BgRun {
        row,
        col,
        len: width,
        color,
    });
}

/// The screen rows `m` covers — `(row, first column, last column)` — given the view's scroll
/// offset; rows off screen are left out.
fn match_rows(m: &Match, off: i32, rows: i32, last_col: usize) -> Vec<(i32, usize, usize)> {
    let (a, b) = (m.start(), m.end());
    (a.line.0..=b.line.0)
        .filter(|l| (0..rows).contains(&(l + off)))
        .map(|l| {
            let c0 = if l == a.line.0 { a.column.0 } else { 0 };
            let c1 = if l == b.line.0 { b.column.0 } else { last_col };
            (l + off, c0, c1.max(c0))
        })
        .collect()
}

/// What a terminal draws with: the theme's colours and `ANSI_PALETTE` (Kyde's terminal), with
/// the Terminal look (Settings → Appearance → Terminal on Linux) laid over where it sets one.
/// The panel chrome around the terminal keeps the theme.
#[derive(Debug, PartialEq)]
struct TermColors {
    /// Default text.
    fg: Hsla,
    /// Background, painted behind the whole terminal.
    bg: Hsla,
    /// The 16 ANSI colours (named, and indexed 0–15).
    ansi: [Rgb; 16],
    /// Bold text in the default colour; `None` = `fg`.
    bold: Option<Hsla>,
    /// The cursor.
    cursor: Hsla,
    /// The character under a filled block cursor; `None` = its own colour.
    cursor_text: Option<Hsla>,
}

impl TermColors {
    /// The colours in force now.
    fn current() -> Self {
        Self::of(&theme::get(), &theme::terminal_look())
    }

    fn of(t: &theme::Theme, look: &theme::TerminalLook) -> Self {
        let mut ansi = ANSI_PALETTE;
        for (slot, color) in ansi.iter_mut().zip(look.ansi) {
            if let Some(c) = color {
                *slot = color_rgb(c);
            }
        }
        Self {
            fg: look.foreground.unwrap_or(t.text).into(),
            bg: look.background.unwrap_or(t.main_bg).into(),
            ansi,
            bold: look.bold.map(Into::into),
            cursor: look.cursor.unwrap_or(t.primary).into(),
            cursor_text: look.cursor_text.map(Into::into),
        }
    }
}

/// A theme colour as the terminal's 8-bit RGB.
fn color_rgb(c: kyde_color::Color) -> Rgb {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to 0–255
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgb {
        r: byte(c.r),
        g: byte(c.g),
        b: byte(c.b),
    }
}

/// Resolve an alacritty cell color to an `Hsla`, falling back to `default` for the
/// default-foreground sentinel. `ansi` is the 16-colour palette in force.
fn resolve(
    color: AnsiColor,
    default: Hsla,
    colors: &alacritty_terminal::term::color::Colors,
    ansi: &[Rgb; 16],
) -> Hsla {
    match color {
        AnsiColor::Named(NamedColor::Foreground) => default,
        AnsiColor::Named(n) => named_rgb(n, colors, ansi).map_or(default, rgb_to_hsla),
        AnsiColor::Spec(rgb) => rgb_to_hsla(rgb),
        AnsiColor::Indexed(i) => rgb_to_hsla(indexed_rgb(i, colors, ansi)),
    }
}

/// Like `resolve` but returns `None` for the default background (so it isn't painted).
fn resolve_opt(
    color: AnsiColor,
    colors: &alacritty_terminal::term::color::Colors,
    ansi: &[Rgb; 16],
) -> Option<Hsla> {
    match color {
        AnsiColor::Named(NamedColor::Background) => None,
        AnsiColor::Named(n) => named_rgb(n, colors, ansi).map(rgb_to_hsla),
        AnsiColor::Spec(rgb) => Some(rgb_to_hsla(rgb)),
        AnsiColor::Indexed(i) => Some(rgb_to_hsla(indexed_rgb(i, colors, ansi))),
    }
}

fn rgb_to_hsla(rgb: Rgb) -> Hsla {
    gpui::rgb((u32::from(rgb.r) << 16) | (u32::from(rgb.g) << 8) | u32::from(rgb.b)).into()
}

/// Named ANSI color → RGB: prefer an OSC-overridden value, else the palette in force.
fn named_rgb(
    n: NamedColor,
    colors: &alacritty_terminal::term::color::Colors,
    ansi: &[Rgb; 16],
) -> Option<Rgb> {
    if let Some(c) = colors[n] {
        return Some(c);
    }
    ansi.get(n as usize).copied()
}

/// Indexed color → RGB: an OSC-overridden value, else the palette in force for 0–15 and the
/// standard cube + grey ramp above.
fn indexed_rgb(i: u8, colors: &alacritty_terminal::term::color::Colors, ansi: &[Rgb; 16]) -> Rgb {
    colors[i as usize].unwrap_or_else(|| {
        ansi.get(usize::from(i))
            .copied()
            .unwrap_or_else(|| default_indexed(i))
    })
}

/// The standard 256-color cube + grayscale ramp for indices the program hasn't overridden.
fn default_indexed(i: u8) -> Rgb {
    match i {
        0..=15 => ANSI_PALETTE[i as usize],
        16..=231 => {
            let i = i - 16;
            let r = i / 36;
            let g = (i % 36) / 6;
            let b = i % 6;
            let step = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Rgb {
                r: step(r),
                g: step(g),
                b: step(b),
            }
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            Rgb { r: v, g: v, b: v }
        }
    }
}

/// Claude Code's prompt suggestion, when its input box shows one: a predicted next prompt
/// greyed (SGR dim) into the empty box, the cursor parked at its start just after the `❯ `
/// marker — it looks typed, but typing replaces it. Its text and the point just past its end
/// (on the box's indented rows below, when it wraps). Its hints (a fresh session's `Try "…"`,
/// queued-message help) are drawn the same way, so this alone can't tell them apart — they
/// only show while it isn't done, which `claude_done` gates on.
fn prompt_suggestion<T>(term: &Term<T>) -> Option<(String, GridPoint)> {
    let grid = term.grid();
    let at = grid.cursor.point;
    let ghost = |c: &Cell| c.flags.contains(Flags::DIM) && !matches!(c.c, ' ' | '\0');
    let row = &grid[at.line];
    if !term.mode().contains(TermMode::SHOW_CURSOR)
        || at.column.0 != 2
        || row[Column(0)].c != PROMPT_MARK
        || !ghost(&row[at.column])
    {
        return None;
    }
    let (mut text, mut end, mut line) = (String::new(), at, at.line);
    while line <= grid.bottommost_line() {
        let row = &grid[line];
        if line != at.line && (row[Column(0)].c != ' ' || !ghost(&row[Column(2)])) {
            break;
        }
        for col in 2..grid.columns() {
            let cell = &row[Column(col)];
            if ghost(cell) {
                text.push(cell.c);
                let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                    2
                } else {
                    1
                };
                end = GridPoint::new(line, Column(col + width));
            } else if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                text.push(' ');
            }
        }
        line = Line(line.0 + 1);
    }
    Some((text.split_whitespace().collect::<Vec<_>>().join(" "), end))
}

/// The last `max_lines` non-blank lines of `term`'s live screen, as plain text. Claude's prompt
/// suggestion is left out: nobody sent it, but as plain text it reads as a prompt typed into
/// the box, and a model judging the tab takes it for something you asked.
fn tail_text<T>(term: &Term<T>, max_lines: usize) -> String {
    let grid = term.grid();
    let (rows, cols) = (grid.screen_lines(), grid.columns());
    // The box rows its suggestion is on: the cursor's, down to where it ends.
    let suggested = prompt_suggestion(term).map(|(_, end)| grid.cursor.point.line..=end.line);
    let mut lines: Vec<String> = (0..rows)
        .map(|l| {
            let line = Line(i32::try_from(l).unwrap_or(0));
            let greyed = suggested.as_ref().is_some_and(|r| r.contains(&line));
            let row = &grid[line];
            (0..cols)
                .map(|c| &row[Column(c)])
                .map(|cell| {
                    if greyed && cell.flags.contains(Flags::DIM) {
                        ' '
                    } else {
                        cell.c
                    }
                })
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

/// What a key does to Claude's prompt suggestion, drawn as if typed into its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnSuggestion {
    /// Accept it first, as typed text: typed text and ← edit at the cursor, and Enter sends
    /// it — Claude's own Enter skips a suggestion and finds the box empty.
    Accept,
    /// Clear it whole: Backspace.
    Clear,
}

/// How a key's bytes act on Claude's prompt suggestion, if at all.
fn on_suggestion(bytes: &[u8]) -> Option<OnSuggestion> {
    match bytes {
        [0x7f] => Some(OnSuggestion::Clear),
        b"\x1b[D" | b"\r" => Some(OnSuggestion::Accept),
        [b, ..] if *b >= 0x20 && *b != 0x7f => Some(OnSuggestion::Accept),
        _ => None,
    }
}

/// Translate a (non-⌘) key press to the bytes to write to the PTY, or `None` if the key
/// produces nothing. Pure (no gpui / no PTY) so the mapping is unit-testable:
/// - Ctrl + letter → its control byte (Ctrl-A = 0x01 … Ctrl-Z = 0x1a; Ctrl-C = 0x03 = SIGINT).
/// - Named keys → their terminal escape sequences (arrows = shell history / line editing,
///   Backspace = DEL 0x7f, Enter = CR, Tab, Esc, Home/End/Delete/PageUp/PageDown).
/// - Anything else → the key's typed character (`key_char`), e.g. plain letters / symbols.
pub(crate) fn key_bytes(key: &str, control: bool, key_char: Option<&str>) -> Option<Vec<u8>> {
    if control && key.len() == 1 {
        if let Some(c) = key.chars().next() {
            let lc = c.to_ascii_lowercase();
            if lc.is_ascii_alphabetic() {
                return Some(vec![(lc as u8 - b'a') + 1]);
            }
        }
    }
    match key {
        "enter" => Some(b"\r".to_vec()),
        "backspace" => Some(vec![0x7f]),
        "tab" => Some(b"\t".to_vec()),
        "escape" => Some(vec![0x1b]),
        // Arrows drive shell history (Up/Down) + line editing (Left/Right).
        "up" => Some(b"\x1b[A".to_vec()),
        "down" => Some(b"\x1b[B".to_vec()),
        "right" => Some(b"\x1b[C".to_vec()),
        "left" => Some(b"\x1b[D".to_vec()),
        "home" => Some(b"\x1b[H".to_vec()),
        "end" => Some(b"\x1b[F".to_vec()),
        "delete" => Some(b"\x1b[3~".to_vec()),
        "pageup" => Some(b"\x1b[5~".to_vec()),
        "pagedown" => Some(b"\x1b[6~".to_vec()),
        _ => key_char.map(|s| s.as_bytes().to_vec()),
    }
}

/// 16-color ANSI palette (a balanced dark-theme set tuned to match Kyde's chrome).
const ANSI_PALETTE: [Rgb; 16] = [
    Rgb {
        r: 0x1e,
        g: 0x20,
        b: 0x24,
    }, // black
    Rgb {
        r: 0xe0,
        g: 0x6c,
        b: 0x75,
    }, // red
    Rgb {
        r: 0x98,
        g: 0xc3,
        b: 0x79,
    }, // green
    Rgb {
        r: 0xe5,
        g: 0xc0,
        b: 0x7b,
    }, // yellow
    Rgb {
        r: 0x61,
        g: 0xaf,
        b: 0xef,
    }, // blue
    Rgb {
        r: 0xc6,
        g: 0x78,
        b: 0xdd,
    }, // magenta
    Rgb {
        r: 0x56,
        g: 0xb6,
        b: 0xc2,
    }, // cyan
    Rgb {
        r: 0xab,
        g: 0xb2,
        b: 0xbf,
    }, // white
    Rgb {
        r: 0x5c,
        g: 0x63,
        b: 0x70,
    }, // bright black
    Rgb {
        r: 0xe0,
        g: 0x6c,
        b: 0x75,
    }, // bright red
    Rgb {
        r: 0x98,
        g: 0xc3,
        b: 0x79,
    }, // bright green
    Rgb {
        r: 0xe5,
        g: 0xc0,
        b: 0x7b,
    }, // bright yellow
    Rgb {
        r: 0x61,
        g: 0xaf,
        b: 0xef,
    }, // bright blue
    Rgb {
        r: 0xc6,
        g: 0x78,
        b: 0xdd,
    }, // bright magenta
    Rgb {
        r: 0x56,
        g: 0xb6,
        b: 0xc2,
    }, // bright cyan
    Rgb {
        r: 0xff,
        g: 0xff,
        b: 0xff,
    }, // bright white
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Clipboard text that would end a bracketed paste early (ESC) or drop it (Ctrl-C), then
    /// press Enter on a command of its own, pastes as plain text; tabs and line breaks stay.
    #[test]
    fn a_paste_cannot_break_out_and_run_a_command() {
        assert_eq!(
            pasteable("ls\x1b[201~;touch /tmp/x\r"),
            "ls[201~;touch /tmp/x\r"
        );
        assert_eq!(pasteable("ls\x03touch /tmp/x\r"), "lstouch /tmp/x\r");
        assert_eq!(pasteable("a\tb\nc\r\n"), "a\tb\nc\r\n");
    }

    /// A program's OSC-8 link opens only a web page or a file in the editor — never a script,
    /// a share or another app's URL scheme hiding behind its text.
    #[test]
    fn osc8_links_open_only_web_pages_and_files() {
        assert_eq!(
            Target::from_uri("https://github.com/o/r"),
            Some(Target::Url("https://github.com/o/r".into()))
        );
        assert_eq!(
            Target::from_uri("file://host/tmp/a%20b.rs"),
            Some(Target::File {
                path: PathBuf::from("/tmp/a b.rs"),
                line: None
            })
        );
        for uri in [
            "/Users/me/repo/setup.command",
            "smb://evil/share",
            "x-apple.systempreferences:",
            "-a Calculator",
        ] {
            assert_eq!(Target::from_uri(uri), None, "{uri}");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_shell_uses_comspec_with_cmd_fallback() {
        assert_eq!(
            windows_shell_from_comspec(Some(r"C:\Windows\System32\cmd.exe".to_string())),
            r"C:\Windows\System32\cmd.exe"
        );
        assert_eq!(windows_shell_from_comspec(None), "cmd.exe");
        assert_eq!(
            windows_shell_from_comspec(Some("  ".to_string())),
            "cmd.exe"
        );
    }

    /// Off macOS a missing `SHELL` falls back to the login shell, then `/bin/sh` — never to
    /// a `/bin/zsh` that most Linux systems don't have.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn shell_falls_back_to_the_login_shell_then_sh() {
        let none = || -> Option<String> { None };
        let fish = || Some("/usr/bin/fish".to_string());
        assert_eq!(shell_from(Some("/bin/bash".into()), fish), "/bin/bash");
        assert_eq!(shell_from(None, fish), "/usr/bin/fish");
        assert_eq!(shell_from(Some(" ".into()), fish), "/usr/bin/fish");
        assert_eq!(shell_from(None, none), "/bin/sh");
        // The real lookup: this user's entry, when the system has one, is an absolute path.
        assert!(passwd_shell().is_none_or(|s| s.starts_with('/')));
    }

    /// A view on a fake host's end of a socket pair, with no host to reattach to.
    #[cfg(unix)]
    fn on_fake_host(
        conn: (
            std::os::unix::net::UnixStream,
            std::os::unix::net::UnixStream,
        ),
        cx: &mut Context<TerminalView>,
    ) -> TerminalView {
        TerminalView::attach_with(conn, || Err(std::io::ErrorKind::NotFound.into()), cx)
    }

    /// A host that hangs up without EXIT (it dropped this view for falling behind) is attached
    /// again: a fresh replay, typing that reaches the agent — not a tab frozen on old output.
    #[cfg(unix)]
    #[gpui::test]
    fn a_host_hanging_up_is_reattached_with_a_fresh_replay(cx: &mut gpui::TestAppContext) {
        use crate::agent_host as host;
        use std::os::unix::net::UnixStream;
        let hello = serde_json::to_vec(&host::HostHello {
            version: host::VERSION,
            pid: 1,
            cols: 80,
            rows: 24,
        })
        .unwrap();
        let (mut first, ours) = UnixStream::pair().unwrap();
        let (mut second, again) = UnixStream::pair().unwrap();
        let mut again = Some(again);
        let view = cx.new(|cx| {
            TerminalView::attach_with(
                (ours.try_clone().unwrap(), ours),
                move || {
                    let s = again.take().ok_or(std::io::ErrorKind::NotFound)?;
                    Ok((s.try_clone()?, s))
                },
                cx,
            )
        });
        host::write_frame(&mut first, host::HELLO, &hello).unwrap();
        host::write_frame(&mut first, host::OUT, b"stale").unwrap();
        drop(first);
        host::write_frame(&mut second, host::HELLO, &hello).unwrap();
        host::write_frame(&mut second, host::OUT, b"replayed").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while view.read_with(cx, |v, _| v.tail_text(5)) != "replayed" {
            assert!(Instant::now() < deadline, "never reattached");
            std::thread::sleep(Duration::from_millis(5));
        }
        cx.run_until_parked();
        assert!(!view.read_with(cx, |v, _| v.exited), "the tab stays open");
        view.update(cx, |v, _| v.backend.write(b"y".to_vec().into()));
        second
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(
            host::FrameReader::default().next(&mut second).unwrap(),
            Some((host::INPUT, b"y".to_vec())),
            "typing goes to the new connection"
        );
    }

    /// A host's HELLO that lands after the first paint puts the grid back at the host's size;
    /// the next paint must restore the panel's size, or the agent's lines wrap until a resize.
    #[cfg(unix)]
    #[gpui::test]
    fn late_host_hello_does_not_strand_the_grid(cx: &mut gpui::TestAppContext) {
        use crate::agent_host as host;
        let (mut fake_host, ours) = std::os::unix::net::UnixStream::pair().unwrap();
        let reader = ours.try_clone().unwrap();
        let view = cx.new(|cx| on_fake_host((ours, reader), cx));
        let grid = |cx: &mut gpui::TestAppContext| {
            view.read_with(cx, |v, _| {
                let t = v.term.lock();
                (t.columns(), t.screen_lines())
            })
        };
        view.update(cx, |v, _| v.resize(150, 40, 8.0, 16.0, Instant::now()));
        let hello = host::HostHello {
            version: host::VERSION,
            pid: 1,
            cols: 120,
            rows: 32,
        };
        let hello = serde_json::to_vec(&hello).unwrap();
        host::write_frame(&mut fake_host, host::HELLO, &hello).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while grid(cx) != (120, 32) {
            assert!(Instant::now() < deadline, "HELLO never applied");
            std::thread::sleep(Duration::from_millis(5));
        }
        view.update(cx, |v, _| v.resize(150, 40, 8.0, 16.0, Instant::now()));
        assert_eq!(grid(cx), (150, 40));
    }

    /// A window drag changes the pane size every frame. The grid and the agent's PTY follow
    /// only once a size holds still — together — so the agent never draws for a width the
    /// grid has already left (its column moves clamp and the text lands scrambled). A lone
    /// change, like a sidebar toggle, still applies at once.
    #[cfg(unix)]
    #[gpui::test]
    fn a_live_resize_waits_for_the_size_to_settle(cx: &mut gpui::TestAppContext) {
        use crate::agent_host as host;
        let (mut fake_host, ours) = std::os::unix::net::UnixStream::pair().unwrap();
        let reader = ours.try_clone().unwrap();
        let view = cx.new(|cx| on_fake_host((ours, reader), cx));
        let cols =
            |cx: &mut gpui::TestAppContext| view.read_with(cx, |v, _| v.term.lock().columns());
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let resize = |c, ms, cx: &mut gpui::TestAppContext| {
            view.update(cx, |v, _| v.resize(c, 40, 8.0, 16.0, at(ms)))
        };

        assert!(!resize(150, 0, cx), "the first size applies at once");
        assert_eq!(cols(cx), 150);
        for (c, ms) in [(140, 16), (120, 32), (100, 48), (100, 140)] {
            assert!(resize(c, ms, cx), "{c} cols at {ms}ms is still settling");
            assert_eq!(cols(cx), 150);
        }
        assert!(!resize(100, 148, cx));
        assert_eq!(cols(cx), 100);
        assert!(!resize(90, 400, cx), "a lone change doesn't wait");
        assert_eq!(cols(cx), 90);

        // The PTY heard each applied size — none of the drag in between.
        fake_host
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let mut frames = host::FrameReader::default();
        let mut heard = Vec::new();
        while let Ok(Some((kind, p))) = frames.next(&mut fake_host) {
            if kind == host::RESIZE {
                heard.push(u16::from_le_bytes([p[0], p[1]]));
            }
        }
        assert_eq!(heard, [150, 100, 90]);
    }

    /// A path Claude Code broke onto the next row when the pane was narrower: once drawn,
    /// the disk has been asked (off the UI thread) whether the two rows spell a file, and ⌘
    /// over the second row takes the whole path.
    #[cfg(unix)]
    #[gpui::test]
    fn cmd_over_a_path_broken_short_of_the_edge_takes_it_whole(cx: &mut gpui::TestAppContext) {
        let dir = PathBuf::from(format!("/tmp/kyde-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("all-changes.png");
        std::fs::write(&file, b"png").unwrap();
        let text = file.to_string_lossy().into_owned();
        let cut = text.len() - 8;

        let (_host, ours) = std::os::unix::net::UnixStream::pair().unwrap();
        let reader = ours.try_clone().unwrap();
        let (view, vcx) = cx.add_window_view(|_w, cx| on_fake_host((ours, reader), cx));
        view.update(vcx, |v, cx| {
            let mut p: alacritty_terminal::vte::ansi::Processor =
                alacritty_terminal::vte::ansi::Processor::new();
            let out = format!("  {}\r\n  {}\r\n", &text[..cut], &text[cut..]);
            p.advance(&mut *v.term.lock(), out.as_bytes());
            cx.notify();
        });
        vcx.run_until_parked();
        let (bounds, (cw, ch)) = view.read_with(vcx, |v, _| (v.bounds.unwrap(), v.cell));
        let at = bounds.origin + gpui::point(gpui::px(cw * 4.5), gpui::px(ch * 1.5));
        vcx.simulate_mouse_move(at, None, gpui::Modifiers::secondary_key());
        let link = view.read_with(vcx, |v, _| v.link.clone());
        let _ = std::fs::remove_dir_all(&dir);
        let link = link.expect("⌘ over the path's second row marks it");
        assert_eq!(
            link.target,
            Target::File {
                path: file,
                line: None
            }
        );
        assert_eq!(link.rows, [(Line(0), 2..2 + cut), (Line(1), 2..10)]);
    }

    /// Holding ⌘ over a URL marks it as a link (underlined, pointing hand) — so it's plain
    /// a click will open it — and letting go of ⌘ unmarks it.
    #[cfg(unix)]
    #[gpui::test]
    fn cmd_over_a_url_marks_it_as_a_link(cx: &mut gpui::TestAppContext) {
        let (_host, ours) = std::os::unix::net::UnixStream::pair().unwrap();
        let reader = ours.try_clone().unwrap();
        let (view, vcx) = cx.add_window_view(|_w, cx| on_fake_host((ours, reader), cx));
        view.update(vcx, |v, _| {
            let mut p: alacritty_terminal::vte::ansi::Processor =
                alacritty_terminal::vte::ansi::Processor::new();
            p.advance(
                &mut *v.term.lock(),
                b"opened https://github.com/o/r/pull/491.\r\n",
            );
        });
        vcx.run_until_parked();
        let (bounds, (cw, ch)) = view.read_with(vcx, |v, _| (v.bounds.unwrap(), v.cell));
        let over_url = bounds.origin + gpui::point(gpui::px(cw * 12.5), gpui::px(ch * 0.5));
        let link = |vcx: &mut gpui::VisualTestContext| view.read_with(vcx, |v, _| v.link.clone());

        vcx.update(|w, cx| w.focus(&view.read(cx).focus));
        vcx.simulate_mouse_move(over_url, None, gpui::Modifiers::secondary_key());
        let l = link(vcx).expect("⌘ over the URL marks it");
        assert_eq!(
            l.target,
            Target::Url("https://github.com/o/r/pull/491".into())
        );
        assert_eq!(
            l.rows,
            [(Line(0), 7..38)],
            "the whole URL, not the period after it"
        );
        vcx.simulate_modifiers_change(gpui::Modifiers::none());
        assert_eq!(link(vcx), None, "letting go of ⌘ unmarks it");

        // A URL longer than a row, wrapped by the terminal (rows 1–2) and by an app's own
        // newline at the edge (rows 3–4, Claude Code's sign-in URL): ⌘ over the last row of
        // either takes the whole URL.
        let cols = view.read_with(vcx, |v, _| v.term.lock().columns());
        let url = format!("https://claude.com/oauth?code={}&state=Z", "a".repeat(cols));
        let tail = url.len() - cols;
        view.update(vcx, |v, _| {
            let mut p: alacritty_terminal::vte::ansi::Processor =
                alacritty_terminal::vte::ansi::Processor::new();
            let hard = format!("{url}\r\n{}\r\n{}\r\n", &url[..cols], &url[cols..]);
            p.advance(&mut *v.term.lock(), hard.as_bytes());
        });
        vcx.run_until_parked();
        for (row, y) in [(2, 2.5), (4, 4.5)] {
            let at = bounds.origin + gpui::point(gpui::px(cw * 2.5), gpui::px(ch * y));
            vcx.simulate_mouse_move(at, None, gpui::Modifiers::secondary_key());
            let l = link(vcx).expect("⌘ over the wrapped URL's last row marks it");
            assert_eq!(l.target, Target::Url(url.clone()), "row {row}");
            assert_eq!(
                l.rows,
                [(Line(row - 1), 0..cols), (Line(row), 0..tail)],
                "row {row}"
            );
        }
    }

    #[test]
    fn indexed_palette_covers_all_256_without_panicking() {
        // The 256-color resolver is hit per visible cell; make sure every index maps to a
        // concrete RGB across the three regions (16 ANSI / 216 cube / 24 grayscale) with no
        // arithmetic panic (the cube/ramp math casts u8s).
        for i in 0u8..=255 {
            let _ = default_indexed(i);
        }
        // Cube corners: index 16 = origin (black), 231 = white max.
        assert_eq!(default_indexed(16), Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(
            default_indexed(231),
            Rgb {
                r: 255,
                g: 255,
                b: 255
            }
        );
        // Grayscale ramp is monotonic.
        assert!(default_indexed(232).r < default_indexed(255).r);
    }

    /// Perf guard (see CLAUDE.md "Performance regression tests"): find re-scans the whole
    /// buffer per keystroke / step, so a full 10k-line scrollback must scan fast. Also pins the
    /// query being literal (`a.b` isn't a regex) and smart-case (lowercase = any case).
    #[test]
    fn perf_find_scans_full_scrollback() {
        let mut term = Term::new(
            Config::default(),
            &TermSize::new(120, 40),
            alacritty_terminal::event::VoidListener,
        );
        let mut parser: alacritty_terminal::vte::ansi::Processor =
            alacritty_terminal::vte::ansi::Processor::new();
        let mut out = String::new();
        for i in 0..10_000 {
            let tag = if i % 2 == 0 { "a.b" } else { "AxB" };
            out.push_str(&format!(
                "line {i} {tag} the quick brown fox jumps over\r\n"
            ));
        }
        parser.advance(&mut term, out.as_bytes());
        let count = |q: &str, term: &Term<_>| {
            let mut re = RegexSearch::new(&literal_regex(q)).unwrap();
            scan_all(term, &mut re, false).len()
        };
        let t0 = Instant::now();
        let fox = count("fox", &term);
        let took = t0.elapsed();
        // 10k written, minus the lines scrolled past the 10k-line history cap.
        assert!(fox > 9_900, "{fox}");
        assert!(
            took < Duration::from_secs(2),
            "full-buffer find took {took:?}"
        );
        assert_eq!(count("a.b", &term), fox / 2 + fox % 2, "a.b is literal");
        assert_eq!(count("axb", &term), fox / 2, "lowercase matches AxB");
        assert_eq!(count("AXB", &term), 0, "uppercase is case-sensitive");
    }

    /// A find's current match follows output up the scrollback, and is gone once the
    /// scrollback is cleared — even from a scrolled-back view, whose offset drops with it.
    #[test]
    fn find_match_follows_output_and_goes_with_a_clear() {
        let mut term = Term::new(
            Config::default(),
            &TermSize::new(40, 5),
            alacritty_terminal::event::VoidListener,
        );
        let mut parser: alacritty_terminal::vte::ansi::Processor =
            alacritty_terminal::vte::ansi::Processor::new();
        let mut re = RegexSearch::new(&literal_regex("needle")).unwrap();
        parser.advance(&mut term, b"needle\r\n");
        let m = scan_all(&term, &mut re, false).remove(0);
        let cur = (m, term.grid().history_size(), 0);
        parser.advance(&mut term, b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n");
        let now = shifted(&term, &cur).unwrap();
        assert_eq!(now, scan_all(&term, &mut re, false)[0]);
        term.scroll_display(Scroll::Delta(3));
        let cur = (now, term.grid().history_size(), 3);
        // What `clear` sends.
        parser.advance(&mut term, b"\x1b[H\x1b[2J\x1b[3J");
        assert_eq!(shifted(&term, &cur), None);
    }

    /// A headless terminal that has been sent `bytes`.
    fn term_with(
        cols: usize,
        rows: usize,
        bytes: &[u8],
    ) -> Term<alacritty_terminal::event::VoidListener> {
        let mut term = Term::new(
            Config::default(),
            &TermSize::new(cols, rows),
            alacritty_terminal::event::VoidListener,
        );
        let mut parser: alacritty_terminal::vte::ansi::Processor =
            alacritty_terminal::vte::ansi::Processor::new();
        parser.advance(&mut term, bytes);
        term
    }

    /// Your prompts are found the way Claude Code echoes them — "❯ " on a tint, a long one
    /// wrapping onto indented rows — but not a shell's "❯" prompt or Claude's input box; and
    /// ⌘↑ / ⌘↓ step through them, a row of air above each.
    #[test]
    fn prompts_are_found_and_stepped_through() {
        let tint = "\x1b[48;2;55;55;55m";
        let mut out = String::from("❯ claude\r\n\r\n");
        out.push_str(&format!(
            "{tint}❯ first, long enough to\r\n  wrap\x1b[49m\r\n\r\n"
        ));
        for i in 0..30 {
            out.push_str(&format!("⏺ reply {i}\r\n"));
        }
        out.push_str(&format!("\r\n{tint}❯ second\x1b[49m\r\n\r\n"));
        for i in 0..20 {
            out.push_str(&format!("⏺ more {i}\r\n"));
        }
        out.push_str("────\r\n❯\u{a0}\r\n────");
        let term = term_with(40, 10, out.as_bytes());

        let prompts = prompt_lines(&term);
        assert_eq!(prompts.len(), 2, "{prompts:?}");
        let (first, second) = (prompts[0], prompts[1]);
        assert_eq!(prompt_text(&term, second), "second");
        assert_eq!(last_prompt(&term), Some(second));
        // The wrapped row is part of the prompt, even with the view's top on it.
        let wrap = Line(first.0 + 1);
        let rows: Vec<bool> = prompt_rows(&term, first, 3)
            .iter()
            .map(Option::is_some)
            .collect();
        assert_eq!(rows, [true, true, false]);
        assert!(prompt_rows(&term, wrap, 1)[0].is_some());

        // From the live screen: up to the second, the first, then no further.
        let (a, b) = (first.0 - 1, second.0 - 1);
        assert_eq!(prompt_jump(&prompts, 0, true), Some(b));
        assert_eq!(prompt_jump(&prompts, b, true), Some(a));
        assert_eq!(prompt_jump(&prompts, a, true), None);
        assert_eq!(prompt_jump(&prompts, a, false), Some(b));
        assert_eq!(prompt_jump(&prompts, b, false), None);
        // The pill names where ⌘↑ goes next, so a click on it steps back the same way.
        assert_eq!(prompt_before(&term, Line(0)), Some(second));
        assert_eq!(prompt_before(&term, Line(b)), Some(first));
        assert_eq!(prompt_before(&term, Line(a)), None);
    }

    /// An agent tab's find keeps to the messages you sent, down to their last wrapped row: not
    /// the reply, nor the draft in Claude's box.
    #[test]
    fn find_in_your_messages_leaves_out_the_replies() {
        let term = term_with(
            40,
            10,
            "\x1b[48;2;55;55;55m❯ a pebble, and then\r\n  a pebble\x1b[49m\r\n\r\n\
             ⏺ which pebble?\r\n\r\n────\r\n❯\u{a0}pebble\r\n────"
                .as_bytes(),
        );
        let mut re = RegexSearch::new(&literal_regex("pebble")).unwrap();
        let mut rows = |mine| -> Vec<i32> {
            let found = scan_all(&term, &mut re, mine);
            found.iter().map(|m| m.start().line.0).collect()
        };
        assert_eq!(rows(true), [0, 1]);
        assert_eq!(rows(false), [0, 1, 3, 6]);
    }

    /// ⌘K in Claude Code clears everything it has written above its input box — scrollback
    /// too — and leaves the box, your draft and its status rows; where there's no box (here a
    /// shell's "❯" prompt under a rule) it clears nothing.
    #[test]
    fn clearing_claude_keeps_only_its_input_box() {
        let rows = |term: &Term<_>| -> Vec<String> {
            (0..8)
                .map(|l| {
                    let row = &term.grid()[Line(l)];
                    (0..term.columns())
                        .map(|c| row[Column(c)].c)
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect()
        };
        let mut out = String::new();
        for i in 0..30 {
            out.push_str(&format!("⏺ reply {i}\r\n"));
        }
        out.push_str("\x1b[48;2;55;55;55m❯ a prompt\x1b[49m\r\n⏺ its answer\r\n");
        out.push_str("────\r\n❯\u{a0}my draft\r\n────\r\n  ⏵⏵ auto mode on");
        let mut term = term_with(40, 8, out.as_bytes());
        assert!(clear_above_claude_box(&mut term));
        assert_eq!(term.grid().history_size(), 0, "the scrollback goes too");
        assert_eq!(
            rows(&term),
            [
                "",
                "",
                "",
                "",
                "────",
                "❯\u{a0}my draft",
                "────",
                "  ⏵⏵ auto mode on"
            ]
        );

        let shell = "────\r\n❯ ls\r\nfile\r\n❯ ";
        let mut term = term_with(40, 8, shell.as_bytes());
        let before = rows(&term);
        assert!(!clear_above_claude_box(&mut term));
        assert_eq!(rows(&term), before);
    }

    /// What `selected_text` makes of a drag from `from` to `to` (column, row) over `rows`.
    fn copied(cols: usize, rows: &[&str], from: (usize, i32), to: (usize, i32)) -> String {
        let mut term = term_with(cols, rows.len() + 1, rows.join("\r\n").as_bytes());
        let at = |(col, row)| GridPoint::new(Line(row), Column(col));
        let mut selection = Selection::new(SelectionType::Simple, at(from), Side::Left);
        selection.update(at(to), Side::Right);
        term.selection = Some(selection);
        selected_text(&term).unwrap()
    }

    /// A quote in Claude Code's reply is copied as the text it quotes: no bars, no indent, and
    /// the lines Claude broke at the pane's edge whole again — but not two list items, or two
    /// short lines, run together.
    #[test]
    fn a_quote_in_claudes_reply_is_copied_as_its_text() {
        let rows = [
            "⏺ Yes, send it:",
            "",
            "  ▎ Both are live. For you:",
            "  ▎",
            "  ▎ 1. Merge number twenty-two",
            "  ▎ 2. On the limit, is it per",
            "  ▎ keyword or per half?",
            "  ▎ 3. Bye.",
            "",
            "  Then a reply that goes past",
            "  the edge:",
            "  - an item that also wraps in",
            "    the pane",
        ];
        let quote = "Both are live. For you:\n\n1. Merge number twenty-two\n\
                     2. On the limit, is it per keyword or per half?\n3. Bye.";
        // From its first letter, from the gap before it, and from the edge of the pane.
        for col in [4, 3, 0] {
            assert_eq!(copied(30, &rows, (col, 2), (29, 7)), quote, "from {col}");
        }
        assert_eq!(
            copied(30, &rows, (0, 9), (29, 12)),
            "Then a reply that goes past the edge:\n- an item that also wraps in the pane"
        );
    }

    /// Copying keeps what isn't Claude's layout: code's own lines and indents, a table's
    /// borders, a word cut at the edge as one word — and, outside a reply, every column.
    #[test]
    fn copying_leaves_code_tables_and_other_output_alone() {
        let code = [
            "⏺ Run:",
            "",
            "  fn main() {",
            "      let a = first(1);",
            "      let b = second(2);",
            "  }",
        ];
        assert_eq!(
            copied(24, &code, (0, 2), (23, 5)),
            "fn main() {\n    let a = first(1);\n    let b = second(2);\n}"
        );
        let table = ["⏺ So:", "  │ one │ two    │", "  │ six │ seven  │"];
        assert_eq!(
            copied(18, &table, (0, 1), (17, 2)),
            "│ one │ two    │\n│ six │ seven  │"
        );
        let url = ["⏺ See", "  https://a.test/one/", "  two/three/four now"];
        assert_eq!(
            copied(21, &url, (2, 1), (20, 2)),
            "https://a.test/one/two/three/four now"
        );
        let tool = ["⏺ Bash(cat f)", "  ⎿  ▎ one two", "     three", "$ cat f"];
        assert_eq!(
            copied(14, &tool, (0, 1), (13, 3)),
            "  ⎿  ▎ one two\n     three\n$ cat f"
        );
    }

    /// Perf guard (see CLAUDE.md "Performance regression tests"): every frame finds the
    /// prompts on screen and every render looks for your last one — through a full 10k-line
    /// scrollback when there's none.
    #[test]
    fn perf_prompt_scan_full_scrollback() {
        let mut out = String::new();
        for i in 0..10_000 {
            out.push_str(&format!("line {i} the quick brown fox jumps over\r\n"));
        }
        let term = term_with(120, 40, out.as_bytes());
        let t0 = Instant::now();
        assert_eq!(last_prompt(&term), None);
        assert_eq!(prompt_before(&term, Line(0)), None);
        assert!(prompt_lines(&term).is_empty());
        let top = term.topmost_line();
        assert!(prompt_rows(&term, top, 40).iter().all(Option::is_none));
        let took = t0.elapsed();
        assert!(took < Duration::from_secs(2), "prompt scan took {took:?}");
    }

    #[test]
    fn link_in_finds_urls_and_file_paths_under_the_column() {
        let at = |line: &str, col| {
            let chars: Vec<char> = line.chars().collect();
            link_in(&[(&chars, false)], 0, col, &mut |_| false).map(|(mut p, t)| (p.remove(0).1, t))
        };
        let url = |u: &str| Target::Url(u.to_string());
        let file = |p: &str, line| Target::File {
            path: PathBuf::from(p),
            line,
        };
        let line = "see https://example.com/path. and clang++ next";
        // Inside the URL → it and its span, the trailing period left out.
        assert_eq!(at(line, 10), Some((4..28, url("https://example.com/path"))));
        assert_eq!(at(line, 0), None);
        assert_eq!(at(line, 35), None);
        // Markdown's brackets around a URL aren't part of it.
        assert_eq!(
            at("(https://x.com/a).", 3),
            Some((1..16, url("https://x.com/a")))
        );
        // An absolute path, with the line (and column) Claude points at.
        assert_eq!(
            at("edit /Users/k/src/main.rs:42:7, then", 8),
            Some((5..30, file("/Users/k/src/main.rs", Some(42))))
        );
        // Inside a tool call's brackets.
        assert_eq!(
            at("Read(/tmp/a/b.rs)", 7),
            Some((5..16, file("/tmp/a/b.rs", None)))
        );
        // A slash command or a lone root dir isn't a path; nor is a relative one.
        assert_eq!(at("run /compact now", 6), None);
        assert_eq!(at("and/or src/a.rs", 9), None);
        // `~/` is home.
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(
            at("sh ~/x.sh", 4).map(|(_, t)| t),
            Some(Target::File {
                path: home.join("x.sh"),
                line: None
            })
        );
    }

    /// A link that runs over a row's edge is taken whole — wrapped by the terminal, or broken
    /// by an app's newline — but a line of text under a URL that just reached the edge isn't.
    #[test]
    fn link_in_joins_a_link_wrapped_onto_more_rows() {
        // Rows of `rows`, each padded to a 20-column grid; `true` = the terminal wrapped it.
        let grid = |rows: &[(&str, bool)]| -> Vec<(Vec<char>, bool)> {
            rows.iter()
                .map(|(r, w)| (format!("{r:<20}").chars().collect(), *w))
                .collect()
        };
        let at = |rows: &[(Vec<char>, bool)], row, col| {
            let scan: Vec<(&[char], bool)> = rows.iter().map(|(c, w)| (&c[..], *w)).collect();
            link_in(&scan, row, col, &mut |_| false)
        };
        let url = |u: &str| Target::Url(u.to_string());

        // The terminal's wrap: taken from either row.
        let soft = grid(&[("see https://x.com/ab", true), ("c/d. ok", false)]);
        let whole = (vec![(0, 4..20), (1, 0..3)], url("https://x.com/abc/d"));
        assert_eq!(at(&soft, 0, 6), Some(whole.clone()));
        assert_eq!(at(&soft, 1, 1), Some(whole));

        // An app's newline at the edge, over three rows: the URL and every row of it.
        let hard = grid(&[
            ("https://x.com/a?b=c.", false),
            ("d%2Fe+user%3Aplugins", false),
            ("&s=Z", false),
        ]);
        assert_eq!(
            at(&hard, 2, 1),
            Some((
                vec![(0, 0..20), (1, 0..20), (2, 0..4)],
                url("https://x.com/a?b=c.d%2Fe+user%3Aplugins&s=Z")
            ))
        );
        // Set in under a reply's gutter, no further than where it began.
        let indented = grid(&[("⏺ https://x.com/abcd", false), ("  efg", false)]);
        assert_eq!(
            at(&indented, 1, 3).map(|(_, t)| t),
            Some(url("https://x.com/abcdefg"))
        );

        // Prose wrapped under a URL that reached the edge, or text set in further than the
        // URL began, isn't more of it.
        for next in ["and more words", "    tail"] {
            let rows = grid(&[("https://x.com/abcdef", false), (next, false)]);
            assert_eq!(
                at(&rows, 0, 3).map(|(_, t)| t),
                Some(url("https://x.com/abcdef"))
            );
            assert_eq!(at(&rows, 1, 5), None, "{next:?}");
        }
    }

    /// A file path an app broke short of the grid's edge — printed when the pane was
    /// narrower — is taken whole when the path the rows spell is on disk, and left as it was
    /// when it isn't: a path with a word under it looks just the same.
    #[test]
    fn link_in_joins_a_path_broken_short_of_the_edge_when_its_on_disk() {
        let rows: Vec<Vec<char>> = [
            "  /tmp/shots/all-cha",
            "  nges.png",
            "",
            "  - /tmp/shots",
            "    /vo-hero.png — see https://x.com/a",
            "  /tmp/shots/a",
            "  bcdefghijklm",
            "  n.png",
        ]
        .iter()
        .map(|r| format!("{r:<60}").chars().collect())
        .collect();
        let scan: Vec<(&[char], bool)> = rows.iter().map(|r| (&r[..], false)).collect();
        let there = [
            "/tmp/shots/all-changes.png",
            "/tmp/shots",
            "/tmp/shots/vo-hero.png",
            "/tmp/shots/abcdefghijklmn.png",
        ];
        let at =
            |row, col, disk: bool| link_in(&scan, row, col, &mut |p| disk && there.contains(&p));
        let file = |p: &str| Target::File {
            path: PathBuf::from(p),
            line: None,
        };

        // Mid-word, from either row.
        let whole = (vec![(0, 2..20), (1, 2..10)], file(there[0]));
        assert_eq!(at(0, 5, true), Some(whole.clone()));
        assert_eq!(at(1, 4, true), Some(whole));
        // At a `/`, where each half reads as a path of its own, and with text after it —
        // whose own link is still one.
        assert_eq!(
            at(4, 6, true),
            Some((vec![(3, 4..14), (4, 4..16)], file(there[2])))
        );
        assert_eq!(
            at(4, 30, true).map(|(_, t)| t),
            Some(Target::Url("https://x.com/a".into()))
        );
        // Over three rows.
        assert_eq!(at(7, 3, true).map(|(_, t)| t), Some(file(there[3])));

        // Not on disk: the rows stay apart.
        assert_eq!(
            at(0, 5, false).map(|(_, t)| t),
            Some(file("/tmp/shots/all-cha"))
        );
        assert_eq!(at(1, 4, false), None);
    }

    /// A path with spaces in its name (#278) is taken whole when the disk has it — the longest
    /// one the words after it spell, past shorter ones that aren't there — while a path that's
    /// there with prose after it stays itself.
    #[test]
    fn link_in_follows_a_path_through_the_spaces_in_its_name() {
        let at = |line: &str, col, there: &[&str]| {
            let chars: Vec<char> = line.chars().collect();
            link_in(&[(&chars, false)], 0, col, &mut |p| there.contains(&p))
                .map(|(mut p, t)| (p.remove(0).1, t))
        };
        let file = |p: &str| Target::File {
            path: PathBuf::from(p),
            line: None,
        };
        let app =
            "/Applications/Utilities/Adobe Creative Cloud/Utils/Creative Cloud Uninstaller.app";
        let line = format!("use {app}. Or ask IT");
        let whole = Some((4..4 + app.len(), file(app)));
        // From its first word or its last, the period after it left out.
        assert_eq!(at(&line, 6, &[app]), whole);
        assert_eq!(at(&line, 4 + app.len() - 3, &[app]), whole);
        // Not on disk: it ends at the first blank, as any path does.
        assert_eq!(
            at(&line, 6, &[]),
            Some((4..33, file("/Applications/Utilities/Adobe")))
        );
        let prose = "/tmp/a/b.rs is it";
        assert_eq!(
            at(prose, 3, &["/tmp/a/b.rs", "/tmp/a/b.rs is"]),
            Some((0..11, file("/tmp/a/b.rs")))
        );
        // A shell's escaped spaces.
        let escaped = r"open /tmp/my\ dir/x";
        assert_eq!(
            at(escaped, 7, &[r"/tmp/my\ dir/x"]),
            Some((5..19, file("/tmp/my dir/x")))
        );
    }

    /// Every drawn row is scanned for links each frame (see `prepaint`), joined onto the
    /// next where one runs over its edge; a screenful of long link-heavy rows, then one of a
    /// single URL an app broke down every row, then one of paths broken short of the edge,
    /// must stay cheap. Loose budget on purpose — see CLAUDE.md.
    #[test]
    fn perf_row_links() {
        let busy: Vec<char> = "see https://x.com/o/r/pull/491, (/Users/k/src/a.rs:42). a/b "
            .repeat(8)
            .chars()
            .collect();
        let first: Vec<char> = format!("https://x.com/{}", "a".repeat(busy.len() - 14))
            .chars()
            .collect();
        let more = vec!['b'; busy.len()];
        let mut rows: Vec<(&[char], bool)> = vec![(&busy, false); 60];
        rows.push((&first, false));
        rows.extend(vec![(&more[..], false); 59]);
        let short: Vec<char> = format!("{:<480}", "  /Users/k/src/long-na")
            .chars()
            .collect();
        let tail: Vec<char> = format!("{:<480}", "  me.rs and more").chars().collect();
        for _ in 0..30 {
            rows.extend([(&short[..], false), (&tail[..], false)]);
        }
        let t0 = Instant::now();
        let mut n = 0;
        for _ in 0..1_000 {
            n += row_links(&rows, &mut |p| p.ends_with("long-name.rs")).len();
        }
        let took = t0.elapsed();
        assert_eq!(n, 1_000 * (60 * 16 + 1 + 30));
        assert!(took < Duration::from_secs(2), "link scan took {took:?}");
    }

    fn dropped(ps: &[&str]) -> String {
        shell_quoted(&ps.iter().map(PathBuf::from).collect::<Vec<_>>())
    }

    /// A name the tty or line editor would act on types nothing, on every OS: Ctrl-C then a
    /// command and CR, and an early end of bracketed paste (ESC and C1 CSI forms).
    #[test]
    fn dropped_paths_with_control_chars_type_nothing() {
        let crafted = [
            "/tmp/a\x03cmd\r.png",
            "/tmp/b\x1b[201~.png",
            "/tmp/c\u{9b}201~.png",
        ];
        assert_eq!(dropped(&crafted), "");
        let mixed = dropped(&["/tmp/a.png", crafted[0], crafted[1], "/tmp/b.png"]);
        assert!(!mixed.contains(char::is_control), "{mixed:?}");
        assert!(
            mixed.contains("a.png") && mixed.contains("b.png"),
            "{mixed:?}"
        );
    }

    /// A non-UTF-8 name types nothing (a lossy copy would point at no file).
    #[cfg(unix)]
    #[test]
    fn dropped_non_utf8_path_types_nothing() {
        use std::os::unix::ffi::OsStrExt;
        let latin1 = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/caf\xe9.png"));
        assert_eq!(shell_quoted(&[latin1]), "");
    }

    /// Dropped paths are typed in as one shell word each, whatever printable characters they hold.
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn dropped_paths_are_single_quoted_shell_words() {
        assert_eq!(dropped(&[]), "");
        assert_eq!(dropped(&["/tmp/shot.png"]), "'/tmp/shot.png' ");
        assert_eq!(
            dropped(&["/tmp/My Shots/a b.png"]),
            "'/tmp/My Shots/a b.png' "
        );
        assert_eq!(dropped(&["/tmp/it's.png"]), r"'/tmp/it'\''s.png' ");
        assert_eq!(dropped(&["/tmp/café 日本.png"]), "'/tmp/café 日本.png' ");
        assert_eq!(dropped(&[r"/tmp/a\b"]), r"'/tmp/a'\\'b' ");
        let all = [
            "/a",
            "/My Shots/b c.png",
            "/it's",
            "/\"$HOME\" `x` \\y",
            "/café 日本.png",
            // Would end fish's quote early: a trailing `\`, and `\` before a `'`.
            "/ends\\",
            "/b\\'; echo pwned; echo \\",
        ];
        // A POSIX shell, and fish where installed (CI's Linux job has it), reads each back as
        // exactly the path, nothing expanded or run.
        #[cfg(unix)]
        for shell in ["sh", "fish"] {
            let Ok(out) = std::process::Command::new(shell)
                .arg("-c")
                .arg(format!("printf '%s\\n' {}", dropped(&all)))
                .output()
            else {
                assert_ne!(shell, "sh", "sh is always there");
                continue;
            };
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                all.join("\n") + "\n",
                "{shell}"
            );
        }
    }

    /// cmd.exe doesn't quote with `'`, so on Windows each path is double-quoted.
    #[cfg(target_os = "windows")]
    #[test]
    fn dropped_paths_are_double_quoted_on_windows() {
        assert_eq!(dropped(&[]), "");
        assert_eq!(dropped(&[r"C:\shot.png"]), "\"C:\\shot.png\" ");
        assert_eq!(
            dropped(&[r"C:\My Shots\it's.png", r"C:\café 日本.png"]),
            "\"C:\\My Shots\\it's.png\" \"C:\\café 日本.png\" "
        );
    }

    #[test]
    fn named_foreground_uses_caller_default() {
        let colors = alacritty_terminal::term::color::Colors::default();
        let def: Hsla = gpui::rgb(0x123456).into();
        assert_eq!(
            resolve(
                AnsiColor::Named(NamedColor::Foreground),
                def,
                &colors,
                &ANSI_PALETTE
            ),
            def
        );
        // Default background resolves to None (not painted).
        assert!(resolve_opt(
            AnsiColor::Named(NamedColor::Background),
            &colors,
            &ANSI_PALETTE
        )
        .is_none());
    }

    /// Terminal = Kyde (no look set): exactly the theme's colours and Kyde's own palette, as
    /// the terminal drew before the Terminal choice existed.
    #[test]
    fn kydes_terminal_keeps_the_themes_colours() {
        for (_, t) in theme::Theme::presets() {
            let c = TermColors::of(&t, &theme::TerminalLook::default());
            let hsla = |c: kyde_color::Color| -> Hsla { c.into() };
            assert_eq!(c.fg, hsla(t.text));
            assert_eq!(c.bg, hsla(t.main_bg));
            assert_eq!(c.cursor, hsla(t.primary));
            assert_eq!(c.ansi, ANSI_PALETTE);
            assert_eq!((c.bold, c.cursor_text), (None, None));
        }
    }

    /// Your terminal: black, silver text and the VGA palette, the cursor still Kyde's; named
    /// and indexed colours both take the look's palette, the cube above 15 stays standard.
    #[test]
    fn your_terminal_draws_with_its_own_colours() {
        let rgb = |hex: u32| kyde_color::Color::rgb(hex);
        let vga = [
            0x000000, 0x800000, 0x008000, 0x808000, 0x000080, 0x800080, 0x008080, 0xC0C0C0,
            0x808080, 0xFF0000, 0x00FF00, 0xFFFF00, 0x0000FF, 0xFF00FF, 0x00FFFF, 0xFFFFFF,
        ];
        let look = theme::TerminalLook {
            background: Some(rgb(0x000000)),
            foreground: Some(rgb(0xC0C0C0)),
            ansi: vga.map(|c| Some(rgb(c))),
            ..theme::TerminalLook::default()
        };
        let t = theme::Theme::default();
        let c = TermColors::of(&t, &look);
        assert_eq!(c.bg, gpui::rgb(0x000000).into());
        assert_eq!(c.fg, gpui::rgb(0xC0C0C0).into());
        assert_eq!(c.cursor, Hsla::from(t.primary));
        let colors = alacritty_terminal::term::color::Colors::default();
        let default = c.fg;
        assert_eq!(
            resolve(
                AnsiColor::Named(NamedColor::Blue),
                default,
                &colors,
                &c.ansi
            ),
            gpui::rgb(0x000080).into()
        );
        assert_eq!(
            resolve(AnsiColor::Indexed(9), default, &colors, &c.ansi),
            gpui::rgb(0xFF0000).into()
        );
        assert_eq!(
            resolve(AnsiColor::Indexed(16), default, &colors, &c.ansi),
            rgb_to_hsla(default_indexed(16))
        );
        // A slot the look leaves unset keeps Kyde's.
        let partial = theme::TerminalLook {
            ansi: [None; 16],
            ..look
        };
        assert_eq!(TermColors::of(&t, &partial).ansi, ANSI_PALETTE);
    }

    #[test]
    fn key_bytes_translates_named_keys_and_control() {
        // Backspace = DEL (0x7f) — the byte a Unix shell expects (the thing the user hit).
        assert_eq!(key_bytes("backspace", false, None), Some(vec![0x7f]));
        assert_eq!(key_bytes("enter", false, None), Some(b"\r".to_vec()));
        assert_eq!(key_bytes("tab", false, None), Some(b"\t".to_vec()));
        assert_eq!(key_bytes("escape", false, None), Some(vec![0x1b]));
        // Arrows = CSI sequences (Up/Down drive shell history).
        assert_eq!(key_bytes("up", false, None), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_bytes("down", false, None), Some(b"\x1b[B".to_vec()));
        assert_eq!(key_bytes("left", false, None), Some(b"\x1b[D".to_vec()));
        assert_eq!(key_bytes("right", false, None), Some(b"\x1b[C".to_vec()));
        // Ctrl-C = 0x03 (SIGINT), Ctrl-D = 0x04 (EOF → shell exits → tab closes), Ctrl-A = 0x01.
        assert_eq!(key_bytes("c", true, Some("c")), Some(vec![0x03]));
        assert_eq!(key_bytes("d", true, Some("d")), Some(vec![0x04]));
        assert_eq!(key_bytes("a", true, Some("a")), Some(vec![0x01]));
        // Plain typed char falls through to key_char; an unknown key with no char → None.
        assert_eq!(key_bytes("a", false, Some("a")), Some(b"a".to_vec()));
        assert_eq!(key_bytes("f5", false, None), None);
    }

    /// Claude's input box, drawn the way a real session draws it: a greyed suggestion with the
    /// cursor parked before it is one, ending after its text; the same words typed are not.
    #[test]
    fn claude_prompt_suggestion_is_the_dim_text_under_the_cursor() {
        use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
        let box_with = |text: &str| {
            let mut term = Term::new(
                Config::default(),
                &TermSize::new(40, 4),
                alacritty_terminal::event::VoidListener,
            );
            let bytes = format!("\r\n\u{276f}\u{a0}{text}\r\n\u{2500}\u{2500}\r\x1b[2C\x1b[1A");
            Processor::<StdSyncHandler>::new().advance(&mut term, bytes.as_bytes());
            prompt_suggestion(&term)
        };
        assert_eq!(
            box_with("\x1b[2myes commit it\x1b[22m"),
            Some(("yes commit it".into(), GridPoint::new(Line(1), Column(15))))
        );
        assert_eq!(box_with("yes commit it"), None);
    }

    /// What the AI checks read of a tab leaves Claude's suggestion out — it was never sent —
    /// and keeps the same words when you typed them.
    #[test]
    fn tail_text_leaves_out_claude_prompt_suggestion() {
        let tail = |text: &str| {
            let bytes =
                format!("All done.\r\n\u{276f}\u{a0}{text}\r\n\u{2500}\u{2500}\r\x1b[2C\x1b[1A");
            tail_text(&term_with(40, 4, bytes.as_bytes()), 4)
        };
        assert_eq!(
            tail("\x1b[2mwatch the deploy\x1b[22m"),
            "All done.\n\u{276f}\n\u{2500}\u{2500}"
        );
        assert_eq!(
            tail("watch the deploy"),
            "All done.\n\u{276f}\u{a0}watch the deploy\n\u{2500}\u{2500}"
        );
    }

    /// Enter on a suggestion sends it, as it would typed text — Claude alone submits nothing.
    /// Backspace clears it whole rather than taking it and deleting its last character.
    #[test]
    fn keys_on_claude_prompt_suggestion() {
        assert_eq!(on_suggestion(b"\r"), Some(OnSuggestion::Accept));
        assert_eq!(on_suggestion(&[0x7f]), Some(OnSuggestion::Clear));
        assert_eq!(on_suggestion(b"\x1b"), None);
    }
}

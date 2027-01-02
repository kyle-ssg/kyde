#!/usr/bin/env bash
#
# Regenerate every screenshot referenced in README.md by launching the real Kyde app in
# each documented UI state and capturing its window with macOS `screencapture`.
#
#   ./scripts/screenshots.sh            # all shots, release build
#   ./scripts/screenshots.sh git-diff   # one shot by name
#   PROFILE=debug ./scripts/screenshots.sh
#
# The README / site hero is a collage of agents-actions.png, git-diff.png and merge.png:
# after retaking any of them, rebuild it with `python3 scripts/hero.py`.
#
# How it works: the app reads KYDE_SHOT=<name> at launch (see apply_shot in src/main.rs) and
# drives itself straight into the right view. We run it against THIS repo under a throwaway
# XDG_CONFIG_HOME (so the user's real ~/.config/kyde is untouched), find its window via
# scripts/winid.swift, screencapture it, then kill it.
#
# REQUIREMENT: the terminal running this needs macOS Screen Recording permission
# (System Settings → Privacy & Security → Screen Recording), or screencapture silently
# produces black/empty images.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
export PATH="$HOME/.cargo/bin:$PATH"

DEST="$ROOT/assets/screenshots"
WINID="$ROOT/scripts/winid.swift"
FIX="$ROOT/target/shot-fixtures"
LOCK="$FIX/package-lock.json"
CFG_ROOT="$(mktemp -d)"
CFG="$CFG_ROOT/config"
# Throwaway DATA dir too: the local-history shot seeds snapshots via the store, which
# lives under XDG_DATA_HOME — never let a shot write into the user's real history.
DATA="$CFG_ROOT/data"
PROFILE="${PROFILE:-release}"
# Shots land here first and are copied into $DEST at the end: writing straight into the repo
# being photographed would dirty its tree mid-run, and every later shot would then show
# those files as changes (the title-bar Commit count, the Commit view).
OUT="$CFG_ROOT/shots"
mkdir -p "$OUT"

# Throwaway config: seed a keymap so first-run onboarding doesn't cover the shot.
mkdir -p "$CFG/kyde"
printf '{\n  "preset": "webstorm",\n  "overrides": {}\n}\n' > "$CFG/kyde/keymap.json"

# `region`-mode shots grab raw screen pixels in the window's rect, so the Dock OR any other
# app window overlapping that rect (your terminal, editor, …) lands in the shot. Defend on two
# fronts: (1) auto-hide the Dock, (2) hide every other app and bring Kyde frontmost before each
# capture (see `focus_only_kyde`). Both are restored on exit (incl. error / Ctrl-C).
DOCK_AUTOHIDE_WAS="$(osascript -e 'tell application "System Events" to get autohide of dock preferences' 2>/dev/null || echo true)"
osascript -e 'tell application "System Events" to set autohide of dock preferences to true' >/dev/null 2>&1 || true
# Apps visible right now → restore exactly these (un-hide) when we're done.
PRIOR_VISIBLE="$(osascript -e 'tell application "System Events" to get name of (every process whose visible is true and background only is false)' 2>/dev/null || true)"
cleanup() {
    # Copy whatever was captured (even on a failed / interrupted run) into the repo.
    if ls "$OUT"/* >/dev/null 2>&1; then
        cp "$OUT"/* "$DEST"/
        echo "==> copied $(ls "$OUT" | wc -l | tr -d ' ') shot(s) into $DEST"
    fi
    rm -rf "$CFG_ROOT"
    osascript -e "tell application \"System Events\" to set autohide of dock preferences to $DOCK_AUTOHIDE_WAS" >/dev/null 2>&1 || true
    if [ -n "${PRIOR_VISIBLE:-}" ]; then
        local oldIFS="$IFS"; IFS=','
        for app in $PRIOR_VISIBLE; do
            app="${app# }" # AppleScript joins names with ", " → trim the leading space
            osascript -e "tell application \"System Events\" to set visible of (every process whose name is \"$app\") to true" >/dev/null 2>&1 || true
        done
        IFS="$oldIFS"
    fi
}
trap cleanup EXIT

# Bring Kyde (its own pid) frontmost and hide every other foreground app, so a region grab
# can only ever contain Kyde's windows over the empty desktop. Kyde keeps BOTH its windows
# (main + modal) — they share the process, which stays frontmost.
focus_only_kyde() {
    local pid="$1"
    osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $pid) to true" >/dev/null 2>&1 || true
    osascript -e 'tell application "System Events" to set visible of (every process whose visible is true and frontmost is false and background only is false) to false' >/dev/null 2>&1 || true
}

echo "==> building ($PROFILE)"
# SHOT_CARGO_FLAGS: extra flags, e.g. "--features gpui/runtime_shaders" on a machine without
# Apple's Metal Toolchain.
if [ "$PROFILE" = release ]; then
    cargo build --release ${SHOT_CARGO_FLAGS:-} >/dev/null
    BIN="$ROOT/target/release/kyde"
else
    cargo build ${SHOT_CARGO_FLAGS:-} >/dev/null
    BIN="$ROOT/target/debug/kyde"
fi

# Only the (manual) `fps` shot uses the big package-lock fixture; skip it for the automated set.
if [ "${1:-all}" = fps ]; then
    echo "==> generating FPS fixture"
    mkdir -p "$FIX"
    python3 "$ROOT/scripts/gen_lock.py" "$LOCK" 37000 >/dev/null
    LOCK_REL="${LOCK#$ROOT/}"
fi

# git-diff fixture: a CLONE of this real Kyde repo (committed HEAD → full real tree + history),
# with a working-tree diff so the git-diff / light shots render a genuine Kyde side-by-side diff
# — real paths, real Rust, syntax-highlighted — instead of a toy hello-world. Two changes:
#   1. a curated edit to crates/kyde-ui/src/color.rs (the showcase the diff pane opens — one
#      in-place word change + one added line → exercises word-level highlight + the gutter), and
#   2. select.rs reverted to the commit before its last change → a second, real, zero-maintenance
#      diff so the changed-files list reads like real WIP.
# Passed to the shot via KYDE_SHOT_REPO; apply_shot opens it + selects color.rs.
case "${1:-all}" in
all | git-diff | light | rollback | find-diff)
    echo "==> generating git-diff fixture (clone of this repo)"
    # Clone into a dir literally named `kyde` so the commit tree's root row reads authentically.
    DIFF_REPO="$FIX/kyde"
    rm -rf "$DIFF_REPO"
    mkdir -p "$FIX"
    git clone --quiet --no-hardlinks "$ROOT" "$DIFF_REPO"

    # 1. Curated showcase edit on a real, stable file.
    COLOR="$DIFF_REPO/crates/kyde-ui/src/color.rs"
    perl -0pi -e 's/Linearly interpolate/Smoothly interpolate/' "$COLOR"
    perl -0pi -e 's/(\n    let t = t\.clamp\(0\.0, 1\.0\);\n)/$1    let t = t * t * (3.0 - 2.0 * t); \/\/ smoothstep so the shimmer eases\n/' "$COLOR"
    if git -C "$DIFF_REPO" diff --quiet -- crates/kyde-ui/src/color.rs; then
        echo "    !! color.rs showcase edit did not apply (anchors moved?) — fix screenshots.sh" >&2
        exit 1
    fi

    # 2. A second, real diff: reproduce select.rs's most recent change as a working-tree edit.
    PREV_SELECT="$(git -C "$DIFF_REPO" log -n1 --skip=1 --format=%H -- crates/kyde-ui/src/select.rs)"
    [ -n "$PREV_SELECT" ] && git -C "$DIFF_REPO" checkout -q "$PREV_SELECT" -- crates/kyde-ui/src/select.rs
    ;;
esac

# merge fixture: another clone of this repo, with an IN-PROGRESS conflicted merge — a feature
# branch and the mainline both edit the same region of crates/kyde-ui/src/color.rs, then
# `git merge` runs and stops on the conflict. apply_shot opens the clone and pops the merge
# window over it (KYDE_SHOT_REPO): `merge-conflicts` = the conflicts list, `merge` = 3-pane.
case "${1:-all}" in
all | merge | merge-conflicts)
    echo "==> generating merge fixture (clone with a conflicted merge in progress)"
    MERGE_REPO="$FIX/kyde-merge"
    rm -rf "$MERGE_REPO"
    mkdir -p "$FIX"
    git clone --quiet --no-hardlinks "$ROOT" "$MERGE_REPO"
    git -C "$MERGE_REPO" config user.email "shot@example.com"
    git -C "$MERGE_REPO" config user.name "Kyde Screenshots"
    git -C "$MERGE_REPO" config commit.gpgsign false
    MCOLOR="$MERGE_REPO/crates/kyde-ui/src/color.rs"
    MAIN_BRANCH="$(git -C "$MERGE_REPO" symbolic-ref --short HEAD)"

    MTAB="$MERGE_REPO/crates/kyde-ui/src/tab.rs"
    MSTATS="$MERGE_REPO/crates/kyde-ui/src/stats.rs"

    # Feature branch: eased lerp (same recipe as the git-diff showcase edit) + a clean
    # EOF addition (exercises "apply non-conflicting"), a tab.rs edit (2nd conflict),
    # and stats.rs DELETED (a modified/deleted row in the conflicts list).
    git -C "$MERGE_REPO" checkout -qb feature/eased-lerp
    perl -0pi -e 's/Linearly interpolate/Smoothly interpolate/' "$MCOLOR"
    perl -0pi -e 's/(\n    let t = t\.clamp\(0\.0, 1\.0\);\n)/$1    let t = t * t * (3.0 - 2.0 * t); \/\/ smoothstep so the shimmer eases\n/' "$MCOLOR"
    printf '\n/// Convenience: the mid-point blend of two colours.\n#[must_use]\npub fn mid_rgb(a: u32, b: u32) -> gpui::Rgba {\n    lerp_rgb(a, b, 0.5)\n}\n' >> "$MCOLOR"
    sed -i '' '1s;^;// Segmented tab strip (feature: hover polish pass).\n;' "$MTAB"
    git -C "$MERGE_REPO" rm -q crates/kyde-ui/src/stats.rs
    git -C "$MERGE_REPO" commit -qam "feat: ease lerp with smoothstep; drop line-stats helper"

    # Mainline: different edits to the SAME regions → guaranteed conflicts, plus an
    # edit to the file the feature branch deleted (modify/delete).
    git -C "$MERGE_REPO" checkout -q "$MAIN_BRANCH"
    perl -0pi -e 's/Linearly interpolate/Linearly interpolate (inputs clamped)/' "$MCOLOR"
    perl -0pi -e 's/(\n    let t = t\.clamp\(0\.0, 1\.0\);\n)/$1    debug_assert!(t.is_finite());\n/' "$MCOLOR"
    sed -i '' '1s;^;// Segmented tab strip (main: keyboard-focus ring).\n;' "$MTAB"
    sed -i '' '1s;^;// Line stats: keep the compact form.\n;' "$MSTATS"
    git -C "$MERGE_REPO" commit -qam "docs: note clamping; assert finite t; stats note"

    # Start the merge — it must stop on the conflict and stay in progress.
    if git -C "$MERGE_REPO" merge --no-edit feature/eased-lerp >/dev/null 2>&1; then
        echo "    !! merge fixture did not conflict (anchors moved?) — fix screenshots.sh" >&2
        exit 1
    fi
    ;;
esac

# history fixture: a clone of this repo with a short feature branch merged back `--no-ff`, so
# the History log's graph shows a real branch + merge (main itself is squash-merged and draws
# as a single line). The branch edits crates/kyde-ui/src/color.rs in two commits while the
# mainline gets one commit of its own; apply_shot selects the branch's first commit.
case "${1:-all}" in
all | history)
    echo "==> generating history fixture (clone with a merged feature branch)"
    HIST_REPO="$FIX/kyde-history/kyde"
    rm -rf "$FIX/kyde-history"
    mkdir -p "$FIX/kyde-history"
    git clone --quiet --no-hardlinks "$ROOT" "$HIST_REPO"
    git -C "$HIST_REPO" config user.email "shot@example.com"
    git -C "$HIST_REPO" config user.name "Kyde Screenshots"
    git -C "$HIST_REPO" config commit.gpgsign false
    git -C "$HIST_REPO" checkout -qB main
    HCOLOR="$HIST_REPO/crates/kyde-ui/src/color.rs"
    HTAB="$HIST_REPO/crates/kyde-ui/src/tab.rs"
    git -C "$HIST_REPO" checkout -qb feature/eased-lerp
    perl -0pi -e 's/(\n    let t = t\.clamp\(0\.0, 1\.0\);\n)/$1    let t = t * t * (3.0 - 2.0 * t); \/\/ smoothstep so the shimmer eases\n/' "$HCOLOR"
    git -C "$HIST_REPO" commit -qam "feat: ease the shimmer lerp with smoothstep"
    perl -0pi -e 's/Linearly interpolate/Smoothly interpolate/' "$HCOLOR"
    git -C "$HIST_REPO" commit -qam "docs: describe the eased lerp"
    git -C "$HIST_REPO" checkout -q main
    sed -i '' '1s;^;// Segmented tab strip (keyboard-focus ring).\n;' "$HTAB"
    git -C "$HIST_REPO" commit -qam "chore: note the tab strip's focus ring"
    git -C "$HIST_REPO" merge -q --no-ff -m "Merge branch 'feature/eased-lerp'" feature/eased-lerp
    if git -C "$HIST_REPO" diff --quiet HEAD~1 HEAD -- crates/kyde-ui/src/color.rs; then
        echo "    !! history fixture edit did not apply (anchors moved?) — fix screenshots.sh" >&2
        exit 1
    fi
    ;;
esac

# agents fixture: a clone of this repo as the project, with four linked worktrees — two with
# uncommitted changes, one with a commit not yet pushed, one clean — so the rows carry real
# git badges. Their agents are scripts/shot-agent.sh, whose scene each folder name picks; the
# order here is the order apply_shot gives them their titles and dots.
case "${1:-all}" in
all | agents | agents-actions | agents-watching)
    echo "==> generating agents fixture (clone + four worktrees)"
    AG="$FIX/kyde-agents"
    rm -rf "$AG"
    mkdir -p "$AG"
    AGENTS_REPO="$AG/kyde"
    git clone --quiet --no-hardlinks "$ROOT" "$AGENTS_REPO"
    git -C "$AGENTS_REPO" config user.email "shot@example.com"
    git -C "$AGENTS_REPO" config user.name "Kyde Screenshots"
    git -C "$AGENTS_REPO" config commit.gpgsign false
    # On `main`: the rows and the agent's git log read like a normal checkout.
    git -C "$AGENTS_REPO" checkout -qB main
    WT1="$AG/kyde-ease-lerp"
    WT2="$AG/kyde-push-upstream"
    WT3="$AG/kyde-tree-review"
    WT4="$AG/kyde-find-word"
    git -C "$AGENTS_REPO" worktree add -q -b feat/ease-lerp "$WT1"
    git -C "$AGENTS_REPO" worktree add -q -b fix/push-upstream "$WT2"
    git -C "$AGENTS_REPO" worktree add -q -b review/tree-rebuilds "$WT3"
    git -C "$AGENTS_REPO" worktree add -q -b feat/find-whole-word "$WT4"
    # The edit the on-screen agent's transcript shows (scripts/shot-agent.sh).
    perl -0pi -e 's/(    let t = t\.clamp\(0\.0, 1\.0\);\n)/$1    \/\/ Smoothstep: ease in and out instead of a constant rate.\n    let t = t * t * (3.0 - 2.0 * t);\n/' \
        "$WT1/crates/kyde-ui/src/color.rs"
    if git -C "$WT1" diff --quiet; then
        echo "    !! agents fixture edit did not apply (anchors moved?) — fix screenshots.sh" >&2
        exit 1
    fi
    printf '\n// upstream on first push\n' >> "$WT2/src/views/push.rs"
    printf '\n// upstream on first push\n' >> "$WT2/crates/kyde-git/src/lib.rs"
    printf '\n// whole-word matching\n' >> "$WT4/crates/kyde-ui/src/select.rs"
    git -C "$WT4" commit -qam "feat(find): whole-word toggle"
    AGENTS_WTS="$WT1:$WT2:$WT3:$WT4"
    # Two more projects for the Something new screen, which groups pull requests by project.
    AGENTS_PROJECTS=""
    for p in website api; do
        git init -q -b main "$AG/$p"
        git -C "$AG/$p" -c user.email=shot@example.com -c user.name="Kyde Screenshots" \
            -c commit.gpgsign=false commit -q --allow-empty -m "Initial commit"
        AGENTS_PROJECTS="${AGENTS_PROJECTS:+$AGENTS_PROJECTS:}$AG/$p"
    done
    ;;
esac

# cleanup fixture: a clone with two worktrees whose work has landed on origin/main
# (squash-merged, so Clean Up ticks them) around one with uncommitted changes (left unticked).
case "${1:-all}" in
all | agents-cleanup)
    echo "==> generating cleanup fixture (clone + three worktrees)"
    CL="$FIX/kyde-cleanup"
    rm -rf "$CL"
    mkdir -p "$CL"
    CLEAN_REPO="$CL/kyde"
    # An origin of its own to land the work on: Kyde fetches, so it has to be there for real.
    git clone --quiet --bare --no-hardlinks "$ROOT" "$CL/origin.git"
    git -C "$CL/origin.git" update-ref refs/heads/main HEAD
    git -C "$CL/origin.git" symbolic-ref HEAD refs/heads/main
    git clone --quiet "$CL/origin.git" "$CLEAN_REPO"
    git -C "$CLEAN_REPO" config user.email "shot@example.com"
    git -C "$CLEAN_REPO" config user.name "Kyde Screenshots"
    git -C "$CLEAN_REPO" config commit.gpgsign false
    CLEAN_WTS=""
    for b in feat/tab-hover fix/push-upstream feat/line-stats; do
        wt="$CL/kyde-${b#*/}"
        git -C "$CLEAN_REPO" worktree add -q -b "$b" "$wt"
        CLEAN_WTS="${CLEAN_WTS:+$CLEAN_WTS:}$wt"
    done
    printf '\n// upstream on first push\n' >> "$CL/kyde-push-upstream/src/views/push.rs"
    printf '\n// upstream on first push\n' >> "$CL/kyde-push-upstream/crates/kyde-git/src/lib.rs"
    for f in tab-hover:tab line-stats:stats; do
        wt="$CL/kyde-${f%:*}"
        printf '\n// %s\n' "${f%:*}" >> "$wt/crates/kyde-ui/src/${f#*:}.rs"
        git -C "$wt" commit -qam "feat(ui): ${f%:*}"
        git -C "$CLEAN_REPO" merge -q --squash "feat/${f%:*}" >/dev/null 2>&1
        git -C "$CLEAN_REPO" commit -qm "feat(ui): ${f%:*} (squashed)"
    done
    git -C "$CLEAN_REPO" push -q origin main
    ;;
esac

# shoot <shot-name> <output-file> <capture-mode> [extra env KEY=VAL ...]
#   capture-mode: window  → screencapture -l<frontmost window>   (full-bleed window)
#                 region  → screencapture -R<main-window bounds + margin>  (window over desktop)
shoot() {
    local name="$1" outfile="$2" mode="$3"; shift 3
    local out="$OUT/$outfile"
    echo "==> $name → $outfile"

    env XDG_CONFIG_HOME="$CFG" XDG_DATA_HOME="$DATA" KYDE_SHOT="$name" "$@" "$BIN" "$ROOT" >/dev/null 2>&1 &
    local pid=$!

    # rollback / plugins-window / merge / local-history / agents-cleanup open a second (modal)
    # window;
    # the rest have one.
    local need=1
    case "$name" in rollback|plugins-window|merge|merge-conflicts|local-history|changelog|agents-cleanup) need=2 ;; esac

    local tries=0 count=0
    while [ $tries -lt 80 ]; do
        count=$(swift "$WINID" "$pid" 2>/dev/null | grep -c . || true)
        [ "$count" -ge "$need" ] && break
        sleep 0.25; tries=$((tries + 1))
    done
    if [ "$count" -lt "$need" ]; then
        echo "    !! window never appeared (pid $pid) — skipping"
        kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true
        return 1
    fi
    # Kyde frontmost + every other app hidden → nothing else in frame. Only a region grab reads
    # raw screen pixels; a window grab is unaffected by what's around it.
    if [ "$mode" = region ]; then focus_only_kyde "$pid"; fi
    sleep 1  # let the hide settle + async layout / modal open / first paint settle
    # The agents' dots settle from "working" (fresh output) to idle / done.
    case "$name" in agents | agents-actions | agents-watching) sleep 2 ;; esac

    # Fix the capture target now the window exists (window id for full-bleed; largest-window
    # rect for a modal-over-main shot).
    local lines; lines="$(swift "$WINID" "$pid" 2>/dev/null)"
    local id rect
    id="$(printf '%s\n' "$lines" | head -1 | awk '{print $1}')"
    rect="$(printf '%s\n' "$lines" | awk '
        { area = $4 * $5; if (area > max) { max = area; x = $2; y = $3; w = $4; h = $5 } }
        END { printf "%d,%d,%d,%d", x, y, w, h }')"
    grab() {
        # window: frontmost window edge-to-edge (no shadow). region: the main window's rect
        # (a modal floats centered inside it → grabs the modal over the content, full-bleed).
        # Capture to a temp first and only promote it on success — screencapture sometimes
        # returns "could not create image from window" (window not yet on-screen), and we must
        # not leave a stale $out looking like it succeeded. Returns non-zero on failure.
        local tmp="$out.tmp.png"; rm -f "$tmp"
        if [ "$mode" = window ]; then screencapture -x -o -l"$id" "$tmp" 2>/dev/null
        else screencapture -x -R"$rect" "$tmp" 2>/dev/null; fi
        if [ -s "$tmp" ]; then mv -f "$tmp" "$out"; return 0; fi
        rm -f "$tmp"; return 1
    }

    # Grab the frame. `screencapture` can briefly fail with "could not create image from window"
    # right after the window appears, so retry a few times before giving up on this launch.
    local got=0 a=0
    while [ $a -lt 20 ]; do
        if grab; then got=1; break; fi
        sleep 0.2; a=$((a + 1))
    done
    if [ $got -eq 0 ]; then
        echo "    !! capture failed — retrying"
        kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true
        return 1
    fi

    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    [ -f "$out" ] && echo "    wrote $out ($(du -h "$out" | awk '{print $1}'))"
}

# shoot_welcome_gif — the README hero. Launches Kyde with NO repo arg (→ Projects landing) in
# the welcome state (animated 3D KYDE logo + diagonal shimmer), then grabs a rapid burst of
# window frames and assembles them into a looping GIF with ImageMagick `convert`. The shimmer
# is driven by `request_animation_frame`, so consecutive grabs catch successive phases.
# Output: assets/screenshots/welcome.gif. Run manually (like `fps`):  ./scripts/screenshots.sh welcome-gif
shoot_welcome_gif() {
    local out="$OUT/welcome.gif"
    local tmp; tmp="$(mktemp -d)"
    local frames="${GIF_FRAMES:-40}" delay="${GIF_DELAY:-5}" width="${GIF_WIDTH:-960}"
    echo "==> welcome-gif → welcome.gif (${frames} frames)"

    env XDG_CONFIG_HOME="$CFG" XDG_DATA_HOME="$DATA" KYDE_SHOT=welcome "$BIN" >/dev/null 2>&1 &
    local pid=$!

    local tries=0 count=0
    while [ $tries -lt 80 ]; do
        count=$(swift "$WINID" "$pid" 2>/dev/null | grep -c . || true)
        [ "$count" -ge 1 ] && break
        sleep 0.25; tries=$((tries + 1))
    done
    if [ "$count" -lt 1 ]; then
        echo "    !! window never appeared (pid $pid)"; kill "$pid" 2>/dev/null || true
        rm -rf "$tmp"; return 1
    fi
    focus_only_kyde "$pid"
    sleep 1
    local id; id="$(swift "$WINID" "$pid" 2>/dev/null | head -1 | awk '{print $1}')"

    # Burst-capture the shimmer. Zero-padded names so the glob sorts in capture order.
    local i
    for i in $(seq -w 1 "$frames"); do
        screencapture -x -o -l"$id" "$tmp/f$i.png" 2>/dev/null || true
        sleep 0.05
    done
    kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true

    if ! ls "$tmp"/f*.png >/dev/null 2>&1; then
        echo "    !! no frames captured (Screen Recording permission?)"; rm -rf "$tmp"; return 1
    fi
    # Assemble: infinite loop, downscaled to README width, palette-optimized to keep size down.
    convert -delay "$delay" -loop 0 "$tmp"/f*.png -resize "${width}x" -layers Optimize -fuzz 4% "$out"
    rm -rf "$tmp"
    [ -f "$out" ] && echo "    wrote $out ($(du -h "$out" | awk '{print $1}'))"
}

# Map each README screenshot to its shot. (file ← state)
# `fps` and `welcome-gif` are intentionally NOT in the automated set — they're heavier / special
# (FPS counter, GIF burst) and run manually on demand:
#   ./scripts/screenshots.sh fps
#   ./scripts/screenshots.sh welcome-gif
declare -a ALL=(git-diff light plugins plugins-window markdown-support go-to-file find-in-files find-diff rollback history local-history merge-conflicts merge terminal agents agents-actions agents-cleanup agents-watching)
want="${1:-all}"

MAX_TRIES="${MAX_TRIES:-5}"

# shoot_until <shoot args…> — capture, relaunching if a launch's window never appears or the
# grab keeps failing, up to MAX_TRIES.
shoot_until() {
    local n=0
    until shoot "$@"; do
        n=$((n + 1))
        if [ "$n" -ge "$MAX_TRIES" ]; then
            echo "    !! gave up after $n tries"
            return 1
        fi
        echo "    retry $n/${MAX_TRIES}..."
        sleep 1
    done
}

run_one() {
    case "$1" in
        git-diff)         shoot_until git-diff         git-diff.png         window KYDE_SHOT_REPO="$DIFF_REPO" ;;
        light)            shoot_until light            light.png            window KYDE_SHOT_REPO="$DIFF_REPO" ;;
        plugins)          shoot_until plugins          plugins.png          window ;;
        plugins-window)   shoot_until plugins-window   plugins-window.png   region ;;
        markdown-support) shoot_until markdown-support markdown-support.png window ;;
        # The finder is a window of its own, on glass (KYDE_SHOT_OWN_FINDER asks a shot run for
        # it): a region grab takes the main window with it floating over.
        go-to-file)       shoot_until go-to-file       go-to-file.png       region KYDE_SHOT_OWN_FINDER=1 ;;
        find-in-files)    shoot_until find-in-files    find-in-files.png    region KYDE_SHOT_OWN_FINDER=1 ;;
        find-diff)        shoot_until find-diff        find-diff.png        window KYDE_SHOT_REPO="$DIFF_REPO" KYDE_SHOT_QUERY="chan" ;;
        rollback)         shoot_until rollback         rollback.png         region KYDE_SHOT_REPO="$DIFF_REPO" ;;
        history)          shoot_until history          history.png          window KYDE_SHOT_REPO="$HIST_REPO" ;;
        local-history)    shoot_until local-history    local-history.png    region KYDE_SHOT_FILE="release-please-config.json" ;;
        merge)            shoot_until merge            merge.png            region KYDE_SHOT_REPO="$MERGE_REPO" ;;
        merge-conflicts)  shoot_until merge-conflicts  merge-conflicts.png  region KYDE_SHOT_REPO="$MERGE_REPO" ;;
        terminal)         shoot_until terminal         terminal.png         window ;;
        agents)           shoot_until agents           agents.png           window KYDE_SHOT_REPO="$AGENTS_REPO" KYDE_SHOT_WORKTREES="$AGENTS_WTS" KYDE_SHOT_AGENT_CMD="bash $ROOT/scripts/shot-agent.sh" ;;
        # The hero's front window: the same scene with the Actions palette over it, on glass.
        agents-actions)   shoot_until agents-actions   agents-actions.png   region KYDE_SHOT_OWN_FINDER=1 KYDE_SHOT_REPO="$AGENTS_REPO" KYDE_SHOT_WORKTREES="$AGENTS_WTS" KYDE_SHOT_AGENT_CMD="bash $ROOT/scripts/shot-agent.sh" ;;
        # The Clean Up window alone (it's the frontmost one), not the main window behind it.
        agents-cleanup)   shoot_until agents-cleanup   cleanup.png          window KYDE_SHOT_REPO="$CLEAN_REPO" KYDE_SHOT_WORKTREES="$CLEAN_WTS" KYDE_SHOT_AGENT_CMD="bash $ROOT/scripts/shot-agent.sh" ;;
        agents-watching)  shoot_until agents-watching  something-new.png    window KYDE_SHOT_REPO="$AGENTS_REPO" KYDE_SHOT_WORKTREES="$AGENTS_WTS" KYDE_SHOT_PROJECTS="$AGENTS_PROJECTS" KYDE_SHOT_AGENT_CMD="bash $ROOT/scripts/shot-agent.sh" ;;
        changelog)        shoot_until changelog        changelog.png        region ;;
        fps)              shoot_until fps              fps.png              window KYDE_SHOT_FILE="$LOCK_REL" ;;
        welcome-gif)      shoot_welcome_gif ;;
        *) echo "unknown shot: $1"; exit 2 ;;
    esac
}

if [ "$want" = all ]; then
    for s in "${ALL[@]}"; do run_one "$s"; done
else
    run_one "$want"
fi

echo "==> done"

#![deny(missing_docs)]
//! Runtime theme, loaded from `~/.config/kyde/theme.json` (hand-editable hex).
//! Defaults are an original hand-authored dark palette (Darcula-family style).
//! Access the loaded theme anywhere via `theme::get()`; it loads lazily on first use
//! and writes a default file if none exists.

// Colours are `kyde_color::Color` (a UI-framework-free POD). Aliased as `Rgba` so the field
// types + `c()` helper below read unchanged; a UI consumer that needs the renderer colour type
// gets `Color: Into<Rgba/Hsla/Fill>` from `kyde-color`'s optional feature (on in the binary +
// kyde-ui). This crate itself depends on no GUI framework.
use kyde_color::Color as Rgba;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::RwLock;

/// 0xRRGGBB → opaque Rgba (compile-time-friendly).
const fn c(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

/// `top` laid over the opaque `under` (plain alpha compositing) — opaque itself.
fn over(top: Rgba, under: Rgba) -> Rgba {
    let mix = |t: f32, u: f32| t * top.a + u * (1.0 - top.a);
    Rgba {
        r: mix(top.r, under.r),
        g: mix(top.g, under.g),
        b: mix(top.b, under.b),
        a: 1.0,
    }
}

/// All themeable colors, flat for easy hand-editing. Serialized as `"#RRGGBB"`.
/// `Copy` (all fields are `Rgba`/`f32`) so `get()` can hand out cheap snapshots from behind
/// the `RwLock` without lifetime juggling.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Theme {
    // Surfaces
    /// Window frame / gaps behind the rounded island panels (darkest surface).
    #[serde(with = "hex")]
    pub frame_bg: Rgba,
    /// Editor island surface (the main content panel).
    #[serde(with = "hex")]
    pub main_bg: Rgba,
    /// Side-panel island surface (tree / sidebars).
    #[serde(with = "hex")]
    pub panel_bg: Rgba,
    /// Mid-tone surface (hover rows, key chips).
    #[serde(with = "hex")]
    pub bg_mid: Rgba,
    /// Lightest surface (active rail button, pressed states).
    #[serde(with = "hex")]
    pub bg_light: Rgba,
    /// General divider / hr / border colour.
    #[serde(with = "hex")]
    pub divider: Rgba,
    /// Native title strip behind the macOS traffic lights. Distinct from `frame_bg` so a
    /// light theme can give the (system-drawn) inactive traffic lights a grey backing where
    /// the window's appearance is the system's and not the theme's.
    #[serde(with = "hex")]
    pub titlebar_bg: Rgba,

    // Text
    /// General text colour (everything except the primary button).
    #[serde(with = "hex")]
    pub text: Rgba,
    /// Secondary / less-prominent text.
    #[serde(with = "hex")]
    pub secondary_text: Rgba,
    /// Line numbers + other dim/tertiary text.
    #[serde(with = "hex")]
    pub line_number: Rgba,

    // Editor
    /// Text caret colour.
    #[serde(with = "hex")]
    pub caret: Rgba,
    /// Current-line background highlight in the editor.
    #[serde(with = "hex")]
    pub caret_row: Rgba,
    /// Selected sidebar/menu row background.
    #[serde(with = "hex")]
    pub selected_bg: Rgba,

    // Buttons
    /// Primary (filled) button background.
    #[serde(with = "hex")]
    pub primary: Rgba,
    /// Primary button text colour.
    #[serde(with = "hex")]
    pub primary_text: Rgba,

    // Git file status
    /// Added/new file status colour.
    #[serde(with = "hex")]
    pub status_added: Rgba,
    /// Modified file status colour.
    #[serde(with = "hex")]
    pub status_modified: Rgba,
    /// Deleted file status colour.
    #[serde(with = "hex")]
    pub status_deleted: Rgba,
    /// Untracked file status colour.
    #[serde(with = "hex")]
    pub status_untracked: Rgba,
    /// Merge-conflict file status colour.
    #[serde(with = "hex")]
    pub status_conflict: Rgba,
    /// Under-way status colour: a CI run or PR check still queued / running.
    #[serde(with = "hex")]
    pub status_pending: Rgba,

    // Diff hunk backgrounds
    /// Inserted-line background in the diff.
    #[serde(with = "hex")]
    pub diff_inserted_bg: Rgba,
    /// Deleted-line background in the diff.
    #[serde(with = "hex")]
    pub diff_deleted_bg: Rgba,
    /// Modified-line background in the diff.
    #[serde(with = "hex")]
    pub diff_modified_bg: Rgba,
    /// Unresolved-conflict background in the 3-pane merge view.
    #[serde(with = "hex")]
    pub diff_conflict_bg: Rgba,
    /// Background of the center-gutter separator column.
    #[serde(with = "hex")]
    pub diff_separator_bg: Rgba,
    /// Stronger word-level tint on the OLD side of a modified line (the changed words).
    #[serde(with = "hex")]
    pub diff_word_old_bg: Rgba,
    /// Stronger word-level tint on the NEW side of a modified line (the changed words).
    #[serde(with = "hex")]
    pub diff_word_new_bg: Rgba,
    /// Find-bar match highlight (⌘F) — its own layer, painted over the diff word tint.
    #[serde(with = "hex")]
    pub find_match_bg: Rgba,

    // Syntax
    /// Syntax colour for keywords.
    #[serde(with = "hex")]
    pub syn_keyword: Rgba,
    /// Syntax colour for string literals.
    #[serde(with = "hex")]
    pub syn_string: Rgba,
    /// Syntax colour for numeric literals.
    #[serde(with = "hex")]
    pub syn_number: Rgba,
    /// Syntax colour for comments.
    #[serde(with = "hex")]
    pub syn_comment: Rgba,
    /// Syntax colour for function/method names.
    #[serde(with = "hex")]
    pub syn_function: Rgba,
    /// Syntax colour for fields / properties / attributes.
    #[serde(with = "hex")]
    pub syn_field: Rgba,
    /// Syntax colour for constants.
    #[serde(with = "hex")]
    pub syn_constant: Rgba,
    /// Syntax colour for plain identifiers.
    #[serde(with = "hex")]
    pub syn_identifier: Rgba,
    /// Syntax colour for operators + punctuation.
    #[serde(with = "hex")]
    pub syn_operator: Rgba,
    /// Squiggly-underline colour for parse errors (error highlighting).
    #[serde(with = "hex")]
    pub syn_error: Rgba,

    // Font sizes (px). Not colours — plain numbers, hand-editable like the rest.
    /// Code surfaces: editor + diff panes + commit box.
    pub editor_font_size: f32,
    /// UI chrome: tree rows, finder, status bar, menus.
    pub ui_font_size: f32,
    /// File-tree row height (px). small = 22, medium = 30, large = 38.
    pub tree_row_height: f32,
}

/// Theme keys that are plain numbers, not `#RRGGBB` colours (so `merge` validates them as
/// numbers rather than hex).
const NUMERIC_KEYS: &[&str] = &["editor_font_size", "ui_font_size", "tree_row_height"];

/// Accent overrides for a colour-vision-deficiency variant — the semantic colours that must
/// stay distinct. Applied over a base palette by [`apply_cvd`]; everything else is inherited.
/// `added` doubles as `untracked` (both read as "new"); diff word-emphasis uses `word_bg` on
/// both sides; the minor syntax roles fall back to neutral text.
struct Cvd {
    added: u32,
    modified: u32,
    deleted: u32,
    conflict: u32,
    ins_bg: u32,
    del_bg: u32,
    mod_bg: u32,
    conflict_bg: u32,
    word_bg: u32,
    find: u32,
    keyword: u32,
    string: u32,
    number: u32,
    function: u32,
    comment: u32,
}

// Red-green safe (deut/prot) — blue/amber poles, 3rd category split by lightness.
const CVD_DARK_RG: Cvd = Cvd {
    added: 0x3B9EFF,
    modified: 0xE8B33A,
    deleted: 0x8A8F98,
    conflict: 0xB5651D,
    ins_bg: 0x16344E,
    del_bg: 0x33363B,
    mod_bg: 0x4A3A14,
    // Same amber family as `modified` (only two poles survive) — split by lightness.
    conflict_bg: 0x63470F,
    word_bg: 0x1F4E78,
    // Amber like `mod_bg`, but split from it by lightness so a match on a modified line reads.
    find: 0x8C6A12,
    keyword: 0xE8B33A,
    string: 0x2E9AB8,
    number: 0xC98A2E,
    function: 0x7FB8FF,
    comment: 0x7A7E85,
};
const CVD_LIGHT_RG: Cvd = Cvd {
    added: 0x1A6FD4,
    modified: 0xB07A00,
    deleted: 0x777779,
    conflict: 0x7A4A10,
    ins_bg: 0xC6DCFA,
    del_bg: 0xDFDFE1,
    mod_bg: 0xF6EAC0,
    conflict_bg: 0xEDD79B, // deeper amber than mod_bg (lightness split)
    word_bg: 0xAECBF2,
    find: 0xF0CC5C,
    keyword: 0x9A6800,
    string: 0x0E6FA0,
    number: 0x6B5210,
    function: 0x1559B8,
    comment: 0x8B8B8F,
};
// Blue-yellow safe (tritan) — green/red poles, 3rd category split by lightness.
const CVD_DARK_TR: Cvd = Cvd {
    added: 0x4FB84F,
    modified: 0xFF8FB5,
    deleted: 0x8A8F98,
    // Bright enough to hold 3:1 on macOS's lighter `main_bg`; the classic palette's own red
    // elsewhere.
    conflict: if cfg!(target_os = "macos") {
        0xD42222
    } else {
        0xC81C1C
    },
    ins_bg: 0x1C3A1C,
    del_bg: 0x33363B,
    mod_bg: 0x4A2230,
    conflict_bg: 0x611A1A, // stronger red than mod_bg (lightness split)
    word_bg: 0x5A2A38,
    // Green pole — clear of the pink/red hunk tints.
    find: 0x2F5F2F,
    keyword: 0xFF8FB5,
    string: 0x5CB85C,
    number: 0xC8506A,
    function: 0x2E9A78,
    comment: 0x7A7E85,
};
const CVD_LIGHT_TR: Cvd = Cvd {
    added: 0x1E8A1E,
    modified: 0xD0407A,
    deleted: 0x777779,
    conflict: 0x8A1010,
    ins_bg: 0xD2EDD2,
    del_bg: 0xDFDFE1,
    mod_bg: 0xF7DCE6,
    conflict_bg: 0xF2C4C4, // stronger red than mod_bg (lightness split)
    word_bg: 0xF0C0D0,
    find: 0xB5E3B5,
    keyword: 0xC03060,
    string: 0x1E8A1E,
    number: 0x8A2040,
    function: 0x064A2A,
    comment: 0x8B8B8F,
};

/// Overlay CVD accents onto a base palette (see [`Theme::dark_redgreen`] for the rationale).
fn apply_cvd(base: Theme, a: Cvd) -> Theme {
    Theme {
        status_added: c(a.added),
        status_untracked: c(a.added),
        status_modified: c(a.modified),
        status_deleted: c(a.deleted),
        status_conflict: c(a.conflict),
        // Pending rides the modified accent: already tuned apart from pass (added) and
        // fail (conflict) for the deficiency.
        status_pending: c(a.modified),
        diff_inserted_bg: c(a.ins_bg),
        diff_deleted_bg: c(a.del_bg),
        diff_modified_bg: c(a.mod_bg),
        diff_conflict_bg: c(a.conflict_bg),
        diff_word_old_bg: c(a.word_bg),
        diff_word_new_bg: c(a.word_bg),
        find_match_bg: c(a.find),
        syn_keyword: c(a.keyword),
        syn_string: c(a.string),
        syn_number: c(a.number),
        syn_function: c(a.function),
        syn_comment: c(a.comment),
        // Minor roles → neutral text (2 poles can't separate 6 chromatic syntax classes).
        syn_field: base.text,
        syn_constant: base.text,
        syn_identifier: base.text,
        syn_operator: base.text,
        // Error squiggle rides the conflict accent — same "needs attention" semantic,
        // already tuned for the deficiency.
        syn_error: c(a.conflict),
        ..base
    }
}

impl Default for Theme {
    /// **Kyde Dark**: on macOS the palette tuned to its dark windows, elsewhere the one Kyde
    /// has always had.
    fn default() -> Self {
        if cfg!(target_os = "macos") {
            Self::mac_dark()
        } else {
            Self::classic_dark()
        }
    }
}

impl Theme {
    /// Kyde Dark as it has always been, and still is off macOS: the darker, bluer IDE palette.
    /// It differs from [`Theme::mac_dark`] in its surfaces, text, selection and accent only.
    fn classic_dark() -> Self {
        Self {
            frame_bg: c(0x262729),
            main_bg: c(0x191A1C),
            panel_bg: c(0x191A1C),
            bg_mid: c(0x26282B),
            bg_light: c(0x323438),
            divider: c(0x26272B),
            titlebar_bg: c(0x262729),
            text: c(0xD1D3D9),
            secondary_text: c(0xD1D3D9),
            line_number: c(0x4B5059),
            caret: c(0xCED0D6),
            caret_row: c(0x1F2023),
            selected_bg: c(0x2E436E),
            primary: c(0x3574F0),
            diff_separator_bg: c(0x2B2D30),
            syn_identifier: c(0xD1D3D9),
            syn_operator: c(0xD1D3D9),
            ..Self::mac_dark()
        }
    }

    /// Kyde Dark on macOS (where a built-in palette is mostly drawn with the system's own
    /// colours anyway — this is what's under them, and what a screenshot run shows).
    fn mac_dark() -> Self {
        Self {
            // Surfaces and text sit on the neutrals of a native macOS dark-mode window (its
            // toolbar, content, control fill, separator and label greys), so Kyde reads as
            // one of the system's own windows rather than a bluer, darker IDE.
            frame_bg: c(0x28282B),
            main_bg: c(0x212124),
            panel_bg: c(0x212124),
            bg_mid: c(0x2E2E31),
            bg_light: c(0x38383B),
            divider: c(0x323235),
            titlebar_bg: c(0x28282B), // = frame_bg (no visual change in dark)

            text: c(0xDFDFE0),
            secondary_text: c(0xDFDFE0),
            line_number: c(0x808084),

            caret: c(0xDFDFE0),
            caret_row: c(0x27272A),
            // A grey selected row, like a native sidebar's; the accent is macOS's dark-mode
            // system blue.
            selected_bg: c(0x3A3A3E),

            primary: c(0x0A84FF),
            primary_text: c(0xFFFFFF),

            status_added: c(0x73BD79),
            status_modified: c(0x70AEFF),
            status_deleted: c(0x6F737A),
            // Untracked = a new file; checking it on commit `git add`s it, so it reads as
            // "new" (green) like a staged addition rather than a scary red.
            status_untracked: c(0x73BD79),
            status_conflict: c(0xDE6A66),
            // Amber: a CI run / check under way — clear of pass green, fail red, modified blue.
            status_pending: c(0xE0A84A),

            diff_inserted_bg: c(0x294436),
            diff_deleted_bg: c(0x484A4A),
            diff_modified_bg: c(0x385570),
            // Muted red tuned to the same weight as the green/blue hunk tints, so an
            // unresolved merge conflict reads as "needs attention" without shouting.
            diff_conflict_bg: c(0x4D2F2E),
            diff_separator_bg: c(0x2C2C2F),
            // A deeper blue than the modified-line tint (#385570) so the exact changed
            // words read as emphasis — same on both sides.
            diff_word_old_bg: c(0x1A4269),
            diff_word_new_bg: c(0x1A4269),
            // Amber — clear of every diff tint (green/grey/blue), so a match always reads.
            find_match_bg: c(0x6E5A1E),

            syn_keyword: c(0xCF8E6D),
            syn_string: c(0x6AAB73),
            syn_number: c(0x2AACB8),
            syn_comment: c(0x7A7E85),
            syn_function: c(0x56A8F5),
            syn_field: c(0xC77DBB),
            syn_constant: c(0xC77DBB),
            syn_identifier: c(0xDFDFE0),
            syn_operator: c(0xDFDFE0),
            // Squiggle red — hotter than status_conflict so a parse error reads as
            // "broken", not merely "conflicted".
            syn_error: c(0xF75464),

            editor_font_size: 14.0,
            ui_font_size: 13.0,
            tree_row_height: 26.0,
        }
    }
}

impl Theme {
    /// **Kyde Light** — light counterpart to the default dark palette. Surfaces per spec
    /// (`#F6F6F7` frame, white islands, `#1D1D1F` text); accents/status/syntax take their
    /// cues from the Hoxton Mix account-app palette (action blue `#1977EC`, brand purple
    /// `#A42F89`, success/danger, the `light*`/`dark*` greys). On-white-readable variants of
    /// each colour (darkened greens/reds, grey gutter) so contrast holds.
    pub fn light() -> Self {
        Self {
            // Surfaces
            frame_bg: c(0xF6F6F7),
            main_bg: c(0xFFFFFF),
            panel_bg: c(0xFFFFFF),
            bg_mid: c(0xEDEDEF),      // light300 — hover
            bg_light: c(0xE4E4E6),    // light400
            divider: c(0xDBDBDE),     // light500
            titlebar_bg: c(0xE4E4E6), // grey strip so the inactive traffic lights read

            // Text
            text: c(0x1D1D1F),           // dark500
            secondary_text: c(0x6E6E73), // text-muted
            line_number: c(0xA5A5A5),    // dark200 — gutter / inactive icons

            // Editor
            caret: c(0x1D1D1F),
            caret_row: c(0xF5F5F6),   // subtle current-line tint on white
            selected_bg: c(0xD1E4FB), // action100 — selected row

            // Buttons
            primary: c(0x1977EC), // action
            primary_text: c(0xFFFFFF),

            // Git status (darkened for contrast on white)
            status_added: c(0x21A848),
            status_modified: c(0x1977EC),
            status_deleted: c(0x777779), // dark300
            status_untracked: c(0x21A848),
            status_conflict: c(0xD70015), // danger900
            status_pending: c(0xB7791F),  // amber, darkened for contrast on white

            // Diff hunk backgrounds (faint tints on white)
            diff_inserted_bg: c(0xE3F6E9),
            diff_deleted_bg: c(0xECECEE),
            diff_modified_bg: c(0xE1ECFC),
            diff_conflict_bg: c(0xFBE4E4), // faint red tint (mirrors the green/blue tints)
            diff_separator_bg: c(0xF0F0F2),
            // Word-level emphasis — same both sides, a stronger blue (mirrors the dark theme).
            diff_word_old_bg: c(0xADCFF7),
            diff_word_new_bg: c(0xADCFF7),
            find_match_bg: c(0xFFE08A), // soft marker yellow

            // Syntax (Hoxton-tinted, dark enough to read on white)
            syn_keyword: c(0xA42F89),  // brand purple
            syn_string: c(0x138A3E),   // dark green
            syn_number: c(0x1B7FA8),   // dark teal (info)
            syn_comment: c(0x8B8B8F),  // light800 grey
            syn_function: c(0x1559B8), // dark action blue
            syn_field: c(0xA42F89),
            syn_constant: c(0xA42F89),
            syn_identifier: c(0x1D1D1F),
            syn_operator: c(0x1D1D1F),
            syn_error: c(0xD70015), // danger900, same family as status_conflict

            // Sizes inherited from the dark default; callers preserve the user's live values.
            editor_font_size: 14.0,
            ui_font_size: 13.0,
            tree_row_height: 26.0,
        }
    }

    /// **Colour-vision-deficiency variants.** Each takes the matching base palette (dark/light)
    /// and remaps only the *semantic* colours — git status, diff tints, the common syntax roles
    /// — so they stay perceptually distinct under the named deficiency; surfaces / text / caret /
    /// selection are inherited unchanged. Hexes were tuned against a Viénot CVD simulation to a
    /// ΔE target (status & diff pairs ≥ ~20, legibility ≥ 3:1), see `apply_cvd`.
    ///
    /// A CVD eye keeps only **two** chromatic poles (red-green loses red↔green → blue/amber
    /// survive; blue-yellow loses blue↔yellow → red/green survive). A 3rd same-family category
    /// (modified vs conflict, keyword vs function) is therefore separated by *lightness*, not
    /// hue. Six chromatic syntax roles can't all be split on two poles, so the minor tail
    /// (field/constant/identifier/operator) falls back to neutral text — code reads positionally,
    /// and forcing colour there would only reintroduce a clash.
    pub fn dark_redgreen() -> Self {
        // Red-green safe (deuteranopia / protanopia). Poles: blue / amber.
        apply_cvd(Theme::default(), CVD_DARK_RG)
    }
    /// Light palette tuned for red-green colour-vision deficiency.
    pub fn light_redgreen() -> Self {
        apply_cvd(Theme::light(), CVD_LIGHT_RG)
    }
    /// Dark palette tuned for blue-yellow (tritan) colour-vision deficiency.
    pub fn dark_tritan() -> Self {
        // Blue-yellow safe (tritanopia). Poles: green / red.
        apply_cvd(Theme::default(), CVD_DARK_TR)
    }
    /// Light palette tuned for blue-yellow (tritan) colour-vision deficiency.
    pub fn light_tritan() -> Self {
        apply_cvd(Theme::light(), CVD_LIGHT_TR)
    }

    /// Built-in named palettes for the Settings theme picker. Colours only — callers apply a
    /// preset with [`apply_palette`], which preserves the user's font sizes / row height.
    pub fn presets() -> [(&'static str, Theme); 6] {
        [
            ("Kyde Dark", Theme::default()),
            ("Kyde Light", Theme::light()),
            ("Red–Green Dark", Theme::dark_redgreen()),
            ("Red–Green Light", Theme::light_redgreen()),
            ("Blue–Yellow Dark", Theme::dark_tritan()),
            ("Blue–Yellow Light", Theme::light_tritan()),
        ]
    }

    /// This palette with the system's colours in place of its surfaces, text, separators and
    /// accent — and, for Kyde Dark, its git-status colours, which follow the system's green /
    /// blue / red / orange (softened towards the label colour) so a badge sits with the
    /// system's own icons. (Kyde Light
    /// keeps its darker ones: status colours tint file names, and the system's are too pale
    /// to read as text on white. The colour-vision presets keep theirs, tuned to stay apart.)
    /// Diff tints and syntax have no system counterpart and stay the palette's own. The system's translucent colours are laid over the content surface,
    /// and the in-between fills (hover, pressed, current line) are the label colour laid thinly
    /// over it, as the system's own fills are.
    #[must_use]
    pub fn with_system(self, s: &SystemColors) -> Theme {
        let on = |c: Rgba| over(c, s.content);
        let wash = |alpha: f32| {
            over(
                Rgba {
                    a: alpha,
                    ..s.label
                },
                s.content,
            )
        };
        let text = on(s.label);
        // (A little stronger on a light surface, where the same strength reads fainter.)
        let light = 0.2126 * s.content.r + 0.7152 * s.content.g + 0.0722 * s.content.b > 0.5;
        let dim = if light { 0.52 } else { 0.45 };
        // A palette whose secondary text is its text (Kyde Dark) keeps them the same.
        let secondary_is_text = hex::of(self.secondary_text) == hex::of(self.text);
        // Identifiers and operators are plain text in every built-in palette.
        let plain = |c: Rgba| {
            if hex::of(c) == hex::of(self.text) {
                text
            } else {
                c
            }
        };
        // Kyde Dark's own status colours, and nobody else's.
        let dark_status = hex::of(self.status_added) == hex::of(Theme::default().status_added)
            && hex::of(self.status_modified) == hex::of(Theme::default().status_modified);
        // A third of the way to the label colour: the system keeps its pure colours for
        // icons, and a status colour is also a file name's text, where pure blue on a dark
        // surface is harsh.
        let status = |system: Rgba, own: Rgba| {
            if dark_status {
                over(Rgba { a: 0.3, ..s.label }, system)
            } else {
                own
            }
        };
        Theme {
            status_added: status(s.green, self.status_added),
            status_untracked: status(s.green, self.status_untracked),
            status_modified: status(s.blue, self.status_modified),
            status_conflict: status(s.red, self.status_conflict),
            status_pending: status(s.orange, self.status_pending),
            frame_bg: s.window,
            titlebar_bg: s.window,
            main_bg: s.content,
            panel_bg: s.content,
            bg_mid: wash(0.06),
            bg_light: wash(0.11),
            divider: on(s.separator),
            text,
            secondary_text: if secondary_is_text {
                text
            } else {
                on(s.secondary_label)
            },
            // Kyde's dim text isn't only decoration (counts, hints, inactive icons, line
            // numbers), and the system's tertiary label is too faint to read as that: the
            // label colour at a strength between its tertiary and its secondary.
            line_number: wash(dim),
            caret: text,
            caret_row: wash(0.03),
            selected_bg: on(s.selection),
            primary: s.accent,
            diff_separator_bg: wash(0.05),
            syn_identifier: plain(self.syn_identifier),
            syn_operator: plain(self.syn_operator),
            syn_field: plain(self.syn_field),
            syn_constant: plain(self.syn_constant),
            ..self
        }
    }

    /// True if `self`'s colours match `other`'s (ignores font sizes / row height). Used to
    /// mark the active preset in Settings.
    pub fn same_palette(&self, other: &Theme) -> bool {
        let sizes_off = |t: &Theme| Theme {
            editor_font_size: 0.0,
            ui_font_size: 0.0,
            tree_row_height: 0.0,
            ..*t
        };
        serde_json::to_value(sizes_off(self)).ok() == serde_json::to_value(sizes_off(other)).ok()
    }
}

/// Switch to a named palette, preserving the user's font sizes / tree-row height. Applies live
/// (next `get()` sees it) and persists to `theme.json`, like [`update`].
pub fn apply_palette(palette: Theme) {
    update(|t| {
        let (ef, uf, rh) = (t.editor_font_size, t.ui_font_size, t.tree_row_height);
        *t = palette;
        t.editor_font_size = ef;
        t.ui_font_size = uf;
        t.tree_row_height = rh;
    });
}

fn config_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME").map_or_else(
        |_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            PathBuf::from(home).join(".config")
        },
        PathBuf::from,
    );
    base.join("kyde").join("theme.json")
}

fn valid_hex(v: &serde_json::Value) -> bool {
    v.as_str().is_some_and(|s| {
        let h = s.trim_start_matches('#');
        h.len() == 6 && u32::from_str_radix(h, 16).is_ok()
    })
}

/// A sane font-size number (px). Guards against garbage / absurd values in the config.
fn valid_size(v: &serde_json::Value) -> bool {
    v.as_f64().is_some_and(|n| (6.0..=40.0).contains(&n))
}

/// Pure merge: given the file contents (if any), return the theme and whether the file
/// needs rewriting. Only valid per-key overrides are kept (missing/invalid → default,
/// unknown keys → dropped), so editing one color never loses the rest. Side-effect-free
/// for testing.
fn merge(file: Option<&str>) -> (Theme, bool) {
    let default = Theme::default();
    // Serializing the default theme to a JSON object is infallible by construction (every field
    // is a plain number or hex string), but we don't `.expect()` it (rule 1): on the impossible
    // failure, fall back to the in-memory default and request a file rewrite.
    let Some(mut obj) = serde_json::to_value(default)
        .ok()
        .and_then(|v| v.as_object().cloned())
    else {
        return (default, true);
    };

    let mut repaired = true; // assume repair unless we read a clean, complete file
    if let Some(s) = file {
        if let Ok(serde_json::Value::Object(file)) = serde_json::from_str::<serde_json::Value>(s) {
            let mut clean = true;
            for (key, slot) in &mut obj {
                let numeric = NUMERIC_KEYS.contains(&key.as_str());
                let ok =
                    file.get(key).is_some_and(
                        |v| {
                            if numeric {
                                valid_size(v)
                            } else {
                                valid_hex(v)
                            }
                        },
                    );
                match (ok, file.get(key)) {
                    (true, Some(v)) => *slot = v.clone(),
                    _ => clean = false, // missing or invalid → keep default, mark repair
                }
            }
            if file.keys().any(|k| !obj.contains_key(k)) {
                clean = false; // unknown extra keys → tidy on rewrite
            }
            repaired = !clean;
        }
    }
    let theme = serde_json::from_value(serde_json::Value::Object(obj)).unwrap_or(default);
    (theme, repaired)
}

/// `saved` moved to today's colours if its palette is a superseded built-in (see
/// [`superseded`]); its font sizes and row height are kept.
fn moved(saved: &Theme) -> Option<Theme> {
    superseded(saved).map(|now| Theme {
        editor_font_size: saved.editor_font_size,
        ui_font_size: saved.ui_font_size,
        tree_row_height: saved.tree_row_height,
        ..now
    })
}

/// Today's colours for a saved palette that is a dark built-in exactly as it used to ship.
/// `theme.json` always holds every key, so without this a changed default would never reach
/// an existing install. A palette with even one colour edited is the user's own and stays.
fn superseded(saved: &Theme) -> Option<Theme> {
    // Only macOS's built-in dark palettes moved; elsewhere they are what they always were.
    if !cfg!(target_os = "macos") {
        return None;
    }
    let old = Theme::classic_dark();
    // Blue–Yellow Dark's conflict red was darker too (it rode the darker surface).
    let old_tritan = Theme {
        status_conflict: c(0xC81C1C),
        syn_error: c(0xC81C1C),
        ..apply_cvd(old, CVD_DARK_TR)
    };
    [
        (old, Theme::default()),
        (apply_cvd(old, CVD_DARK_RG), Theme::dark_redgreen()),
        (old_tritan, Theme::dark_tritan()),
    ]
    .into_iter()
    .find_map(|(was, now)| saved.same_palette(&was).then_some(now))
}

/// Load the theme, repairing the file as needed (missing file → write defaults; missing or
/// invalid keys → filled from defaults; unknown keys → dropped). Editing one color never
/// loses the rest.
fn load() -> Theme {
    let (theme, repaired) = merge(std::fs::read_to_string(config_path()).ok().as_deref());
    if repaired {
        theme.save();
    }
    // A superseded built-in palette moves to today's in memory only: tests and tools load the
    // theme too, and reading it must not rewrite a well-formed file. The app writes the move
    // once, at launch ([`persist_moved_palette`]).
    match moved(&theme) {
        Some(now) => {
            MOVED.store(true, std::sync::atomic::Ordering::Relaxed);
            now
        }
        None => theme,
    }
}

/// Whether loading the theme moved a superseded built-in palette that hasn't been written yet.
static MOVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Write the theme back if loading it moved a superseded built-in palette to today's colours,
/// so `theme.json` shows what the app draws. The app calls this once at launch.
pub fn persist_moved_palette() {
    let theme = saved();
    if MOVED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        theme.save();
    }
}

impl Theme {
    /// Text size of the Explorer file tree — a touch larger than `ui_font_size`.
    #[must_use]
    pub fn tree_font_size(&self) -> f32 {
        self.ui_font_size + 3.0
    }

    /// Serialize this theme to `~/.config/kyde/theme.json` (pretty hex JSON).
    pub fn save(&self) {
        let path = config_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

/// Live theme, behind an `RwLock` so settings can mutate it at runtime (font sizes, colours)
/// and every `get()` after sees the change — no app restart. `None` until first load.
static THEME: RwLock<Option<Theme>> = RwLock::new(None);

// Lock accessors that tolerate poisoning instead of `.unwrap()`-ing it. A poisoned `THEME`
// lock carries no broken invariant: `Theme` is `Copy` and every writer fully *replaces* the
// `Option<Theme>` in one assignment, so a panic mid-write cannot leave a torn value — the
// recovered inner guard is always a complete, valid state. We take it back rather than
// propagate the poison (which would cascade a single unrelated panic into every later read).
fn read_theme() -> std::sync::RwLockReadGuard<'static, Option<Theme>> {
    THEME
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn write_theme() -> std::sync::RwLockWriteGuard<'static, Option<Theme>> {
    THEME
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A snapshot of the loaded theme, with the [`Overlay`] (if any) laid over it. Loads lazily on
/// first call (and writes defaults if absent). Returns by value (cheap — `Theme: Copy`), so
/// `theme::get().primary` and `let t = theme::get();` both work unchanged.
pub fn get() -> Theme {
    read_overlay().over(drawn(saved(), read_system()))
}

/// The palette the user chose, as saved — without the system's colours or an [`Overlay`]. What
/// a theme picker compares its presets against.
#[must_use]
pub fn chosen() -> Theme {
    saved()
}

/// The system's own colours for a window in one appearance, as the platform reports them
/// (translucent where the system's are: [`Theme::with_system`] lays those over the content
/// surface). macOS fills these in; a built-in palette is drawn with them in place of its own
/// surfaces, text and accent, so Kyde follows the system's look and the user's accent colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemColors {
    /// Window background: the frame behind the content.
    pub window: Rgba,
    /// Content background: lists, editors.
    pub content: Rgba,
    /// Primary text.
    pub label: Rgba,
    /// Secondary text.
    pub secondary_label: Rgba,
    /// Separator lines.
    pub separator: Rgba,
    /// The user's accent colour.
    pub accent: Rgba,
    /// A selected row in a list that isn't the focus.
    pub selection: Rgba,
    /// The system's green, blue, red and orange: what its own icons and badges are drawn in.
    pub green: Rgba,
    /// See [`SystemColors::green`].
    pub blue: Rgba,
    /// See [`SystemColors::green`].
    pub red: Rgba,
    /// See [`SystemColors::green`].
    pub orange: Rgba,
}

/// The system's colours for its dark and its light appearance (`None` until a platform sets
/// them, and wherever none does).
#[derive(Clone, Copy, Default)]
struct System {
    dark: Option<SystemColors>,
    light: Option<SystemColors>,
}

static SYSTEM: RwLock<System> = RwLock::new(System {
    dark: None,
    light: None,
});

// Poison-tolerant like `read_theme`: every writer replaces the whole `Copy` value at once.
fn read_system() -> System {
    *SYSTEM
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Hand over the system's colours for its dark and light appearances (live: the next `get()`
/// draws the built-in palettes with them). Not persisted.
pub fn set_system_colors(dark: Option<SystemColors>, light: Option<SystemColors>) {
    *SYSTEM
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = System { dark, light };
}

/// `saved` as drawn: a built-in palette takes the system's colours for its appearance; a
/// palette with any colour of the user's own is drawn exactly as saved.
fn drawn(saved: Theme, system: System) -> Theme {
    let colors = match builtin_dark() {
        Some(true) => system.dark,
        Some(false) => system.light,
        None => None,
    };
    colors.map_or(saved, |s| saved.with_system(&s))
}

/// Whether the saved palette is a built-in dark one (`Some(true)`), a built-in light one, or
/// the user's own (`None`). Kept beside the saved theme, because `get()` runs many times a
/// frame and comparing palettes isn't free.
static BUILTIN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn builtin_dark() -> Option<bool> {
    match BUILTIN.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Note which kind of palette `t` is, whenever the saved theme is replaced.
fn note_palette(t: &Theme) {
    let dark = [
        Theme::default(),
        Theme::dark_redgreen(),
        Theme::dark_tritan(),
    ];
    let light = [
        Theme::light(),
        Theme::light_redgreen(),
        Theme::light_tritan(),
    ];
    let kind = if dark.iter().any(|p| t.same_palette(p)) {
        1
    } else if light.iter().any(|p| t.same_palette(p)) {
        2
    } else {
        0
    };
    BUILTIN.store(kind, std::sync::atomic::Ordering::Relaxed);
}

/// The theme as saved in `theme.json` (no overlay), loaded on first use.
fn saved() -> Theme {
    if let Some(t) = *read_theme() {
        return t;
    }
    let loaded = load();
    *write_theme() = Some(loaded);
    note_palette(&loaded);
    loaded
}

/// A look laid over the saved theme for this run only — it never reaches `theme.json`, so
/// [`update`] and [`apply_palette`] keep writing the user's own palette and sizes underneath.
/// Linux's "Match desktop" fills one from the desktop's fonts and colours; setting
/// `Overlay::default()` brings back the saved palette and the bundled fonts. The terminal has a
/// look of its own, [`TerminalLook`].
#[derive(Clone, Copy, Default)]
pub struct Overlay {
    /// Colours drawn instead of the saved palette (its sizes are ignored); `None` = the saved
    /// palette.
    pub palette: Option<Theme>,
    /// UI chrome face (its size replaces `ui_font_size`); `None` = Inter at the saved size.
    pub ui: Option<font::Face>,
    /// Code face for the editor + diffs (its size replaces `editor_font_size`); `None` =
    /// `JetBrains` Mono at the saved size.
    pub editor: Option<font::Face>,
}

impl Overlay {
    /// `saved` as drawn under this overlay: its colours swapped for `palette`'s, its editor / UI
    /// sizes for the faces' sizes. The tree-row height always stays the user's.
    #[must_use]
    pub fn over(&self, saved: Theme) -> Theme {
        let mut t = self.palette.map_or(saved, |p| Theme {
            editor_font_size: saved.editor_font_size,
            ui_font_size: saved.ui_font_size,
            tree_row_height: saved.tree_row_height,
            ..p
        });
        if let Some(size) = self.editor.and_then(|f| f.size) {
            t.editor_font_size = size;
        }
        if let Some(size) = self.ui.and_then(|f| f.size) {
            t.ui_font_size = size;
        }
        t
    }
}

/// The overlay in force (`Overlay::default()` when none).
static OVERLAY: RwLock<Overlay> = RwLock::new(Overlay {
    palette: None,
    ui: None,
    editor: None,
});

// Poison-tolerant like `read_theme`: every writer replaces the whole `Copy` value at once.
fn read_overlay() -> Overlay {
    *OVERLAY
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Lay `overlay` over the saved theme (live: the next `get()` and the font accessors see it).
/// Not persisted.
pub fn set_overlay(overlay: Overlay) {
    *OVERLAY
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = overlay;
}

/// The overlay in force (`Overlay::default()` when none).
#[must_use]
pub fn overlay() -> Overlay {
    read_overlay()
}

/// How the terminal (and every agent tab) draws, laid over the theme for this run only like
/// [`Overlay`] and never written to `theme.json`. Each `None` is the theme's own: so
/// `TerminalLook::default()` is Kyde's terminal, and Linux's Settings → Appearance → Terminal →
/// "Your terminal" fills in what it could read from the user's own terminal app. The panel
/// chrome around a terminal always keeps the theme.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TerminalLook {
    /// Background; `None` = `main_bg`.
    pub background: Option<Rgba>,
    /// Default text; `None` = `text`.
    pub foreground: Option<Rgba>,
    /// The 16 ANSI colours (0–7 normal, 8–15 bright); a `None` slot keeps Kyde's own.
    pub ansi: [Option<Rgba>; 16],
    /// Bold text in the default colour; `None` = the default colour.
    pub bold: Option<Rgba>,
    /// The cursor; `None` = `primary`.
    pub cursor: Option<Rgba>,
    /// The character under a block cursor; `None` = the character's own colour.
    pub cursor_text: Option<Rgba>,
    /// Font (its size replaces `ui_font_size` in the terminal); `None` = the code font
    /// ([`font::family`]) at `ui_font_size`.
    pub face: Option<font::Face>,
}

/// The terminal look in force (`TerminalLook::default()` when none).
static TERMINAL_LOOK: RwLock<TerminalLook> = RwLock::new(TerminalLook {
    background: None,
    foreground: None,
    ansi: [None; 16],
    bold: None,
    cursor: None,
    cursor_text: None,
    face: None,
});

// Poison-tolerant like `read_theme`: every writer replaces the whole `Copy` value at once.
fn read_terminal_look() -> TerminalLook {
    *TERMINAL_LOOK
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Draw the terminal with `look` (live: the next frame sees it). Not persisted.
pub fn set_terminal_look(look: TerminalLook) {
    *TERMINAL_LOOK
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = look;
}

/// The terminal look in force (`TerminalLook::default()` when none).
#[must_use]
pub fn terminal_look() -> TerminalLook {
    read_terminal_look()
}

/// Mutate the live theme and persist it to `theme.json`. The change is visible to the next
/// `get()` immediately, so the UI reflects it on the next frame (no restart).
pub fn update(f: impl FnOnce(&mut Theme)) {
    let mut guard = write_theme();
    let mut t = (*guard).unwrap_or_else(load);
    f(&mut t);
    *guard = Some(t);
    note_palette(&t);
    t.save();
}

/// Apply a palette to the live theme **without persisting** to `theme.json` (preserving the
/// user's font sizes / row height, like [`apply_palette`]). Used by the screenshot harness: a
/// one-off light-theme shot must NOT leave a `theme.json` that taints the later dark shots,
/// which share its throwaway config dir and reload the theme on each launch.
pub fn set_palette_ephemeral(palette: Theme) {
    let mut guard = write_theme();
    let (ef, uf, rh) = (*guard).map_or_else(
        || {
            let d = load();
            (d.editor_font_size, d.ui_font_size, d.tree_row_height)
        },
        |t| (t.editor_font_size, t.ui_font_size, t.tree_row_height),
    );
    let mut t = palette;
    t.editor_font_size = ef;
    t.ui_font_size = uf;
    t.tree_row_height = rh;
    *guard = Some(t);
    note_palette(&t);
}

/// Corner radius (px) of the island panels (tree / editor).
pub const ISLAND_RADIUS: f32 = 10.0;
/// Gap (px) between the island panels and the window frame.
pub const FRAME_GAP: f32 = 8.0;

/// Fonts (no colour — separate from the themeable palette). The two bundled families are
/// OFL-licensed and registered at startup in `main::load_fonts`; draw with
/// [`crate::font::family`], [`crate::font::ui_family`] and [`crate::font::terminal_family`], which
/// give the bundled family unless an [`crate::Overlay`] (or, for the terminal, a
/// [`crate::TerminalLook`]) supplies another.
pub mod font {
    use std::sync::{Mutex, PoisonError};

    /// Bundled code font: diff + editor + terminal. `JetBrains` Mono.
    pub const FAMILY: &str = "JetBrains Mono";
    /// Bundled UI chrome font: trees, buttons, labels, overlays. Inter.
    pub const UI_FAMILY: &str = "Inter";
    /// Line-height multiplier applied to both font families.
    pub const LINE_HEIGHT: f32 = 1.2;

    /// A font one text role is drawn with in place of its bundled one.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Face {
        /// Family name, as the text system knows it.
        pub family: &'static str,
        /// Size in px; `None` keeps Kyde's size for the role.
        pub size: Option<f32>,
    }

    impl Face {
        /// `family` at `size` px. The name is kept for the life of the process (each distinct
        /// name once), so the accessors below hand out `&'static str` like the bundled consts.
        #[must_use]
        pub fn new(family: &str, size: Option<f32>) -> Self {
            static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
            let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
            let family = if let Some(known) = names.iter().find(|n| **n == family) {
                known
            } else {
                let name: &'static str = Box::leak(family.into());
                names.push(name);
                name
            };
            Self { family, size }
        }
    }

    /// Code font family: editor + diff panes.
    #[must_use]
    pub fn family() -> &'static str {
        crate::read_overlay().editor.map_or(FAMILY, |f| f.family)
    }

    /// The text system's name for the platform's own UI font.
    const SYSTEM_UI: &str = ".SystemUIFont";

    /// UI chrome font family. On macOS the system's own (San Francisco), so chrome reads like
    /// a native window's; elsewhere the bundled Inter.
    #[must_use]
    pub fn ui_family() -> &'static str {
        let default = if cfg!(target_os = "macos") {
            SYSTEM_UI
        } else {
            UI_FAMILY
        };
        crate::read_overlay().ui.map_or(default, |f| f.family)
    }

    /// Terminal font family: the terminal look's, else the code font.
    #[must_use]
    pub fn terminal_family() -> &'static str {
        crate::read_terminal_look()
            .face
            .map_or_else(family, |f| f.family)
    }

    /// Terminal font size (px): the terminal look's, else `ui_font_size`.
    #[must_use]
    pub fn terminal_size() -> f32 {
        crate::read_terminal_look()
            .face
            .and_then(|f| f.size)
            .unwrap_or_else(|| crate::get().ui_font_size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: Rgba, hex: u32) -> bool {
        let b = c(hex);
        (a.r - b.r).abs() < 0.01 && (a.g - b.g).abs() < 0.01 && (a.b - b.b).abs() < 0.01
    }

    #[test]
    fn missing_file_uses_defaults_and_repairs() {
        let (t, repaired) = merge(None);
        assert!(repaired);
        assert_eq!(hex::of(t.primary), hex::of(Theme::default().primary));
    }

    #[test]
    fn partial_file_keeps_override_and_fills_rest() {
        let (t, repaired) = merge(Some(r##"{ "primary": "#FF0000" }"##));
        assert!(repaired); // missing keys → needs rewrite
        assert!(approx(t.primary, 0xFF0000)); // override kept
        assert_eq!(hex::of(t.main_bg), hex::of(Theme::default().main_bg)); // default filled
    }

    // (macOS only: elsewhere the built-in dark palette never changed.)
    #[cfg(target_os = "macos")]
    #[test]
    fn a_saved_old_default_moves_to_the_new_one_unless_edited() {
        let old = Theme {
            ui_font_size: 15.0,
            ..Theme::classic_dark()
        };
        let t = moved(&old).expect("the old default is superseded");
        assert!(t.same_palette(&Theme::default()));
        assert!((t.ui_font_size - 15.0).abs() < f32::EPSILON, "sizes kept");

        // One colour changed by hand: it's the user's palette now, and stays as saved.
        let edited = Theme {
            primary: c(0xFF0000),
            ..old
        };
        assert!(moved(&edited).is_none());
    }

    #[test]
    fn a_built_in_palette_takes_the_systems_colours_and_keeps_its_own_semantics() {
        let s = SystemColors {
            window: c(0x323232),
            content: c(0x1E1E1E),
            label: Rgba {
                a: 0.85,
                ..c(0xFFFFFF)
            },
            secondary_label: Rgba {
                a: 0.55,
                ..c(0xFFFFFF)
            },
            separator: Rgba {
                a: 0.1,
                ..c(0xFFFFFF)
            },
            accent: c(0xA550A7), // the user's accent: purple
            selection: c(0x464646),
            green: c(0x30D158),
            blue: c(0x0091FF),
            red: c(0xFF4245),
            orange: c(0xFF9230),
        };
        let base = Theme::default();
        let t = base.with_system(&s);
        assert!(approx(t.main_bg, 0x1E1E1E) && approx(t.frame_bg, 0x323232));
        assert!(approx(t.primary, 0xA550A7));
        // White at 85% over the content surface — opaque, as every theme colour is.
        assert!(approx(t.text, 0xDDDDDD) && (t.text.a - 1.0).abs() < f32::EPSILON);
        assert!(
            approx(t.syn_identifier, 0xDDDDDD),
            "plain code follows the text"
        );
        // The system's green, a third of the way to the label colour.
        assert!(
            approx(t.status_added, 0x6EDF8A),
            "Kyde Dark's badges follow the system's"
        );
        // No system counterpart: the palette's own.
        assert_eq!(hex::of(t.syn_keyword), hex::of(base.syn_keyword));
        // Colours tuned to stay apart for a colour-vision deficiency are left alone.
        let cvd = Theme::dark_redgreen();
        assert_eq!(
            hex::of(cvd.with_system(&s).status_added),
            hex::of(cvd.status_added)
        );
    }

    #[test]
    fn invalid_color_falls_back_to_default() {
        let (t, repaired) = merge(Some(r#"{ "primary": "not-a-color" }"#));
        assert!(repaired);
        assert_eq!(hex::of(t.primary), hex::of(Theme::default().primary));
    }

    #[test]
    fn cvd_presets_keep_semantic_colours_distinct_and_neutral_tail() {
        let approx_eq = |a: Rgba, b: Rgba| {
            (a.r - b.r).abs() < 0.01 && (a.g - b.g).abs() < 0.01 && (a.b - b.b).abs() < 0.01
        };
        for t in [
            Theme::dark_redgreen(),
            Theme::light_redgreen(),
            Theme::dark_tritan(),
            Theme::light_tritan(),
        ] {
            // The three carrying colours must not collapse onto each other.
            assert!(!approx_eq(t.status_added, t.status_modified));
            assert!(!approx_eq(t.status_added, t.status_conflict));
            assert!(!approx_eq(t.status_modified, t.status_conflict));
            // Untracked reads as "new" — same as added.
            assert!(approx_eq(t.status_untracked, t.status_added));
            // Minor syntax roles fall back to neutral text (can't separate 6 on 2 poles).
            assert!(approx_eq(t.syn_field, t.text));
            assert!(approx_eq(t.syn_identifier, t.text));
            assert!(approx_eq(t.syn_operator, t.text));
        }
    }

    // ---- Colour-vision-deficiency simulation (Viénot et al. 1999) -------------------------
    // Guards the design intent of the CVD presets: the *semantic* colours must stay
    // perceptually separated (ΔE) for the deficiency each preset targets, and stay legible on
    // their surface. Without this, an innocent hex edit could compile, pass the cheap
    // RGB-inequality test, and silently destroy CVD-safety. Methodology (reproducible):
    //   sRGB → linear → LMS (Hunt-Pointer-Estevez `RGB2LMS`) → project onto the dichromat
    //   plane (`S_*`) → back to linear RGB → CIE-Lab → ΔE76 between the two simulated colours.
    // The matrices and the per-category ΔE floors come from the tuning that produced the
    // palettes (true minimums measured at status 26.8 / syntax 16.1 / diff 15.0 / contrast
    // 3.02; floors set below those with slack so CI isn't flaky but real regressions trip it).
    type Mat = [[f64; 3]; 3];
    const RGB2LMS: [[f64; 3]; 3] = [
        [17.8824, 43.5161, 4.11935],
        [3.45565, 27.1554, 3.86714],
        [0.0299566, 0.184309, 1.46709],
    ];
    const LMS2RGB: [[f64; 3]; 3] = [
        [8.0944447905e-02, -1.3050440916e-01, 1.1672106644e-01],
        [-1.0248533515e-02, 5.4019326636e-02, -1.1361470821e-01],
        [-3.6529693786e-04, -4.1216146859e-03, 6.9351140486e-01],
    ];
    // Dichromat projection matrices (applied in LMS space).
    const S_DEUT: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.494207, 0.0, 1.24827], [0.0, 0.0, 1.0]];
    const S_PROT: [[f64; 3]; 3] = [[0.0, 2.02344, -2.52581], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    const S_TRIT: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.395913, 0.801109, 0.0]];

    fn matvec(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
    }
    fn srgb_to_lin(c: f64) -> f64 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    fn lin_rgb(c: Rgba) -> [f64; 3] {
        [
            srgb_to_lin(f64::from(c.r)),
            srgb_to_lin(f64::from(c.g)),
            srgb_to_lin(f64::from(c.b)),
        ]
    }
    /// Relative luminance → WCAG contrast ratio between two colours.
    fn contrast(a: Rgba, b: Rgba) -> f64 {
        let l = |c: Rgba| {
            let v = lin_rgb(c);
            0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]
        };
        let (la, lb) = (l(a), l(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }
    /// Simulate `c` as seen with the dichromacy `s`; returns linear RGB.
    fn simulate(c: Rgba, s: &[[f64; 3]; 3]) -> [f64; 3] {
        let lms = matvec(&RGB2LMS, lin_rgb(c));
        matvec(&LMS2RGB, matvec(s, lms)).map(|x| x.clamp(0.0, 1.0))
    }
    fn lin_to_lab(rgb: [f64; 3]) -> [f64; 3] {
        // linear sRGB → XYZ (D65) → Lab.
        const X: [[f64; 3]; 3] = [
            [0.4124, 0.3576, 0.1805],
            [0.2126, 0.7152, 0.0722],
            [0.0193, 0.1192, 0.9505],
        ];
        let xyz = matvec(&X, rgb);
        let wp = [0.95047, 1.0, 1.08883];
        let f = |t: f64| {
            if t > 0.008856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        };
        let (fx, fy, fz) = (f(xyz[0] / wp[0]), f(xyz[1] / wp[1]), f(xyz[2] / wp[2]));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }
    /// ΔE76 between two colours as seen with dichromacy `s`.
    fn delta_e(a: Rgba, b: Rgba, s: &[[f64; 3]; 3]) -> f64 {
        let (la, lb) = (lin_to_lab(simulate(a, s)), lin_to_lab(simulate(b, s)));
        ((la[0] - lb[0]).powi(2) + (la[1] - lb[1]).powi(2) + (la[2] - lb[2]).powi(2)).sqrt()
    }

    #[test]
    fn cvd_presets_stay_perceptually_separated_under_their_deficiency() {
        // (preset, name, the dichromacies it must survive).
        let cases: [(Theme, &str, &[&Mat]); 4] = [
            (Theme::dark_redgreen(), "dark_redgreen", &[&S_DEUT, &S_PROT]),
            (
                Theme::light_redgreen(),
                "light_redgreen",
                &[&S_DEUT, &S_PROT],
            ),
            (Theme::dark_tritan(), "dark_tritan", &[&S_TRIT]),
            (Theme::light_tritan(), "light_tritan", &[&S_TRIT]),
        ];
        for (t, name, mats) in cases {
            // Worst ΔE across the relevant deficiencies for a pair.
            let worst = |a: Rgba, b: Rgba| {
                mats.iter()
                    .map(|s| delta_e(a, b, s))
                    .fold(f64::INFINITY, f64::min)
            };
            let check = |a: Rgba, b: Rgba, floor: f64, pair: &str| {
                let d = worst(a, b);
                assert!(d >= floor, "{name}: {pair} ΔE={d:.1} < {floor}");
            };

            // Git status — the carrying colours, mutually distinct (floor 22; min measured 26.8).
            let st = [
                ("added/modified", t.status_added, t.status_modified),
                ("added/conflict", t.status_added, t.status_conflict),
                ("added/deleted", t.status_added, t.status_deleted),
                ("modified/conflict", t.status_modified, t.status_conflict),
                ("modified/deleted", t.status_modified, t.status_deleted),
                ("conflict/deleted", t.status_conflict, t.status_deleted),
            ];
            for (p, a, b) in st {
                check(a, b, 22.0, p);
            }
            // Common syntax roles (floor 13; min measured 16.1).
            let syn = [
                ("string/keyword", t.syn_string, t.syn_keyword),
                ("string/function", t.syn_string, t.syn_function),
                ("string/number", t.syn_string, t.syn_number),
                ("keyword/function", t.syn_keyword, t.syn_function),
                ("keyword/number", t.syn_keyword, t.syn_number),
                ("number/function", t.syn_number, t.syn_function),
            ];
            for (p, a, b) in syn {
                check(a, b, 13.0, p);
            }
            // Diff hunk tints (floor 12; min measured 15.0).
            let df = [
                ("ins/del", t.diff_inserted_bg, t.diff_deleted_bg),
                ("ins/mod", t.diff_inserted_bg, t.diff_modified_bg),
                ("del/mod", t.diff_deleted_bg, t.diff_modified_bg),
            ];
            for (p, a, b) in df {
                check(a, b, 12.0, p);
            }
            // Legibility: every carrying colour readable on the editor surface (floor 2.8;
            // min measured 3.02, 3.10 on macOS — clears WCAG 3:1 for large/bold UI text).
            for (label, col) in [
                ("status_added", t.status_added),
                ("status_modified", t.status_modified),
                ("status_conflict", t.status_conflict),
                ("status_pending", t.status_pending),
                ("syn_string", t.syn_string),
                ("syn_keyword", t.syn_keyword),
                ("syn_number", t.syn_number),
                ("syn_function", t.syn_function),
            ] {
                let cr = contrast(col, t.main_bg);
                assert!(cr >= 2.8, "{name}: {label} contrast={cr:.2} < 2.8");
            }
        }
    }

    #[test]
    fn cvd_simulation_matches_known_confusions() {
        // Sanity-check the simulator against the *default* palette's known weak pairs (the ones
        // that motivated the presets): they must read as low-ΔE under the deficiency that hurts
        // them, proving the metric actually detects CVD collisions (not just always-passing).
        let d = Theme::default();
        // Green added vs red conflict collapses for deuteranopes.
        assert!(delta_e(d.status_added, d.status_conflict, &S_DEUT) < 12.0);
        // Green string vs orange keyword collapses for protanopes.
        assert!(delta_e(d.syn_string, d.syn_keyword, &S_PROT) < 12.0);
    }

    #[test]
    fn presets_are_six_distinct_palettes() {
        let ps = Theme::presets();
        assert_eq!(ps.len(), 6);
        for i in 0..ps.len() {
            for j in (i + 1)..ps.len() {
                assert!(
                    !ps[i].1.same_palette(&ps[j].1),
                    "presets {} and {} share a palette",
                    ps[i].0,
                    ps[j].0
                );
            }
        }
    }

    #[test]
    fn an_overlay_swaps_colours_and_sizes_but_keeps_the_row_height() {
        let saved = Theme {
            editor_font_size: 15.0,
            ui_font_size: 12.0,
            tree_row_height: 30.0,
            ..Theme::default()
        };
        // No overlay: the saved theme as is.
        let t = Overlay::default().over(saved);
        assert!(t.same_palette(&saved));
        assert_eq!((t.editor_font_size, t.ui_font_size), (15.0, 12.0));
        // A palette alone keeps every size.
        let light = Overlay {
            palette: Some(Theme::light()),
            ..Overlay::default()
        };
        let t = light.over(saved);
        assert!(t.same_palette(&Theme::light()));
        assert_eq!(
            (t.editor_font_size, t.ui_font_size, t.tree_row_height),
            (15.0, 12.0, 30.0)
        );
        // A face with a size replaces its role's size; one without keeps it.
        let faces = Overlay {
            editor: Some(font::Face::new("DejaVu Sans Mono", Some(13.0))),
            ui: Some(font::Face::new("Cantarell", None)),
            ..Overlay::default()
        };
        let t = faces.over(saved);
        assert!(t.same_palette(&saved));
        assert_eq!(
            (t.editor_font_size, t.ui_font_size, t.tree_row_height),
            (13.0, 12.0, 30.0)
        );
    }

    #[test]
    fn faces_keep_one_copy_of_each_family_name() {
        let a = font::Face::new(&String::from("Ubuntu Sans Mono"), None);
        let b = font::Face::new(&String::from("Ubuntu Sans Mono"), Some(14.0));
        assert!(std::ptr::eq(a.family, b.family));
        assert_eq!(b.size, Some(14.0));
    }

    /// The terminal's font is its look's, else the code font; the default look sets nothing.
    #[test]
    fn the_terminal_draws_with_its_own_look_else_the_code_font() {
        let none = TerminalLook::default();
        assert_eq!(
            (none.background, none.foreground, none.ansi, none.face),
            (None, None, [None; 16], None)
        );
        set_terminal_look(none);
        assert_eq!(font::terminal_family(), font::family());
        let face = font::Face::new("DejaVu Sans Mono", Some(13.0));
        set_terminal_look(TerminalLook {
            face: Some(face),
            ..TerminalLook::default()
        });
        assert_eq!(font::terminal_family(), "DejaVu Sans Mono");
        assert!((font::terminal_size() - 13.0).abs() < f32::EPSILON);
        set_terminal_look(TerminalLook::default());
        assert_eq!(terminal_look(), TerminalLook::default());
    }

    #[test]
    fn complete_valid_file_is_not_repaired() {
        let full = serde_json::to_string(&Theme::default()).unwrap();
        let (_t, repaired) = merge(Some(&full));
        assert!(!repaired);
    }
}

/// serde adapter: Rgba <-> "#RRGGBB".
mod hex {
    use kyde_color::Color as Rgba;
    use serde::{Deserialize, Deserializer, Serializer};

    /// `c` as the 8-bit channels it is saved as.
    pub fn of(c: Rgba) -> [u8; 3] {
        let to = |f: f32| (f.clamp(0.0, 1.0) * 255.0).round() as u8;
        [to(c.r), to(c.g), to(c.b)]
    }

    pub fn serialize<S: Serializer>(color: &Rgba, ser: S) -> Result<S::Ok, S::Error> {
        let [r, g, b] = of(*color);
        ser.serialize_str(&format!("#{r:02X}{g:02X}{b:02X}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Rgba, D::Error> {
        let s = String::deserialize(d)?;
        let h = s.trim_start_matches('#');
        let v = u32::from_str_radix(h, 16).map_err(serde::de::Error::custom)?;
        Ok(Rgba {
            r: ((v >> 16) & 0xff) as f32 / 255.0,
            g: ((v >> 8) & 0xff) as f32 / 255.0,
            b: (v & 0xff) as f32 / 255.0,
            a: 1.0,
        })
    }
}

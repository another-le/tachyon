//! Built-in themes, dark and light, following the system appearance. Compiled in so startup
//! reads no configuration.

use std::sync::OnceLock;

use gpui::{
    App, FontStyle, FontWeight, Global, HighlightStyle, Hsla, Pixels, Rems, SharedString,
    StrikethroughStyle, UnderlineStyle, Window, WindowAppearance, px, rems, rgb, rgba,
};
use tachyon_md::Style;

/// The system appearance, known before GPUI's windows report it (Linux: GPUI asks the desktop
/// portal asynchronously, so its first windows report light). Set it before opening the first
/// window; editors drop it once a window reports the same appearance.
pub struct AppearanceHint {
    pub dark: bool,
}

impl Global for AppearanceHint {}

/// GPUI's name for the platform's UI font.
const SYSTEM_FONT: &str = ".SystemUIFont";

/// All installed system font names, cached once per process.
fn all_installed_fonts(window: &Window) -> &'static [String] {
    static INSTALLED: OnceLock<Vec<String>> = OnceLock::new();
    INSTALLED.get_or_init(|| window.text_system().all_font_names())
}

/// The first installed family among `candidates`. The system fonts are listed once per process:
/// that walks the whole font collection, and a resident instance opens many windows.
pub(crate) fn installed_font(window: &Window, candidates: &[&'static str]) -> Option<&'static str> {
    let installed = all_installed_fonts(window);
    candidates.iter().find(|family| installed.iter().any(|name| name == *family)).copied()
}

/// Preferred reading fonts hoisted to the top of the Settings font dropdown (when installed).
const PREFERRED_FONT_ORDER: &[&str] = &[
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "PingFang SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "LXGW WenKai",
    "SimSun",
    "FangSong",
    "KaiTi",
    "Segoe UI",
    "Inter",
    "Georgia",
    "Times New Roman",
    "Consolas",
    "Cascadia Code",
];

/// Preferred monospace fonts hoisted to the top of the Settings code-font dropdown.
const PREFERRED_CODE_FONT_ORDER: &[&str] = &[
    "Cascadia Code",
    "Cascadia Mono",
    "JetBrains Mono",
    "Fira Code",
    "Consolas",
    "Sarasa Mono SC",
    "SF Mono",
    "Menlo",
    "Source Code Pro",
    "Hack",
    "Iosevka",
    "Courier New",
];

/// Filters out internal, vertical (`@`), and symbol/icon/dingbat fonts that map ASCII letters to
/// pictograms and are unsuitable for document or code text.
fn is_readable_font_family(name: &str) -> bool {
    if name.is_empty() || name.starts_with('.') || name.starts_with('@') {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    const SKIP: &[&str] = &[
        "wingdings",
        "webdings",
        "symbol",
        "marlett",
        "mdl2",
        "fluent icons",
        "emoji",
        "mt extra",
        "ms outlook",
        "specialty",
        "dingbat",
        "barcode",
        "historic",
    ];
    !SKIP.iter().any(|bad| lower.contains(bad))
}

fn ordered_selectable_fonts(window: &Window, preferred: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = all_installed_fonts(window)
        .iter()
        .filter(|name| is_readable_font_family(name))
        .cloned()
        .collect();
    names.sort_by_key(|a| a.to_lowercase());
    names.dedup();
    let mut ordered = Vec::with_capacity(names.len());
    for &pref in preferred {
        if let Some(pos) = names.iter().position(|n| n.eq_ignore_ascii_case(pref)) {
            ordered.push(names.remove(pos));
        }
    }
    ordered.extend(names);
    ordered
}

/// User-selectable system font families for the Settings body-font dropdown: common reading fonts
/// first (when installed), followed by all remaining installed fonts in alphabetical order.
pub(crate) fn selectable_font_names(window: &Window) -> &'static [String] {
    static SELECTABLE: OnceLock<Vec<String>> = OnceLock::new();
    SELECTABLE.get_or_init(|| ordered_selectable_fonts(window, PREFERRED_FONT_ORDER))
}

/// User-selectable system font families for the Settings code-font dropdown: common monospace
/// fonts first (when installed), followed by all remaining installed fonts in alphabetical order.
pub(crate) fn selectable_code_font_names(window: &Window) -> &'static [String] {
    static SELECTABLE_CODE: OnceLock<Vec<String>> = OnceLock::new();
    SELECTABLE_CODE.get_or_init(|| ordered_selectable_fonts(window, PREFERRED_CODE_FONT_ORDER))
}

/// The default family for body text (see `tachyon_platform::text_font_candidates`).
pub(crate) fn default_text_font(window: &Window) -> SharedString {
    installed_font(window, tachyon_platform::text_font_candidates()).unwrap_or(SYSTEM_FONT).into()
}

/// The default monospace family for code blocks (see `tachyon_platform::monospace_font_candidates`).
pub(crate) fn default_code_font(window: &Window) -> SharedString {
    let candidates = tachyon_platform::monospace_font_candidates();
    installed_font(window, candidates).unwrap_or(candidates[0]).into()
}

pub(crate) fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

/// Background surfaces.
#[derive(Clone, Copy, Debug)]
pub struct Surfaces {
    /// The window and the rendered document.
    pub canvas: Hsla,
    /// The raw editing card, find bar, pickers and prompt.
    pub raised: Hsla,
    /// Inline and fenced code, table headers.
    pub code: Hsla,
}

/// Text colors. Each meets 4.5:1 on every surface (see the contrast test), except `tip`, which
/// is deliberately fainter (see its own doc comment).
#[derive(Clone, Copy, Debug)]
pub struct TextColors {
    pub primary: Hsla,
    /// Labels, list markers, quotes, metadata.
    pub muted: Hsla,
    pub link: Hsla,
    /// Text on a solid `accent` fill (selected picker row, prompt button, checked task).
    pub on_accent: Hsla,
    /// The rotating tip drawn behind the document (`Settings::tips`; see `render::tip_overlay`):
    /// `surface.canvas` blended toward `muted` by `TIP_BLEND`, computed once here at theme
    /// build time rather than with a runtime alpha. Deliberately fainter than `muted` - it is
    /// decorative, always painted on `canvas` and never required reading - so it is not held to
    /// the 4.5:1 minimum the contrast test checks every other text color against.
    pub tip: Hsla,
}

/// How far `TextColors::tip` sits from `canvas` toward `muted`: enough to read as a soft
/// watermark, not enough to compete with `muted` text or the document itself.
const TIP_BLEND: f32 = 0.4;

/// `canvas` blended toward `muted` by `TIP_BLEND`. `Hsla::blend` keeps `self`'s alpha, and
/// `canvas` is opaque, so the result is opaque too - no per-frame alpha compositing.
fn tip_color(canvas: Hsla, muted: Hsla) -> Hsla {
    canvas.blend(muted.opacity(TIP_BLEND))
}

/// 1 px boundaries.
#[derive(Clone, Copy, Debug)]
pub struct Borders {
    /// Rules, table grid, heading underline, quote bar: decorative.
    pub subtle: Hsla,
    /// Boundaries that identify something interactive; at least 3:1 on every surface.
    pub control: Hsla,
    /// The focused element's boundary; at least 3:1 on every surface.
    pub focus: Hsla,
}

/// Editing states. The fills are the only translucent colors in the editor.
#[derive(Clone, Copy, Debug)]
pub struct Editing {
    pub selection: Hsla,
    pub find_match: Hsla,
    pub find_current: Hsla,
    /// Opaque underline marking find matches (thicker under the current one).
    pub find_underline: Hsla,
    pub caret: Hsla,
}

/// Code token colors, and math.
#[derive(Clone, Copy, Debug)]
pub struct Syntax {
    pub keyword: Hsla,
    pub string: Hsla,
    pub comment: Hsla,
    pub number: Hsla,
    pub function: Hsla,
    pub type_: Hsla,
    pub math: Hsla,
}

/// Semantic design tokens (docs/design/TOKENS_PROPOSAL.md) and type metrics. All values are
/// compiled in: choosing a theme costs nothing at startup.
#[derive(Clone, Debug)]
pub struct Theme {
    /// Whether this is the dark theme.
    pub dark: bool,
    /// Zoom factor the sizes below are scaled by (1.0 = 100 %).
    pub zoom: f32,
    pub surface: Surfaces,
    pub text: TextColors,
    pub border: Borders,
    /// The one solid brand blue: links, selected rows, prompt buttons, checked tasks.
    pub accent: Hsla,
    pub editing: Editing,
    pub syntax: Syntax,
    /// Active syntax highlighting color scheme for fenced code blocks.
    pub code_theme: crate::settings::CodeTheme,
    /// Corner radii: rows, inline controls and the raw editing card (`small`); bars, pickers and
    /// the prompt (`medium`). In rems, so they follow zoom.
    pub radius_small: Rems,
    pub radius_medium: Rems,
    pub text_size: Pixels,
    pub code_size: Pixels,
    /// Heading sizes for levels 1–6.
    pub heading_sizes: [Pixels; 6],
    /// Replaced by the first installed candidate once the window is up
    /// (see `Editor::resolve_code_font`).
    pub code_font: SharedString,
    /// The text column's width for the current frame: overwritten every `Editor::render` from
    /// `Settings::content_width`, the window's current size and `zoom`
    /// (`ContentWidth::resolve`), not carried across zoom changes here the way the other sizes
    /// below are, since a percentage's resolved width depends on the window too.
    pub content_width: Pixels,
    /// Body text family. Resolved when a window is available (`Theme::for_window`).
    pub text_font: SharedString,
}

impl Theme {
    pub fn for_dark(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    /// The theme the settings choose, for the system appearance (the [`AppearanceHint`] if set,
    /// else `window`'s), with its text font resolved.
    pub fn for_window(window: &Window, cx: &App) -> Self {
        let hint = cx.try_global::<AppearanceHint>().map(|hint| hint.dark);
        let system = hint.unwrap_or_else(|| is_dark(window.appearance()));
        let dark = cx.try_global::<crate::Settings>().map_or(system, |s| s.dark(system));
        Self::for_dark(dark).with_text_font(window)
    }

    /// This theme with the text font installed on the system.
    pub fn with_text_font(self, window: &Window) -> Self {
        Theme { text_font: default_text_font(window), ..self }
    }

    /// Sets the body font family to `family` when non-empty, or the platform default otherwise.
    pub fn with_font_family(self, family: &str, window: &Window) -> Self {
        let trimmed = family.trim();
        let text_font = if trimmed.is_empty() {
            default_text_font(window)
        } else {
            SharedString::from(trimmed.to_owned())
        };
        Theme { text_font, ..self }
    }

    /// Sets the code font family to `family` when non-empty, leaving the default otherwise.
    pub fn with_code_font_family(self, family: &str) -> Self {
        let trimmed = family.trim();
        if trimmed.is_empty() {
            self
        } else {
            Theme { code_font: SharedString::from(trimmed.to_owned()), ..self }
        }
    }

    /// The dark or light theme with this theme's fonts, code highlight scheme, and zoom.
    pub fn restyled(&self, dark: bool) -> Self {
        Theme {
            code_font: self.code_font.clone(),
            text_font: self.text_font.clone(),
            ..Self::for_dark(dark)
        }
        .with_code_theme(self.code_theme)
        .zoomed(self.zoom)
    }

    /// Applies one of the built-in code syntax highlighting palettes (adapting to light/dark).
    pub fn with_code_theme(mut self, code_theme: crate::settings::CodeTheme) -> Self {
        use crate::settings::CodeTheme;
        self.code_theme = code_theme;
        self.syntax = match (self.dark, code_theme) {
            (false, CodeTheme::Tachyon) => Self::light().syntax,
            (true, CodeTheme::Tachyon) => Self::dark().syntax,
            (false, CodeTheme::GitHub) => Syntax {
                keyword: rgb(0xcf222e).into(),
                string: rgb(0x0a3069).into(),
                comment: rgb(0x6e7781).into(),
                number: rgb(0x0550ae).into(),
                function: rgb(0x8250df).into(),
                type_: rgb(0x953800).into(),
                math: rgb(0x8250df).into(),
            },
            (true, CodeTheme::GitHub) => Syntax {
                keyword: rgb(0xff7b72).into(),
                string: rgb(0xa5d6ff).into(),
                comment: rgb(0x8b949e).into(),
                number: rgb(0x79c0ff).into(),
                function: rgb(0xd2a8ff).into(),
                type_: rgb(0xffa657).into(),
                math: rgb(0xd2a8ff).into(),
            },
            (false, CodeTheme::OneDark) => Syntax {
                keyword: rgb(0xa626a4).into(),
                string: rgb(0x50a14f).into(),
                comment: rgb(0x848794).into(),
                number: rgb(0x986801).into(),
                function: rgb(0x4078f2).into(),
                type_: rgb(0xc18401).into(),
                math: rgb(0xa626a4).into(),
            },
            (true, CodeTheme::OneDark) => Syntax {
                keyword: rgb(0xc678dd).into(),
                string: rgb(0x98c379).into(),
                comment: rgb(0x7f848e).into(),
                number: rgb(0xd19a66).into(),
                function: rgb(0x61afef).into(),
                type_: rgb(0xe5c07b).into(),
                math: rgb(0xc678dd).into(),
            },
            (false, CodeTheme::Monokai) => Syntax {
                keyword: rgb(0xc91b5f).into(),
                string: rgb(0x7a6a00).into(),
                comment: rgb(0x75715e).into(),
                number: rgb(0x6d3cc4).into(),
                function: rgb(0x4e8500).into(),
                type_: rgb(0x0d7c99).into(),
                math: rgb(0x6d3cc4).into(),
            },
            (true, CodeTheme::Monokai) => Syntax {
                keyword: rgb(0xf92672).into(),
                string: rgb(0xe6db74).into(),
                comment: rgb(0x88846f).into(),
                number: rgb(0xae81ff).into(),
                function: rgb(0xa6e22e).into(),
                type_: rgb(0x66d9ef).into(),
                math: rgb(0xae81ff).into(),
            },
            (false, CodeTheme::Nord) => Syntax {
                keyword: rgb(0x5e81ac).into(),
                string: rgb(0x5e8554).into(),
                comment: rgb(0x6c7a89).into(),
                number: rgb(0x9b5a8a).into(),
                function: rgb(0x3b7a8c).into(),
                type_: rgb(0x9c6244).into(),
                math: rgb(0x9b5a8a).into(),
            },
            (true, CodeTheme::Nord) => Syntax {
                keyword: rgb(0x81a1c1).into(),
                string: rgb(0xa3be8c).into(),
                comment: rgb(0x7b88a1).into(),
                number: rgb(0xb48ead).into(),
                function: rgb(0x88c0d0).into(),
                type_: rgb(0xebcb8b).into(),
                math: rgb(0xb48ead).into(),
            },
        };
        self
    }

    pub fn light() -> Self {
        Theme {
            dark: false,
            surface: Surfaces {
                canvas: rgb(0xfafbfe).into(),
                raised: rgb(0xf1f5f9).into(),
                code: rgb(0xe7edf5).into(),
            },
            text: TextColors {
                primary: rgb(0x172335).into(),
                muted: rgb(0x42566c).into(),
                link: rgb(0x1356a4).into(),
                on_accent: rgb(0xffffff).into(),
                tip: tip_color(rgb(0xfafbfe).into(), rgb(0x42566c).into()),
            },
            border: Borders {
                subtle: rgb(0xb5c2d0).into(),
                control: rgb(0x66798f).into(),
                focus: rgb(0x1356a4).into(),
            },
            accent: rgb(0x1356a4).into(),
            editing: Editing {
                selection: rgba(0x1356a42b).into(),
                find_match: rgba(0xe8ab4138).into(),
                find_current: rgba(0xe8ab4154).into(),
                find_underline: rgb(0x87400f).into(),
                caret: rgb(0x172335).into(),
            },
            syntax: Syntax {
                keyword: rgb(0x8b2a54).into(),
                string: rgb(0x286430).into(),
                comment: rgb(0x45596e).into(),
                number: rgb(0x87400f).into(),
                function: rgb(0x235892).into(),
                type_: rgb(0x6a3b8c).into(),
                math: rgb(0x693c91).into(),
            },
            ..Self::dark()
        }
    }

    pub fn dark() -> Self {
        Theme {
            dark: true,
            zoom: 1.,
            surface: Surfaces {
                canvas: rgb(0x0e1623).into(),
                raised: rgb(0x192434).into(),
                code: rgb(0x131e2e).into(),
            },
            text: TextColors {
                primary: rgb(0xebf2fa).into(),
                muted: rgb(0xabbdd0).into(),
                link: rgb(0x8bc3ff).into(),
                on_accent: rgb(0x0e1623).into(),
                tip: tip_color(rgb(0x0e1623).into(), rgb(0xabbdd0).into()),
            },
            border: Borders {
                subtle: rgb(0x40526a).into(),
                control: rgb(0x6f849b).into(),
                focus: rgb(0x8bc3ff).into(),
            },
            accent: rgb(0x8bc3ff).into(),
            editing: Editing {
                selection: rgba(0x8bc3ff33).into(),
                find_match: rgba(0xbe844730).into(),
                find_current: rgba(0xbe84474d).into(),
                find_underline: rgb(0xe4b17d).into(),
                caret: rgb(0xebf2fa).into(),
            },
            syntax: Syntax {
                keyword: rgb(0xf398c4).into(),
                string: rgb(0xa9d28b).into(),
                comment: rgb(0xabbdd0).into(),
                number: rgb(0xe4b17d).into(),
                function: rgb(0x8bc3ff).into(),
                type_: rgb(0xd3aaff).into(),
                math: rgb(0xc6a2ed).into(),
            },
            code_theme: crate::settings::CodeTheme::Tachyon,
            radius_small: rems(0.25),
            radius_medium: rems(0.5),
            text_size: px(15.),
            code_size: px(13.5),
            heading_sizes: [px(28.), px(23.), px(19.), px(17.), px(15.), px(14.)],
            code_font: tachyon_platform::monospace_font_candidates()[0].into(),
            content_width: px(820.),
            text_font: SYSTEM_FONT.into(),
        }
    }

    /// This theme with its sizes scaled for `zoom` instead of its current zoom. `content_width`
    /// is untouched: `Editor::render` resolves it fresh every frame from the window's current
    /// size (see its own doc comment), so scaling a stale value here would only be overwritten
    /// regardless, incorrectly for a percentage width (window-relative, not a zoom-scaled size).
    pub fn zoomed(mut self, zoom: f32) -> Self {
        let factor = zoom / self.zoom;
        self.text_size *= factor;
        self.code_size *= factor;
        for size in &mut self.heading_sizes {
            *size *= factor;
        }
        self.zoom = zoom;
        self
    }

    /// A length given at 100 % zoom, at this theme's zoom.
    pub fn scaled(&self, length: Pixels) -> Pixels {
        length * self.zoom
    }

    /// Inline style for a run of rendered text.
    pub fn highlight(&self, style: Style) -> HighlightStyle {
        let mut h = HighlightStyle::default();
        if style.contains(Style::STRONG) {
            h.font_weight = Some(FontWeight::BOLD);
        }
        if style.contains(Style::EMPHASIS) {
            h.font_style = Some(FontStyle::Italic);
        }
        if style.contains(Style::STRIKETHROUGH) {
            h.strikethrough =
                Some(StrikethroughStyle { thickness: px(1.), color: Some(self.text.muted) });
        }
        if style.contains(Style::UNDERLINE) {
            h.underline = Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false });
        }
        if style.contains(Style::HIGHLIGHT) {
            h.background_color =
                Some(if self.dark { rgba(0xb453_0978).into() } else { rgba(0xfef0_8ad8).into() });
        }
        if style.contains(Style::CODE) {
            h.background_color = Some(self.surface.code);
        }
        if style.contains(Style::LINK) || style.contains(Style::IMAGE) {
            h.color = Some(self.text.link);
            h.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(self.text.link),
                wavy: false,
            });
        }
        if style.contains(Style::MATH) {
            h.color = Some(self.syntax.math);
            h.font_style = Some(FontStyle::Italic);
        }
        if style.contains(Style::HTML) {
            h.color = Some(self.text.muted);
        }
        if style.contains(Style::FOOTNOTE_REF) {
            h.color = Some(self.text.link);
        }
        let s = &self.syntax;
        let tokens = [
            (Style::KEYWORD, s.keyword),
            (Style::STRING, s.string),
            (Style::COMMENT, s.comment),
            (Style::NUMBER, s.number),
            (Style::FUNCTION, s.function),
            (Style::TYPE, s.type_),
        ];
        if let Some(&(token, color)) = tokens.iter().find(|&&(token, _)| style.contains(token)) {
            h.color = Some(color);
            if token == Style::COMMENT {
                h.font_style = Some(FontStyle::Italic);
            }
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Hsla, Rgba};

    use super::Theme;

    /// 8-bit sRGB channels and alpha.
    fn channels(color: Hsla) -> ([f32; 3], f32) {
        let Rgba { r, g, b, a } = Rgba::from(color);
        ([r, g, b].map(|c| (c * 255.).round()), a)
    }

    /// `color` blended over the opaque `surface` in 8-bit sRGB, as TOKENS_PROPOSAL.md measures.
    fn over(color: Hsla, surface: Hsla) -> [f32; 3] {
        let ((fg, a), (bg, _)) = (channels(color), channels(surface));
        [0, 1, 2].map(|i| (a * fg[i] + (1. - a) * bg[i]).round())
    }

    fn luminance(rgb: [f32; 3]) -> f32 {
        let [r, g, b] = rgb.map(|c| {
            let c = c / 255.;
            if c <= 0.039_28 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// WCAG 2.x contrast ratio.
    fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    fn opaque(color: Hsla) -> [f32; 3] {
        channels(color).0
    }

    /// Every documented pair, for one theme: returns the failures.
    fn failures(theme: &Theme) -> Vec<String> {
        let t = &theme.text;
        let s = &theme.syntax;
        let texts = [
            ("text.primary", t.primary),
            ("text.muted", t.muted),
            ("text.link", t.link),
            ("syntax.keyword", s.keyword),
            ("syntax.string", s.string),
            ("syntax.comment", s.comment),
            ("syntax.number", s.number),
            ("syntax.function", s.function),
            ("syntax.type", s.type_),
            ("syntax.math", s.math),
        ];
        let surfaces = [
            ("canvas", theme.surface.canvas),
            ("raised", theme.surface.raised),
            ("code", theme.surface.code),
        ];
        let e = &theme.editing;
        let mut failures = Vec::new();
        let mut check = |what: String, ratio: f32, min: f32| {
            if ratio < min {
                failures.push(format!("{what}: {ratio:.2} < {min}"));
            }
        };
        for (surface_name, surface) in surfaces {
            let bg = opaque(surface);
            for (name, color) in texts {
                check(format!("{name} on {surface_name}"), contrast(opaque(color), bg), 4.5);
                // Text stays readable over the translucent editing highlights too.
                for (fill_name, fill) in [
                    ("selection", e.selection),
                    ("find_match", e.find_match),
                    ("find_current", e.find_current),
                ] {
                    let blended = over(fill, surface);
                    check(
                        format!("{name} over {fill_name} on {surface_name}"),
                        contrast(opaque(color), blended),
                        4.5,
                    );
                }
            }
            for (name, color) in [
                ("border.control", theme.border.control),
                ("border.focus", theme.border.focus),
                ("editing.caret", e.caret),
                ("editing.find_underline", e.find_underline),
            ] {
                check(format!("{name} on {surface_name}"), contrast(opaque(color), bg), 3.);
            }
            let under_match = over(e.find_match, surface);
            check(
                format!("find_underline over find_match on {surface_name}"),
                contrast(opaque(e.find_underline), under_match),
                3.,
            );
        }
        check(
            "text.on_accent on accent".to_owned(),
            contrast(opaque(t.on_accent), opaque(theme.accent)),
            4.5,
        );
        failures
    }

    #[test]
    fn both_themes_meet_the_documented_contrast() {
        for theme in [Theme::light(), Theme::dark()] {
            let failures = failures(&theme);
            assert!(failures.is_empty(), "dark={}: {failures:#?}", theme.dark);
        }
    }

    #[test]
    fn the_check_catches_a_failing_pair() {
        let mut theme = Theme::light();
        theme.text.muted = theme.surface.code;
        assert!(failures(&theme).iter().any(|f| f.starts_with("text.muted on code")));
    }

    #[test]
    fn the_tip_color_is_a_partial_blend_toward_muted() {
        for theme in [Theme::light(), Theme::dark()] {
            let (canvas, muted, tip) =
                (opaque(theme.surface.canvas), opaque(theme.text.muted), opaque(theme.text.tip));
            assert_ne!(tip, canvas, "dark={}: indistinguishable from the background", theme.dark);
            assert_ne!(tip, muted, "dark={}: as strong as muted text", theme.dark);
            let (canvas_to_tip, canvas_to_muted) = (contrast(tip, canvas), contrast(muted, canvas));
            assert!(
                canvas_to_tip > 1.5 && canvas_to_tip < canvas_to_muted,
                "dark={}: tip contrast {canvas_to_tip:.2} should sit between barely-there and \
                 muted's {canvas_to_muted:.2}",
                theme.dark
            );
        }
    }
}

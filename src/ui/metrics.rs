//! Every size and colour the shell draws with, in one value.
//! A later skin changes this value, not the screens. Sizes are logical px and follow the approved
//! mockups (`docs/mockups/tokens.css`), which take most of them from the toolkit.
use mdshared_ui::gfx::Rgb;
use mdshared_ui::appearance::{AccentFrom, Scheme};
use mdshared_ui::theme::{Palette, DARK, LIGHT};
use mdshared_ui::tokens::accented;

/// The shell's sizes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// The title row (chrome.rs TITLE_H).
    pub title_h: f32,
    /// The app mark at the left of the title row: its width, icon and text size.
    pub mark_w: f32,
    pub mark_icon: f32,
    pub mark_text: f32,
    /// The title row's search field: its widest, its narrowest before it is left out, its height
    /// and the gap to what is left of it.
    pub search_w: f32,
    pub search_min: f32,
    pub search_h: f32,
    pub search_gap: f32,
    /// The rail: its width, one button, the icon in it, the avatar at its foot.
    pub rail_w: f32,
    pub rail_btn: f32,
    pub rail_pitch: f32,
    pub rail_icon: f32,
    pub rail_avatar: f32,
    /// The rail button's selected mark: width and how far it stays from the button's ends.
    pub mark_bar_w: f32,
    pub mark_bar_inset: f32,
    /// The sidebar: width at first, least width open, the strip it folds to.
    pub sidebar_w: f32,
    pub sidebar_min: f32,
    pub strip_w: f32,
    /// The message list: width at first and least width; the reader's least width.
    pub list_w: f32,
    pub list_min: f32,
    pub reader_min: f32,
    /// The sidebar's account head, Compose button, foot (fold button) and inner padding.
    pub head_h: f32,
    pub head_avatar: f32,
    pub compose_h: f32,
    pub foot_h: f32,
    pub side_pad: f32,
    /// A tree row (pane.rs ROW_H), the pitch between rows (pane.rs ROW), the indent per level,
    /// the chevron's size and the icon's.
    pub row_h: f32,
    pub row_pitch: f32,
    pub indent: f32,
    pub chevron: f32,
    pub icon: f32,
    /// One button of the folded strip (36 high, 40 wide) and the pitch between them.
    pub strip_btn: f32,
    pub strip_btn_w: f32,
    pub strip_pitch: f32,
    /// A small count badge (rail and strip) and a dot.
    pub badge_h: f32,
    pub dot: f32,
    /// Corner radius of a button or a row (tokens Sizes.radius).
    pub radius: f32,
    /// Type sizes: list rows and fields, small text, a section label, a pane title.
    pub text: f32,
    pub text_small: f32,
    pub text_label: f32,
    pub text_caption: f32,
    pub text_secondary: f32,
    pub text_title: f32,
    pub text_display: f32,
    pub text_scale: f32,
    pub data_row_scale: f32,
    /// A pane's head (pane.rs HEAD).
    pub pane_head: f32,
    /// The message list: a date heading's height and the avatar tile in a row (the row's own
    /// height is the density setting's, `mail::row_height`).
    pub list_head: f32,
    pub list_avatar: f32,
    /// The reader: its toolbar, the sender's avatar, the subject's size, the body's text size
    /// and where the body starts (lined up with the sender's name, as in the mockups).
    pub toolbar_h: f32,
    pub reader_avatar: f32,
    pub text_subject: f32,
    pub text_body: f32,
    pub body_x: f32,
    /// An attachment card.
    pub att_w: f32,
    pub att_h: f32,
}

impl Metrics {
    pub const DEFAULT: Metrics = Metrics {
        title_h: mdshared_ui::chrome::TITLE_H,
        mark_w: 150.0,
        mark_icon: 16.0,
        mark_text: 13.0,
        search_w: 520.0,
        search_min: 120.0,
        search_h: 30.0,
        search_gap: 10.0,
        rail_w: 52.0,
        rail_btn: 40.0,
        rail_pitch: 42.0,
        rail_icon: 20.0,
        rail_avatar: 28.0,
        mark_bar_w: 3.0,
        mark_bar_inset: 11.0,
        sidebar_w: 232.0,
        sidebar_min: 180.0,
        strip_w: 52.0,
        list_w: 381.0,
        list_min: 280.0,
        reader_min: 320.0,
        head_h: 48.0,
        head_avatar: 32.0,
        compose_h: 32.0,
        foot_h: 40.0,
        side_pad: 8.0,
        row_h: mdshared_ui::pane::ROW_H,
        row_pitch: mdshared_ui::pane::ROW,
        indent: 18.0,
        chevron: 12.0,
        icon: 16.0,
        strip_btn: 36.0,
        strip_btn_w: 40.0,
        strip_pitch: 38.0,
        badge_h: 18.0,
        dot: 6.0,
        radius: 5.0,
        text: 13.0,
        text_small: 12.0,
        text_label: 11.0,
        text_caption: 11.5,
        text_secondary: 12.5,
        text_title: 14.0,
        text_display: 28.0,
        text_scale: 1.0,
        data_row_scale: 1.0,
        pane_head: mdshared_ui::pane::HEAD,
        list_head: 30.0,
        list_avatar: 32.0,
        toolbar_h: 44.0,
        reader_avatar: 40.0,
        text_subject: 22.0,
        text_body: 14.0,
        body_x: 76.0,
        att_w: 220.0,
        att_h: 52.0,
    };

    pub fn apply_readability(&mut self, prefs: &crate::settings::Settings) {
        let standard = Self::DEFAULT;
        let scale = crate::a11y::font_scale(&prefs.str("fontSize", "medium"));
        self.text_scale = scale;
        self.text = standard.text * scale;
        self.text_small = standard.text_small * scale;
        self.text_label = standard.text_label * scale;
        self.text_caption = standard.text_caption * scale;
        self.text_secondary = standard.text_secondary * scale;
        self.text_title = standard.text_title * scale;
        self.text_display = standard.text_display * scale;
        self.text_subject = standard.text_subject * scale;
        self.text_body = standard.text_body * crate::a11y::A11y::from(&prefs.prefs, Default::default()).text_factor();
        self.mark_text = standard.mark_text * scale;
        self.head_h = standard.head_h.max((self.text + self.text_small) * 1.25 + 8.0);
        self.att_h = standard.att_h + 32.0 * (scale - 1.0).max(0.0);
        self.row_h = standard.row_h * scale.max(1.0);
        self.row_pitch = standard.row_pitch * scale.max(1.0);
        let density = match prefs.str("density", "regular").as_str() {
            "extra-compact" => 0.76,
            "compact" => 0.88,
            "comfortable" => 1.15,
            _ => 1.0,
        };
        self.data_row_scale = density * scale.max(1.0);
    }

    pub fn composer_text_size(&self) -> f32 { Self::DEFAULT.text_body * self.text_scale }
}

impl Default for Metrics {
    fn default() -> Metrics { Metrics::DEFAULT }
}

/// The shell's colours: the toolkit's palette (light or dark) and the few mdmail adds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colours {
    pub pal: Palette,
    /// Avatar tiles (the mockups' --tile-1..10).
    pub tiles: [Rgb; 10],
}

const TILES: [Rgb; 10] = [
    [0x0f, 0x6c, 0xbd], [0x87, 0x64, 0xb8], [0xc2, 0x39, 0xb3], [0xca, 0x50, 0x10], [0x49, 0x82, 0x05],
    [0x03, 0x83, 0x87], [0x98, 0x6f, 0x0b], [0x4f, 0x6b, 0xed], [0x3b, 0x3b, 0x3b], [0xc4, 0x31, 0x4b],
];

/// The brand colour (mdmail's "Letter Pocket" identity), brown #a45139: the mark's tile in
/// `ui/mdmail.svg`, under its cream envelope; white reads on it at 5.5:1. The accent is the
/// kit's own accent per theme (an accent is both a fill and ink in this chrome).
pub const BRAND: Rgb = [0xa4, 0x51, 0x39];
/// Light: #af553b, white text on it 5.0:1, and 4.5:1 or better as ink on every light surface.
pub const ACCENT_LIGHT: Rgb = [0xaf, 0x55, 0x3b];
/// Dark: a deeper terracotta of the brand, #dc7b53: 4.66:1 or better on the page, the bar and
/// the popup, and black text on it 7.0:1.
pub const ACCENT_DARK: Rgb = [0xdc, 0x7b, 0x53];

/// A theme's palette with the brand accent. The toolkit's `accented` derives the selected row,
/// the selection and the text on the accent from it, as it does for a chosen accent.
pub fn branded(dark: bool) -> Palette {
    if dark { accented(&DARK, ACCENT_DARK) } else { accented(&LIGHT, ACCENT_LIGHT) }
}

/// The scheme Settings > Appearance > Theme names: "light", "dark", "warm", "cool", or "system"
/// (the system's mode, `system_dark`; dark when it cannot be told). Anything else is dark.
pub fn scheme_of(setting: &str, system_dark: Option<bool>) -> Scheme {
    match setting {
        "light" => Scheme::Light,
        "warm" => Scheme::Warm,
        "cool" => Scheme::Cool,
        "system" => if system_dark.unwrap_or(true) { Scheme::Dark } else { Scheme::Light },
        _ => Scheme::Dark,
    }
}

/// The accent the settings name: "theme" (the brand), "system" (Windows' accent), "#rrggbb", or
/// "custom" with `custom` the colour typed. Anything unreadable is the theme's own.
pub fn accent_of(setting: &str, custom: &str) -> AccentFrom {
    let named = if setting == "custom" { custom } else { setting };
    match AccentFrom::from_name(named) {
        Some(a @ (AccentFrom::Theme | AccentFrom::System | AccentFrom::Custom(_))) => a,
        _ => AccentFrom::Theme,
    }
}

/// A scheme's palette with the brand accent, or with the accent chosen (`system` is the system's
/// accent colour, when it gives one: the brand stays without it). The toolkit's `accented` makes
/// the colour legible on the scheme's page and derives the selected row and the selection.
pub fn themed(scheme: Scheme, accent: AccentFrom, system: Option<Rgb>) -> Palette {
    let brand = if scheme.is_dark() { ACCENT_DARK } else { ACCENT_LIGHT };
    accent.apply(&accented(&scheme.palette(), brand), system, None)
}

impl Colours {
    pub fn new(dark: bool) -> Colours {
        Colours { pal: branded(dark), tiles: TILES }
    }

    /// The colours the settings choose: the theme (`theme`: light, dark, warm, cool or system),
    /// the accent (`accent`, and `accent_custom` for "custom").
    pub fn resolve(theme: &str, system_dark: Option<bool>, accent: &str, accent_custom: &str) -> Colours {
        let from = accent_of(accent, accent_custom);
        let system = if from == AccentFrom::System { mdshared_ui::platform::system_accent() } else { None };
        Colours { pal: themed(scheme_of(theme, system_dark), from, system), tiles: TILES }
    }

    /// The tile colour for a name: the same name always gets the same tile.
    pub fn tile(&self, name: &str) -> Rgb {
        let h = name.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
        self.tiles[(h % self.tiles.len() as u32) as usize]
    }

    /// Card and well fill (tokens.css --card-fill): the field colour on light, the bar on dark.
    pub fn card_fill(&self) -> Rgb {
        if self.pal.dark { self.pal.bar } else { self.pal.field }
    }
}

/// Bulwark's Appearance > Light or dark from the setting's value and the system's mode (when
/// known): "light", "dark" or "system"; anything else is dark, as `crate::theme_is_dark` has it.
pub fn dark_from(setting: &str, system_dark: Option<bool>) -> bool { scheme_of(setting, system_dark).is_dark() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_picks_the_palette() {
        assert!(!dark_from("light", Some(true)));
        assert!(dark_from("dark", Some(false)));
        assert!(!dark_from("system", Some(false)));
        assert!(dark_from("system", None), "an unknown system mode is dark, as theme_is_dark has it");
        assert!(dark_from("", None));
        assert_eq!(Colours::new(true).pal, branded(true));
        assert_eq!(Colours::new(false).pal, branded(false));
    }

    #[test]
    fn the_theme_and_the_accent_settings_make_the_palette() {
        // the defaults are the brand palettes
        assert_eq!(Colours::resolve("dark", None, "theme", "").pal, branded(true));
        assert_eq!(Colours::resolve("light", None, "theme", "").pal, branded(false));
        assert_eq!(Colours::resolve("system", Some(false), "theme", "").pal, branded(false));
        // Warm and Cool are light schemes: the toolkit's own colours, the brand accent
        for (name, scheme) in [("warm", Scheme::Warm), ("cool", Scheme::Cool)] {
            let p = Colours::resolve(name, Some(true), "theme", "").pal;
            assert!(!p.dark && !dark_from(name, Some(true)), "{name} is light even when Windows is dark");
            assert_eq!(p.page, scheme.palette().page);
            assert_eq!(p.accent, ACCENT_LIGHT);
            assert_ne!(p.page, LIGHT.page);
        }
        // a chosen accent replaces the brand's, and stays legible on the page
        for (name, dark) in [("light", false), ("dark", true), ("warm", false), ("cool", false)] {
            for hex in ["#0f7b5f", "#7a3fbf", "#c42b1c", "#c8590a", "#a0287a", "#4a5560", "#ffff00", "#000000"] {
                let p = Colours::resolve(name, None, hex, "").pal;
                assert_eq!(p.dark, dark);
                assert_ne!(p.accent, if dark { ACCENT_DARK } else { ACCENT_LIGHT }, "{name} {hex}");
                assert!(ratio(p.accent, p.page) >= 4.5, "{name} {hex}: accent on the page {}", ratio(p.accent, p.page));
                assert!(ratio(p.accent, p.on_accent) >= 4.5, "{name} {hex}: text on the accent");
            }
        }
        // "custom" reads the typed colour; a bad one is the brand
        assert_eq!(Colours::resolve("light", None, "custom", "#0f7b5f").pal, Colours::resolve("light", None, "#0f7b5f", "").pal);
        assert_eq!(Colours::resolve("light", None, "custom", "green").pal, branded(false));
        assert_eq!(Colours::resolve("light", None, "nonsense", "").pal, branded(false));
        // the system's accent: without one the brand stays
        assert_eq!(accent_of("system", ""), AccentFrom::System);
    }

    /// WCAG contrast of two colours.
    fn ratio(a: Rgb, b: Rgb) -> f32 {
        let l = |c: Rgb| {
            let f = |v: u8| { let v = v as f32 / 255.0; if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
            0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
        };
        let (x, y) = (l(a), l(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn the_default_accent_is_the_brand_and_reads() {
        assert_eq!(branded(false).accent, ACCENT_LIGHT);
        assert_eq!(branded(true).accent, ACCENT_DARK);
        for dark in [true, false] {
            let p = branded(dark);
            // the accent as ink on every surface it is drawn on, and the text on an accent fill
            for ground in [p.page, p.bar, p.pane, p.popup, p.field] {
                assert!(ratio(p.accent, ground) >= 4.5, "dark {dark}: accent on {ground:?} is {}", ratio(p.accent, ground));
            }
            assert!(ratio(p.accent, p.on_accent) >= 4.5, "dark {dark}: text on the accent");
            assert!(ratio(p.text, p.on) >= 4.5, "dark {dark}: text on the selected row");
            assert!(ratio(p.text, p.selection) >= 3.0, "dark {dark}: text in the selection");
        }
        // the brand colour itself under white text
        assert!(ratio(BRAND, [255, 255, 255]) >= 4.5);
    }

    #[test]
    fn a_name_keeps_its_tile() {
        let c = Colours::new(false);
        assert_eq!(c.tile("Robin Ashgrove"), c.tile("Robin Ashgrove"));
        assert!(c.tiles.contains(&c.tile("")));
    }

    #[test]
    fn the_panes_fit_the_least_window() {
        // the window's least width (ui::MIN_W) holds the rail, the folded strip and the panes at
        // their least sizes
        let m = Metrics::DEFAULT;
        assert!(m.rail_w + m.strip_w + m.list_min <= super::super::MIN_SIZE.0);
        assert!(m.sidebar_min > m.strip_w);
    }
}

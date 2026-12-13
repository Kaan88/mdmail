//! Plain view data the logic hands to the UI: settings pages, colours and decoded pixels.
//! Nothing here depends on a UI toolkit; the new UI (docs/UI-TOOLKIT-EVAL.md, U2-U4) maps these
//! onto its own widgets.

/// Settings pages and search results shared by account, security and desktop settings.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SettingRow {
    pub kind: String,
    pub key: String,
    pub label: String,
    pub desc: String,
    pub options: Vec<String>,
    pub index: i32,
    pub on: bool,
    pub text: String,
    pub filter_summary: Option<Box<crate::filters_x::CardSummary>>,
}

pub(crate) fn secret_setting(key: &str) -> bool {
    matches!(key, "ai.key" | "ai.openaiKey" | "ai.anthropicKey" | "admin.key" | "server.sec.shown" | "server.sec.pw.otp" | "server.sec.totp.code"
        | crate::security::QR_KEY | crate::security::TOTP_SECRET_KEY | crate::security::TOTP_URI_KEY)
        || (key.starts_with("ai.c.") && key.ends_with(".key"))
}

impl std::fmt::Debug for SettingRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = if self.kind == "password" || secret_setting(&self.key) { "<redacted>" } else { &self.text };
        f.debug_struct("SettingRow").field("kind", &self.kind).field("key", &self.key)
            .field("label", &self.label).field("desc", &self.desc).field("options", &self.options)
            .field("index", &self.index).field("on", &self.on).field("text", &text).finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingTab {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub header: String,
    pub indent: i32,
}

/// Shared row-major RGBA pixels for decoded avatars, contact photos and file thumbnails.
pub type Raster = std::sync::Arc<image::RgbaImage>;

/// An sRGB colour with alpha: a calendar's tint, a tag's, an account's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn from_rgb_u8(r: u8, g: u8, b: u8) -> Self { Color { r, g, b, a: 255 } }
    pub const fn from_argb_u8(a: u8, r: u8, g: u8, b: u8) -> Self { Color { r, g, b, a } }
    /// `0xAARRGGBB`.
    pub const fn from_argb_encoded(v: u32) -> Self { Color { a: (v >> 24) as u8, r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8 } }
    pub const fn red(self) -> u8 { self.r }
    pub const fn green(self) -> u8 { self.g }
    pub const fn blue(self) -> u8 { self.b }
    pub const fn alpha(self) -> u8 { self.a }
    /// The same colour at `alpha` (0.0..=1.0) opacity.
    pub fn with_alpha(self, alpha: f32) -> Self { Color { a: (alpha.clamp(0.0, 1.0) * 255.0).round() as u8, ..self } }
}

/// Keys the logic hands to the UI to replay (a key the email view caught, `mailview::parse_key`).
pub mod input {
    /// A modifier held with the key.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Modifier {
        Control,
        Shift,
        Alt,
    }

    /// The key: a named one, or the text of a character key.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Key {
        Escape,
        Delete,
        F5,
        F9,
        LeftArrow,
        RightArrow,
        Text(String),
    }
}

#[cfg(test)]
mod tests {
    use super::Color;

    #[test]
    fn colour_encodings_agree() {
        assert_eq!(Color::from_argb_encoded(0xff102030), Color::from_rgb_u8(0x10, 0x20, 0x30));
        assert_eq!(Color::from_rgb_u8(1, 2, 3).with_alpha(0.12).alpha(), 31);
    }
}

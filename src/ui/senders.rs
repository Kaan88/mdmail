//! Sender pictures and the spam score badge shared by mail rows and the reader.
use super::{list::draw_tile, metrics::Colours};
use crate::avatars;
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::infobar::{self, Severity};

pub struct Look {
    pub access: std::sync::Arc<avatars::Access>,
    pub client: Option<std::sync::Arc<crate::jmap::Client>>,
    pub scope: String,
    pub pictures: bool,
    pub junk_folder: bool,
    pub contacts_loading: bool,
    pub high_contrast: bool,
}

impl Look {
    pub fn picture(&self, sender: &avatars::Sender) -> Option<avatars::Pic> {
        if !self.pictures { return None; }
        let in_junk;
        let sender = if self.junk_folder && !sender.junk {
            in_junk = avatars::Sender { junk: true, ..sender.clone() };
            &in_junk
        } else { sender };
        avatars::get(sender, &self.access, self.contacts_loading, self.client.as_ref(), &self.scope)
    }

}

pub fn avatar(p: &mut Painter, cols: &Colours, r: Rect, name: &str, initials: &str, pic: Option<&avatars::Pic>) {
    let Some(pic) = pic else { return draw_tile(p, cols, r, name, initials) };
    let radius = (r.w * 0.23).round();
    if pic.logo {
        p.rbox(r, radius, [255; 3]);
        let inner = r.inset((r.w * 0.14).round());
        let (w, h) = (pic.image.width() as f32, pic.image.height() as f32);
        let scale = (inner.w / w).min(inner.h / h);
        let dst = Rect::new(inner.cx() - w * scale / 2.0, inner.cy() - h * scale / 2.0, w * scale, h * scale);
        p.image(pic.image.as_raw(), pic.image.width(), pic.image.height(), dst, 0.0, 1.0);
    } else {
        p.rbox(r, radius, cols.tile(name));
        p.image(pic.image.as_raw(), pic.image.width(), pic.image.height(), r, radius, 1.0);
    }
}

const CHIP_FONT: f32 = 11.5;

pub fn clean_width(p: &mut Painter, text: &str) -> f32 {
    (16.0 + p.measure(Face::Ui, CHIP_FONT, text)).ceil()
}

/// The spam chip's tone: green for clean, amber for suspicious, red for spam.
pub fn score_severity(verdict: &str) -> Severity {
    match verdict { "spam" => Severity::Error, "suspicious" => Severity::Warning, _ => Severity::Success }
}

pub fn score_badge(p: &mut Painter, cols: &Colours, x: f32, cy: f32, width: f32, label: &str, sev: Severity, hc: bool) {
    let r = Rect::new(x, cy - 9.0, width, 18.0);
    let tone = infobar::severity_colors_in(sev, &cols.pal, hc);
    p.frame(r, 9.0, tone.fill, tone.line);
    p.text_center(Face::Ui, CHIP_FONT, r, label, tone.ink);
}

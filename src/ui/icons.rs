//! The shell's icons: SVG path data on the toolkit's 16 px grid, stroked by `Painter::icon`.
//! Copied from the approved mockups (`docs/mockups/icons.css`), which take them from the
//! toolkit's `glyph.rs` or draw them on the same grid; the comment says which.

pub use mdshared_ui::glyph::{BOX, CLOCK, FILTER, GEAR, LOCK, SHIELD};

/// Six joined teeth around a circular bore, on the toolkit's 16 px stroke grid.
pub const SETTINGS_GEAR: &str = "M6.37 3.27L6.71 1.37L9.29 1.37L9.63 3.27\
    L11.28 4.23L13.09 3.57L14.38 5.8L12.91 7.05L12.91 8.95L14.38 10.2L13.09 12.43L11.28 11.77\
    L9.63 12.73L9.29 14.63L6.71 14.63L6.37 12.73L4.72 11.77L2.91 12.43L1.62 10.2L3.09 8.95\
    L3.09 7.05L1.62 5.8L2.91 3.57L4.72 4.23zM10.25 8a2.25 2.25 0 1 0-4.5 0a2.25 2.25 0 1 0 4.5 0z";

#[cfg(test)]
#[test]
fn rail_settings_gear_renders_inside_its_box_with_an_open_bore() {
    use super::{layout::RailItem, metrics::{Colours, Metrics}};
    use mdshared_ui::gfx::{Gfx, Painter};

    let mut gfx = Gfx::new();
    let size = Metrics::DEFAULT.rail_icon;
    let margin = 3.0;
    let center = margin + size / 2.0;
    assert_eq!(RailItem::Settings.icon(), SETTINGS_GEAR);
    for scale in [1.0, 1.5, 2.0] {
        for dark in [false, true] {
            let pal = Colours::new(dark).pal;
            let side = ((size + 2.0 * margin) * scale).ceil() as u32;
            let mut bmp = mdshared_text::Bitmap::new(side, side);
            bmp.clear(pal.title);
            Painter::new(&mut bmp, &mut gfx, scale).icon(RailItem::Settings.icon(), size, center, center, pal.text);
            let background = [pal.title[2], pal.title[1], pal.title[0], 255];
            let min = (margin * scale).floor() as usize;
            let max = ((margin + size) * scale).ceil() as usize;
            let middle = (center * scale) as usize;
            let mut ink = 0;
            for (i, pixel) in bmp.pixels.chunks_exact(4).enumerate() {
                if pixel == background { continue; }
                let (x, y) = (i % side as usize, i / side as usize);
                assert!((min..max).contains(&x) && (min..max).contains(&y), "{scale}x, dark={dark}, {x},{y}");
                let bore = middle - 1..=middle;
                assert!(!bore.contains(&x) || !bore.contains(&y), "{scale}x, dark={dark}: the bore is open");
                ink += 1;
            }
            assert!(ink >= 60, "{scale}x, dark={dark}: the gear rasterized");
        }
    }
}

/// invented
pub const MAIL: &str = "M2.5 3.5h11a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1zM1.8 4.3L8 9l6.2-4.7";
/// invented
pub const CALENDAR: &str = "M2.5 3.5h11a.5 .5 0 0 1 .5 .5v9a.5 .5 0 0 1-.5 .5h-11a.5 .5 0 0 1-.5-.5V4a.5 .5 0 0 1 .5-.5zM2 6.5h12M5 2v3M11 2v3M4.5 9h1M7.5 9h1M10.5 9h1M4.5 11.5h1M7.5 11.5h1";
/// invented
pub const CONTACTS: &str = "M3.5 1.5h9a.5 .5 0 0 1 .5 .5v12a.5 .5 0 0 1-.5 .5h-9a.5 .5 0 0 1-.5-.5V2a.5 .5 0 0 1 .5-.5zM6.3 6.3a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0-3.4 0zM5 11.5c.4-1.5 1.5-2.3 3-2.3s2.6 .8 3 2.3M1.5 4h1.5M1.5 8h1.5M1.5 12h1.5";
/// toolkit glyph.rs
pub const FOLDER: &str = "M1.5 4a1 1 0 0 1 1-1h3.2l1.5 1.5h6.3a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z";
/// invented
pub const BELL: &str = "M4 11V7.5a4 4 0 0 1 8 0V11l1.2 1.5H2.8zM6.5 14h3";
pub const SPARKLE: &str = "M8 2l1.2 3.1 3.1 1.2-3.1 1.2L8 10.7 6.8 7.5 3.7 6.3l3.1-1.2z M12.7 10l.5 1.5 1.5.5-1.5.5-.5 1.5-.5-1.5-1.5-.5 1.5-.5z";
/// The toolkit's sidebar outline with the divider on the right.
pub const SIDEBAR_RIGHT: &str = "M2 2.5h12a.5 .5 0 0 1 .5 .5v10a.5 .5 0 0 1-.5 .5H2a.5 .5 0 0 1-.5-.5V3a.5 .5 0 0 1 .5-.5zM10.5 2.5v11";
pub const HEART: &str = "M8 13.5L2.8 8.4a3 3 0 0 1 4.3-4.3L8 5l.9-.9a3 3 0 0 1 4.3 4.3z";
pub const FLAG: &str = "M4 14V2.5h8l-1.5 2.8L12 8H4";
pub const BRIEFCASE: &str = "M2 5h12v8H2zM6 5V3h4v2M2 8.5h12M7 8.5v1h2v-1";
pub const MESSAGE: &str = "M2.5 3h11v8.5H7L4 14v-2.5H2.5zM5 6h6M5 8.5h4";
/// invented
pub const INBOX: &str = "M2 9.5l1.8-6a.6 .6 0 0 1 .6-.5h7.2a.6 .6 0 0 1 .6 .5L14 9.5V13a.5 .5 0 0 1-.5 .5h-11A.5 .5 0 0 1 2 13zM2 9.5h3.5l1 1.8h3l1-1.8H14";
/// Two short bars stacked at the lower right of a combined sidebar view's glyph.
pub const COMBINED_VIEW_MARK: &str = "M9.6 12.1h4.9M9.6 14.5h4.9";
/// Stacked layers (combined All mail view, fx-mail-sidebar-groups).
pub const LAYERS: &str = "M2.5 5.5L8 2.5l5.5 3L8 8.5zM2.5 8.5L8 11.5l5.5-3M2.5 11l5.5 3 5.5-3";
/// Envelope base for the combined Unread view (paired with a top-right dot).
pub const UNREAD_ENVELOPE: &str = "M1.5 4.5h10.5a1 1 0 0 1 1 1v6.5a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1V4.5zM1.6 5.3l5.4 4 5.4-4";
/// Pre-composed 16 px combined-view icons (base glyph at 74% upper-left + stacked lower-right mark),
/// shared across the sidebar, folded strip, and grouped folder menu.
pub const COMBINED_INBOX: &str = "M2.22 6.81l1.33-4.44a0.44 0.44 0 0 1 0.44-0.37h5.33a0.44 0.44 0 0 1 0.44 0.37L11.1 6.81V9.4a0.37 0.37 0 0 1-0.37 0.37h-8.14A0.37 0.37 0 0 1 2.22 9.4zM2.22 6.81h2.59l0.74 1.33h2.22l0.74-1.33H11.1M9.6 12.1h4.9M9.6 14.5h4.9";
pub const COMBINED_UNREAD: &str = "M1.85 3.11h7.77a0.74 0.74 0 0 1 0.74 0.74v4.81a0.74 0.74 0 0 1-0.74 0.74H2.59a0.74 0.74 0 0 1-0.74-0.74V3.11zM1.92 3.7l4.18 2.96 4.18-2.96M11.3 2.3a0.8 0.8 0 1 0 1.6 0a0.8 0.8 0 1 0-1.6 0zM9.6 12.1h4.9M9.6 14.5h4.9";
pub const COMBINED_STAR: &str = "M6.66 1.11l1.41 2.89 3.18 0.44-2.29 2.22 0.52 3.18L6.66 8.36l-2.81 1.48 0.52-3.18-2.29-2.22 3.18-0.44zM9.6 12.1h4.9M9.6 14.5h4.9";
pub const COMBINED_ALL_MAIL: &str = "M2.59 3.85L6.66 1.63l4.07 2.22L6.66 6.07zM2.59 6.07L6.66 8.29l4.07-2.22M2.59 7.92l4.07 2.22 4.07-2.22M9.6 12.1h4.9M9.6 14.5h4.9";
/// invented
pub const STAR: &str = "M8 1.8l1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z";
/// invented
pub const DRAFT: &str = "M8 14.5H4a.5 .5 0 0 1-.5-.5V2a.5 .5 0 0 1 .5-.5h5L12.5 5v1.5M9 1.5V5h3.5M8.5 14l.4-1.7 3.6-3.6 1.3 1.3-3.6 3.6z";
/// invented
pub const SENT: &str = "M2 2.5l12 5.5-12 5.5 2-5.5zM4 8h5";
/// invented
pub const SEND: &str = "M2 2.5l12 5.5-12 5.5 2-5.5zM4 8h5";
/// invented
pub const ARCHIVE: &str = "M2 3h12v3H2zM3 6v7h10V6M6.5 8.5h3";
/// invented
pub const SPAM: &str = "M8 1.8l5.2 1.9v4c0 3.2-2.2 5.5-5.2 6.6-3-1.1-5.2-3.4-5.2-6.6v-4zM6 6l4 4M10 6l-4 4";
/// toolkit glyph.rs
pub const DELETE: &str = "M2.5 4h11M6 4V2.5a.5 .5 0 0 1 .5-.5h3a.5 .5 0 0 1 .5 .5V4M4 4l.6 9.4a.6 .6 0 0 0 .6 .6h5.6a.6 .6 0 0 0 .6-.6L12 4M6.7 6.6v4.8M9.3 6.6v4.8";
/// toolkit glyph.rs
pub const EDIT: &str = "M2.5 13.5l.700-3 7.5-7.5a1.3 1.3 0 0 1 1.8 0l.5 .5a1.3 1.3 0 0 1 0 1.800L5.5 12.800zM9.7 4l2.3 2.3";
/// toolkit glyph.rs
pub const PLUS: &str = "M3 8h10M8 3v10";
/// toolkit glyph.rs
pub const SEARCH: &str = "M2.5 7a4.5 4.5 0 1 0 9 0a4.5 4.5 0 1 0-9 0zM10.3 10.3L14 14";
/// toolkit glyph.rs
pub const SIDEBAR: &str = "M2 2.5h12a.5 .5 0 0 1 .5 .5v10a.5 .5 0 0 1-.5 .5H2a.5 .5 0 0 1-.5-.5V3a.5 .5 0 0 1 .5-.5zM5.5 2.5v11";
/// invented
pub const CHEV_DOUBLE: &str = "M8.5 3.5L4 8l4.5 4.5M12.5 3.5L8 8l4.5 4.5";
/// invented
pub const CHEV_LEFT: &str = "M10.2 3.5L5.7 8l4.5 4.5";
/// invented (the left one mirrored)
pub const CHEV_RIGHT: &str = "M5.8 3.5L10.3 8l-4.5 4.5";
/// invented
pub const PEOPLE: &str = "M3.5 5.5a2.2 2.2 0 1 0 4.4 0a2.2 2.2 0 1 0-4.4 0zM1.5 13.5c.3-2.4 2-3.8 4.2-3.8s3.9 1.4 4.2 3.8M10 3.6a2 2 0 1 1 .8 3.8M11.8 9.9c1.6 .4 2.6 1.7 2.7 3.6";
/// examples/purge_mockup.rs
pub const USER: &str = "M5.5 5.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0zM3 14c.4-2.7 2.4-4.2 5-4.2s4.6 1.5 5 4.2";
/// invented
pub const SIGN_OUT: &str = "M6.5 2.5h-3a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h3M10.5 5l3 3-3 3M13.5 8H6";
/// the mockups' ic-check-circle
pub const CHECK_CIRCLE: &str = "M2 8a6 6 0 1 0 12 0a6 6 0 1 0-12 0zM5.3 8.2l1.8 1.8 3.6-3.6";
/// toolkit glyph.rs
pub const CHECK: &str = "M3 8.5l3.2 3.2L13 5";
/// toolkit glyph.rs
pub const MORE: &str = "M3.075 8a.425 .425 0 1 0 .85 0a.425 .425 0 1 0-.85 0zM7.575 8a.425 .425 0 1 0 .85 0a.425 .425 0 1 0-.85 0zM12.075 8a.425 .425 0 1 0 .85 0a.425 .425 0 1 0-.85 0z";
/// toolkit glyph.rs
pub const RELOAD: &str = "M11.9 4.1A5.5 5.5 0 1 0 13.5 8M12.5 1.5v3h-3";
/// invented
pub const TAG: &str = "M2 2.5v5l6.5 6.5 5-5L7 2.5zM4.6 5a.5 .5 0 1 0 1 0a.5 .5 0 1 0-1 0z";
/// invented
pub const CLIP: &str = "M13 7.5L8 12.5a3 3 0 0 1-4.3-4.3l5.5-5.5a2 2 0 0 1 2.8 2.8L6.6 10.9a1 1 0 0 1-1.4-1.4l4.7-4.7";
/// toolkit glyph.rs
pub const BACK: &str = "M13 8H3M7 4L3 8l4 4";
/// invented
pub const REPLY: &str = "M6.5 4L2.5 8l4 4M2.5 8h6.5a4.5 4.5 0 0 1 4.5 4.5";
/// invented
pub const REPLY_ALL: &str = "M8.5 4L4.5 8l4 4M4.5 8h5a4 4 0 0 1 4 4M5 4L1 8l4 4";
/// invented
pub const FWD: &str = "M9.5 4l4 4-4 4M13.5 8H7a4.5 4.5 0 0 0-4.5 4.5";
/// invented
pub const MOVE_TO: &str = "M1.5 12V4a1 1 0 0 1 1-1h3.2l1.5 1.5h5.3a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1h-10a1 1 0 0 1-1-1zM5.5 9h5M8.5 7l2 2-2 2";
/// invented
pub const UNREAD: &str = "M2.5 4.5h7M2.5 8h11M2.5 11.5h11M11.5 4.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0z";
/// toolkit glyph.rs
pub const UP: &str = "M3.5 10.2L8 5.7l4.5 4.5";
/// toolkit glyph.rs
pub const DOWN: &str = "M3.5 5.8L8 10.3l4.5-4.5";
/// The whole day shown (lucide unfold-vertical): arrows out from a dashed middle line.
pub const UNFOLD_V: &str = "M8 14.5v-4M8 5.5v-4M1.5 8h1.5M6.5 8h-1M10.5 8h-1M14.5 8h-1.5M10 12.5l-2 2-2-2M10 3.5l-2-2-2 2";
/// Back to the set hours (lucide fold-vertical): arrows in towards the middle line.
pub const FOLD_V: &str = "M8 14.5v-4M8 5.5v-4M1.5 8h1.5M6.5 8h-1M10.5 8h-1M14.5 8h-1.5M10 12.5l-2-2-2 2M10 3.5l-2 2-2-2";
/// invented
pub const PDF: &str = "M8 14.5H4a.5 .5 0 0 1-.5-.5V2a.5 .5 0 0 1 .5-.5h5L12.5 5v9a.5 .5 0 0 1-.5 .5zM9 1.5V5h3.5M5.5 11.5c1.5-.8 3.3-3.6 3-5.3-.2-1-1.3-.8-1.2 .2.2 1.6 1.7 3.4 3.4 3.6 1 .1 1-.9 0-1-1.6-.2-4.2 1-5.2 2.5";
/// invented
pub const SHEET: &str = "M8 14.5H4a.5 .5 0 0 1-.5-.5V2a.5 .5 0 0 1 .5-.5h5L12.5 5v9a.5 .5 0 0 1-.5 .5zM9 1.5V5h3.5M5.5 8h5M5.5 10.5h5M8 7v6";
/// toolkit glyph.rs
pub const IMAGE: &str = "M2.5 2.5h11a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1zM1.8 11.6l3.4-3.4 2.9 2.9 2-2 4.1 4.1M9.5 5.7a1.1 1.1 0 1 0 2.2 0a1.1 1.1 0 1 0-2.2 0z";
/// toolkit glyph.rs
pub const DOC: &str = "M4 1.5h5L12.5 5v9a.5 .5 0 0 1-.5 .5H4a.5 .5 0 0 1-.5-.5V2a.5 .5 0 0 1 .5-.5zM9 1.5V5h3.5";
/// invented
pub const ZIP: &str = "M3.5 1.5h9a.5 .5 0 0 1 .5 .5v12a.5 .5 0 0 1-.5 .5h-9a.5 .5 0 0 1-.5-.5V2a.5 .5 0 0 1 .5-.5zM8 1.5v1.5M8 4h1M7 5.5h1M8 7h1M7 8.5h1M7 10.5h2v2H7z";
/// invented
pub const EYE: &str = "M1.5 8C3.3 5 5.5 3.5 8 3.5S12.7 5 14.5 8C12.7 11 10.5 12.5 8 12.5S3.3 11 1.5 8zM6 8a2 2 0 1 0 4 0a2 2 0 1 0-4 0z";
/// invented
pub const EYE_OFF: &str = "M2 2l12 12M6.6 3.7A6.6 6.6 0 0 1 8 3.5c2.5 0 4.7 1.5 6.5 4.5-.6 1-1.2 1.8-1.9 2.5M10.3 11.9c-.7 .4-1.5 .6-2.3 .6-2.5 0-4.7-1.5-6.5-4.5 .6-1 1.3-1.9 2.1-2.6M6.6 6.6a2 2 0 0 0 2.8 2.8";
/// invented
pub const BUILDING: &str = "M3 14.5v-12h7v12M10 6h3v8.5M1.5 14.5h13M5 5h1M7.5 5h.5M5 7.5h1M7.5 7.5h.5M5 10h1M7.5 10h.5";
/// toolkit glyph.rs
pub const INFO: &str = "M2 8a6 6 0 1 0 12 0a6 6 0 1 0-12 0zM8 7.3v3.9M7.825 4.9a.175 .175 0 1 0 .35 0a.175 .175 0 1 0-.35 0z";

/// invented: a cross (a recipient chip's remove, the find bar's close)
pub const CROSS: &str = "M4 4l8 8M12 4l-8 8";
/// Settings > Appearance (mockups' `ic-palette`).
pub const PALETTE: &str = "M8 1.8a6.2 6.2 0 0 0 0 12.4c1 0 1.3-.7 1-1.5-.4-1 .2-1.9 1.3-1.9H12a2.3 2.3 0 0 0 2.2-2.4A6.2 6.2 0 0 0 8 1.8zM4.2 7.3a.4 .4 0 1 0 .8 0a.4 .4 0 1 0-.8 0zM6.6 4.6a.4 .4 0 1 0 .8 0a.4 .4 0 1 0-.8 0zM9.8 4.9a.4 .4 0 1 0 .8 0a.4 .4 0 1 0-.8 0z";
/// invented
pub const UPLOAD: &str = "M8 10.5V2M4.5 5.5L8 2l3.5 3.5M2.5 13.5h11";
/// invented
pub const SHARE: &str = "M3 8a1.8 1.8 0 1 0 3.6 0a1.8 1.8 0 1 0-3.6 0zM9.6 3.8a1.8 1.8 0 1 0 3.6 0a1.8 1.8 0 1 0-3.6 0zM9.6 12.2a1.8 1.8 0 1 0 3.6 0a1.8 1.8 0 1 0-3.6 0zM6.3 7.1l3.5-2.2M6.3 8.9l3.5 2.2";
/// invented
pub const GRID: &str = "M2.5 2.5h4v4h-4zM9.5 2.5h4v4h-4zM2.5 9.5h4v4h-4zM9.5 9.5h4v4h-4z";
/// invented
pub const LIST: &str = "M5.5 4h8M5.5 8h8M5.5 12h8M2.5 4h.5M2.5 8h.5M2.5 12h.5";
/// invented
pub const VIDEO: &str = "M2.5 4h8a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-8a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM11.5 7l3-2v6l-3-2";
/// toolkit glyph.rs
pub const FOLDER_OPEN: &str = "M1.5 11.5V4a1 1 0 0 1 1-1h3.2l1.5 1.5h5.3a1 1 0 0 1 1 1V7M3.6 7h11.2l-1.9 5.4a.9 .9 0 0 1-.85 .6H2.4a.9 .9 0 0 1-.85-1.2z";
/// toolkit glyph.rs
pub const SORT: &str = "M4 3v10M2 11l2 2 2-2M8.5 4h3M8.5 8h4.5M8.5 12h6";
/// toolkit glyph.rs
pub const SORT_DESC: &str = "M4 13V3M2 5l2-2 2 2M8.5 4h6M8.5 8h4.5M8.5 12h3";
/// toolkit glyph.rs
pub const DOWNLOAD: &str = "M8 2v8.5M4.5 7L8 10.5 11.5 7M2.5 13.5h11";
/// toolkit glyph.rs
pub const RECENT: &str = "M4.1 4.1A5.5 5.5 0 1 1 2.5 8M3.5 1.5v3h3M8 5v3.3l2.2 1.3";

/// invented: a small ring (the tag menu paints its colour dot over it)
pub const DOT: &str = "M5.5 8a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0z";

/// Mockups' `ic-sliders` (Advanced search).
pub const SLIDERS: &str = "M2.5 4.5h2M8 4.5h5.5M2.5 11.5h5.5M11.5 11.5h2M4.75 4.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0zM8.25 11.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0z";
/// docs/mockups/icons.css
pub const GLOBE: &str = "M2 8a6 6 0 1 0 12 0a6 6 0 1 0-12 0zM2 8h12M8 2C6 3.6 5 5.6 5 8s1 4.4 3 6c2-1.6 3-3.6 3-6s-1-4.4-3-6z";
/// docs/mockups/icons.css
pub const LIGHTNING: &str = "M9 1.5L3.5 9H8l-1 5.5L12.5 7H8z";
/// docs/mockups/icons.css
pub const MONITOR: &str = "M2 3h12a.5 .5 0 0 1 .5 .5v7.5a.5 .5 0 0 1-.5 .5H2a.5 .5 0 0 1-.5-.5V3.5A.5 .5 0 0 1 2 3zM6 14h4M8 11.5V14";
/// docs/mockups/icons.css
pub const TASK: &str = "M3 2.5h10a.5 .5 0 0 1 .5 .5v10a.5 .5 0 0 1-.5 .5H3a.5 .5 0 0 1-.5-.5V3a.5 .5 0 0 1 .5-.5zM5 8.2l2.2 2.2L11 6";
/// docs/mockups/icons.css
pub const VERIFIED: &str = "M8 1.5l1.6 1.2 2-.1.6 1.9 1.6 1.2-.7 1.9.7 1.9-1.6 1.2-.6 1.9-2-.1L8 14.5l-1.6-1.2-2 .1-.6-1.9-1.6-1.2.7-1.9-.7-1.9 1.6-1.2.6-1.9 2 .1zM5.6 8.1l1.6 1.6 3.2-3.2";
/// docs/mockups/icons.css
pub const KEY: &str = "M2.5 10a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0zM6.8 8.2L13 2M10.5 4.5l1.8 1.8M12 3l1.5 1.5";
/// docs/mockups/icons.css
pub const WARN: &str = "M8 2.2l6.2 10.9a.6 .6 0 0 1-.5 .9H2.3a.6 .6 0 0 1-.5-.9zM8 6.4v3.4M7.825 11.7a.175 .175 0 1 0 .35 0a.175 .175 0 1 0-.35 0z";
/// docs/mockups/icons.css
pub const PLAY: &str = "M4.5 3l8.5 5-8.5 5z";
/// docs/mockups/icons.css (`ic-pin-map`)
pub const PIN_MAP: &str = "M8 14.5s4.5-4.3 4.5-8a4.5 4.5 0 0 0-9 0c0 3.7 4.5 8 4.5 8zM6.5 6.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0z";
/// docs/mockups/icons.css (`ic-external`): open draft in a window of its own.
pub const EXTERNAL: &str = "M7 3H3.5a.5 .5 0 0 0-.5 .5v9a.5 .5 0 0 0 .5 .5h9a.5 .5 0 0 0 .5-.5V9M9.6 2.5h3.9v3.9M13.5 2.5l-6 6";
/// docs/mockups/icons.css (`ic-back-to-window`): put draft back in the main window.
pub const BACK_TO_WINDOW: &str = "M6 2.5V6H2.5M13.5 6H10V2.5M10 13.5V10h3.5M2.5 10H6v3.5";
/// docs/mockups/icons.css (`ic-copy`)
pub const COPY: &str = "M6 5.5h7.5a.5 .5 0 0 1 .5 .5v8a.5 .5 0 0 1-.5 .5H6a.5 .5 0 0 1-.5-.5V6a.5 .5 0 0 1 .5-.5zM3.5 10.5H2.5a.5 .5 0 0 1-.5-.5V2a.5 .5 0 0 1 .5-.5H10a.5 .5 0 0 1 .5 .5v1.5";
/// docs/mockups/icons.css (`ic-duplicate-line`)
pub const DUPLICATE_LINE: &str = "M2.5 4.5h9M2.5 8h5M11.5 8.5v5M9 11h5";
/// docs/mockups/icons.css (`ic-note`)
pub const NOTE: &str = "M3 2.5h10v8l-3 3H3zM10 13.5v-3h3M5 5.5h6M5 8h4";

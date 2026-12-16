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
pub const CLOUD: &str = "M4.2 12.5a2.8 2.8 0 0 1-.2-5.4a4.2 4.2 0 0 1 8.1-.6a3.1 3.1 0 0 1-.5 6z";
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

#[cfg(test)]
mod icon_tests {
    use super::*;
    use mdshared_ui::gfx::{Gfx, Painter};

    const ALL_ICONS: &[(&str, &str)] = &[
        ("BOX", BOX), ("CLOCK", CLOCK), ("FILTER", FILTER), ("GEAR", GEAR), ("LOCK", LOCK), ("SHIELD", SHIELD),
        ("SETTINGS_GEAR", SETTINGS_GEAR), ("MAIL", MAIL), ("CALENDAR", CALENDAR), ("CONTACTS", CONTACTS),
        ("FOLDER", FOLDER), ("BELL", BELL), ("SPARKLE", SPARKLE), ("SIDEBAR_RIGHT", SIDEBAR_RIGHT),
        ("HEART", HEART), ("FLAG", FLAG), ("BRIEFCASE", BRIEFCASE), ("MESSAGE", MESSAGE), ("INBOX", INBOX),
        ("COMBINED_VIEW_MARK", COMBINED_VIEW_MARK), ("LAYERS", LAYERS), ("UNREAD_ENVELOPE", UNREAD_ENVELOPE),
        ("COMBINED_INBOX", COMBINED_INBOX), ("COMBINED_UNREAD", COMBINED_UNREAD), ("COMBINED_STAR", COMBINED_STAR),
        ("COMBINED_ALL_MAIL", COMBINED_ALL_MAIL), ("STAR", STAR), ("DRAFT", DRAFT), ("SENT", SENT), ("SEND", SEND),
        ("ARCHIVE", ARCHIVE), ("SPAM", SPAM), ("DELETE", DELETE), ("EDIT", EDIT), ("PLUS", PLUS), ("SEARCH", SEARCH),
        ("SIDEBAR", SIDEBAR), ("CHEV_DOUBLE", CHEV_DOUBLE), ("CHEV_LEFT", CHEV_LEFT), ("CHEV_RIGHT", CHEV_RIGHT),
        ("PEOPLE", PEOPLE), ("USER", USER), ("SIGN_OUT", SIGN_OUT), ("CHECK_CIRCLE", CHECK_CIRCLE), ("CHECK", CHECK),
        ("MORE", MORE), ("RELOAD", RELOAD), ("TAG", TAG), ("CLIP", CLIP), ("BACK", BACK), ("REPLY", REPLY),
        ("REPLY_ALL", REPLY_ALL), ("FWD", FWD), ("MOVE_TO", MOVE_TO), ("UNREAD", UNREAD), ("UP", UP), ("DOWN", DOWN),
        ("UNFOLD_V", UNFOLD_V), ("FOLD_V", FOLD_V), ("PDF", PDF), ("SHEET", SHEET), ("IMAGE", IMAGE), ("DOC", DOC),
        ("ZIP", ZIP), ("EYE", EYE), ("EYE_OFF", EYE_OFF), ("BUILDING", BUILDING), ("INFO", INFO), ("CROSS", CROSS),
        ("PALETTE", PALETTE), ("UPLOAD", UPLOAD), ("SHARE", SHARE), ("GRID", GRID), ("LIST", LIST), ("VIDEO", VIDEO),
        ("FOLDER_OPEN", FOLDER_OPEN), ("SORT", SORT), ("SORT_DESC", SORT_DESC), ("DOWNLOAD", DOWNLOAD),
        ("RECENT", RECENT), ("DOT", DOT), ("SLIDERS", SLIDERS), ("GLOBE", GLOBE), ("LIGHTNING", LIGHTNING),
        ("MONITOR", MONITOR), ("CLOUD", CLOUD), ("TASK", TASK), ("VERIFIED", VERIFIED), ("KEY", KEY), ("WARN", WARN),
        ("PLAY", PLAY), ("PIN_MAP", PIN_MAP), ("EXTERNAL", EXTERNAL), ("BACK_TO_WINDOW", BACK_TO_WINDOW), ("COPY", COPY),
        ("DUPLICATE_LINE", DUPLICATE_LINE), ("NOTE", NOTE),
    ];

    /// Independent SVG-spec path parser computing the true `(min_x, min_y, max_x, max_y)` extent
    /// of a path on the 16 px grid (including cubic Bezier curves and elliptical arcs).
    fn path_extent(d: &str) -> (f32, f32, f32, f32) {
        let bytes = d.as_bytes();
        let mut i = 0;
        let skip = |i: &mut usize| {
            while *i < bytes.len() && (bytes[*i].is_ascii_whitespace() || bytes[*i] == b',') { *i += 1; }
        };
        let next_num = |i: &mut usize| -> Option<f32> {
            skip(i);
            let start = *i;
            if *i < bytes.len() && matches!(bytes[*i], b'+' | b'-') { *i += 1; }
            let mut dot = false;
            while *i < bytes.len() {
                if bytes[*i].is_ascii_digit() { *i += 1; }
                else if bytes[*i] == b'.' && !dot { dot = true; *i += 1; }
                else { break; }
            }
            (*i > start).then(|| d[start..*i].parse::<f32>().unwrap())
        };
        let next_flag = |i: &mut usize| -> Option<bool> {
            skip(i);
            if *i < bytes.len() && matches!(bytes[*i], b'0' | b'1') {
                let on = bytes[*i] == b'1';
                *i += 1;
                Some(on)
            } else { None }
        };

        let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        let mut include = |x: f32, y: f32| {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        };

        let (mut cx, mut cy, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let (mut last_c2x, mut last_c2y) = (0.0f32, 0.0f32);
        let mut prev_cmd = b' ';
        let mut cmd = b' ';

        while { skip(&mut i); i < bytes.len() } {
            if bytes[i].is_ascii_alphabetic() {
                cmd = bytes[i];
                i += 1;
            }
            match cmd {
                b'M' | b'm' => {
                    let (x, y) = (next_num(&mut i).unwrap(), next_num(&mut i).unwrap());
                    if cmd == b'm' { cx += x; cy += y; } else { cx = x; cy = y; }
                    (sx, sy) = (cx, cy);
                    include(cx, cy);
                    cmd = if cmd == b'm' { b'l' } else { b'L' };
                }
                b'L' | b'l' => {
                    let (x, y) = (next_num(&mut i).unwrap(), next_num(&mut i).unwrap());
                    if cmd == b'l' { cx += x; cy += y; } else { cx = x; cy = y; }
                    include(cx, cy);
                }
                b'H' | b'h' => {
                    let x = next_num(&mut i).unwrap();
                    if cmd == b'h' { cx += x; } else { cx = x; }
                    include(cx, cy);
                }
                b'V' | b'v' => {
                    let y = next_num(&mut i).unwrap();
                    if cmd == b'v' { cy += y; } else { cy = y; }
                    include(cx, cy);
                }
                b'C' | b'c' => {
                    let (x1, y1, x2, y2, x, y) = (
                        next_num(&mut i).unwrap(), next_num(&mut i).unwrap(),
                        next_num(&mut i).unwrap(), next_num(&mut i).unwrap(),
                        next_num(&mut i).unwrap(), next_num(&mut i).unwrap(),
                    );
                    let (ax1, ay1, ax2, ay2, ax, ay) = if cmd == b'c' {
                        (cx + x1, cy + y1, cx + x2, cy + y2, cx + x, cy + y)
                    } else { (x1, y1, x2, y2, x, y) };
                    for step in 1..=16 {
                        let t = step as f32 / 16.0;
                        let u = 1.0 - t;
                        let px = u*u*u*cx + 3.0*u*u*t*ax1 + 3.0*u*t*t*ax2 + t*t*t*ax;
                        let py = u*u*u*cy + 3.0*u*u*t*ay1 + 3.0*u*t*t*ay2 + t*t*t*ay;
                        include(px, py);
                    }
                    (last_c2x, last_c2y) = (ax2, ay2);
                    (cx, cy) = (ax, ay);
                }
                b'S' | b's' => {
                    let (x2, y2, x, y) = (
                        next_num(&mut i).unwrap(), next_num(&mut i).unwrap(),
                        next_num(&mut i).unwrap(), next_num(&mut i).unwrap(),
                    );
                    let (ax1, ay1) = if matches!(prev_cmd, b'C' | b'c' | b'S' | b's') {
                        (2.0 * cx - last_c2x, 2.0 * cy - last_c2y)
                    } else { (cx, cy) };
                    let (ax2, ay2, ax, ay) = if cmd == b's' {
                        (cx + x2, cy + y2, cx + x, cy + y)
                    } else { (x2, y2, x, y) };
                    for step in 1..=16 {
                        let t = step as f32 / 16.0;
                        let u = 1.0 - t;
                        let px = u*u*u*cx + 3.0*u*u*t*ax1 + 3.0*u*t*t*ax2 + t*t*t*ax;
                        let py = u*u*u*cy + 3.0*u*u*t*ay1 + 3.0*u*t*t*ay2 + t*t*t*ay;
                        include(px, py);
                    }
                    (last_c2x, last_c2y) = (ax2, ay2);
                    (cx, cy) = (ax, ay);
                }
                b'A' | b'a' => {
                    let (mut rx, mut ry) = (next_num(&mut i).unwrap().abs(), next_num(&mut i).unwrap().abs());
                    let rot = next_num(&mut i).unwrap().to_radians();
                    let large = next_flag(&mut i).unwrap();
                    let sweep = next_flag(&mut i).unwrap();
                    let (ex, ey) = (next_num(&mut i).unwrap(), next_num(&mut i).unwrap());
                    let (ax, ay) = if cmd == b'a' { (cx + ex, cy + ey) } else { (ex, ey) };
                    if rx > 0.0 && ry > 0.0 {
                        let (cos_r, sin_r) = (rot.cos(), rot.sin());
                        let (dx2, dy2) = ((cx - ax) / 2.0, (cy - ay) / 2.0);
                        let x1p = cos_r * dx2 + sin_r * dy2;
                        let y1p = -sin_r * dx2 + cos_r * dy2;
                        let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
                        if lambda > 1.0 {
                            let s = lambda.sqrt();
                            rx *= s;
                            ry *= s;
                        }
                        let num = (rx*rx*ry*ry - rx*rx*y1p*y1p - ry*ry*x1p*x1p).max(0.0);
                        let den = rx*rx*y1p*y1p + ry*ry*x1p*x1p;
                        let factor = if den > 0.0 { (num / den).sqrt() } else { 0.0 } * if large == sweep { -1.0 } else { 1.0 };
                        let cxp = factor * (rx * y1p / ry);
                        let cyp = factor * (-ry * x1p / rx);
                        let mid_x = (cx + ax) / 2.0 + cos_r * cxp - sin_r * cyp;
                        let mid_y = (cy + ay) / 2.0 + sin_r * cxp + cos_r * cyp;
                        let angle = |ux: f32, uy: f32, vx: f32, vy: f32| {
                            let dot = ux * vx + uy * vy;
                            let cross = ux * vy - uy * vx;
                            cross.atan2(dot)
                        };
                        let theta1 = angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
                        let mut dtheta = angle(
                            (x1p - cxp) / rx, (y1p - cyp) / ry,
                            (-x1p - cxp) / rx, (-y1p - cyp) / ry,
                        );
                        if !sweep && dtheta > 0.0 { dtheta -= std::f32::consts::TAU; }
                        else if sweep && dtheta < 0.0 { dtheta += std::f32::consts::TAU; }
                        for step in 1..=24 {
                            let t = theta1 + dtheta * (step as f32 / 24.0);
                            let px = mid_x + cos_r * rx * t.cos() - sin_r * ry * t.sin();
                            let py = mid_y + sin_r * rx * t.cos() + cos_r * ry * t.sin();
                            include(px, py);
                        }
                    }
                    include(ax, ay);
                    (cx, cy) = (ax, ay);
                }
                b'Z' | b'z' => { (cx, cy) = (sx, sy); }
                other => panic!("unsupported SVG path command {:?} in {d:?}", other as char),
            }
            prev_cmd = cmd;
        }
        (min_x, min_y, max_x, max_y)
    }

    #[test]
    fn every_icon_renders_the_full_extent_of_its_path() {
        let src = include_str!("icons.rs");
        for line in src.lines() {
            if let Some(rest) = line.trim().strip_prefix("pub const ") {
                if let Some(name) = rest.split(':').next() {
                    let name = name.trim();
                    assert!(ALL_ICONS.iter().any(|(n, _)| *n == name),
                        "icon {name} is missing from ALL_ICONS");
                }
            }
        }

        let mut gfx = Gfx::new();
        let bg = [255u8, 255, 255];
        let fg = [20u8, 20, 20];
        let bg_px = [bg[2], bg[1], bg[0], 255];
        let mut problems = Vec::new();
        for &(name, d) in ALL_ICONS {
            let (pmin_x, pmin_y, pmax_x, pmax_y) = path_extent(d);
            let pw = pmax_x - pmin_x;
            let ph = pmax_y - pmin_y;
            for scale in [1.0f32, 1.5] {
                let margin = 4.0f32;
                let size = 16.0f32;
                let side = ((size + 2.0 * margin) * scale).ceil() as u32;
                let center = margin + size / 2.0;
                let mut bmp = mdshared_text::Bitmap::new(side, side);
                bmp.clear(bg);
                Painter::new(&mut bmp, &mut gfx, scale).icon(d, size, center, center, fg);
                let (mut ix0, mut iy0, mut ix1, mut iy1) = (u32::MAX, u32::MAX, 0u32, 0u32);
                let mut ink = 0usize;
                for (idx, &px) in bmp.pixels.as_chunks::<4>().0.iter().enumerate() {
                    if px == bg_px { continue; }
                    let x = (idx % side as usize) as u32;
                    let y = (idx / side as usize) as u32;
                    ix0 = ix0.min(x); iy0 = iy0.min(y);
                    ix1 = ix1.max(x); iy1 = iy1.max(y);
                    ink += 1;
                }
                if ink == 0 {
                    problems.push(format!("{name}@{scale}x: drew 0 pixels"));
                    continue;
                }
                let iw = (ix1 - ix0 + 1) as f32 / scale;
                let ih = (iy1 - iy0 + 1) as f32 / scale;
                let gx0 = ix0 as f32 / scale - margin;
                let gy0 = iy0 as f32 / scale - margin;
                let gx1 = (ix1 + 1) as f32 / scale - margin;
                let gy1 = (iy1 + 1) as f32 / scale - margin;
                if (pw >= 2.0 && iw < pw * 0.80)
                    || (ph >= 2.0 && ih < ph * 0.80)
                    || gx0 > pmin_x + 1.5
                    || gy0 > pmin_y + 1.5
                    || gx1 < pmax_x - 1.5
                    || gy1 < pmax_y - 1.5
                {
                    problems.push(format!(
                        "{name}@{scale}x: ink [{gx0:.2}..{gx1:.2}, {gy0:.2}..{gy1:.2}] ({iw:.2}x{ih:.2}) misses path [{pmin_x:.2}..{pmax_x:.2}, {pmin_y:.2}..{pmax_y:.2}] ({pw:.2}x{ph:.2}, ink_px={ink})"
                    ));
                }
            }
        }
        assert!(problems.is_empty(), "broken icons:\n{}", problems.join("\n"));
    }
}

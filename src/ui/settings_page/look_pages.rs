//! Appearance and Accessibility (0.17 redesign): the rows marked Advanced in the approved
//! mockups, hidden until the sidebar's "Show advanced settings" switch is on (search still finds
//! them) and tagged by every page's tag (`registry`). The rest of the pages is the generic form.

use super::*;

/// Appearance > Shape (its heading: the section and its Menu shadow row); Accessibility >
/// Smallest text in messages and Use my font and colours in messages.
pub(super) fn advanced(row: &SettingRow) -> bool {
    matches!(row.key.as_str(), "menuShadow" | "mailMinFontSize" | "mailOverrideStyles")
        || (row.kind == "section" && row.label == "Shape")
}

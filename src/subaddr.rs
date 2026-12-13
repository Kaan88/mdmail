//! The composer's sub-address helper (Bulwark components/identity/sub-address-helper.tsx): a
//! tag typed or picked turns From into `user{delimiter}tag@domain` of the chosen identity. The
//! rules are in `identities` (lib/sub-addressing.ts); this is the helper's own part: the preview,
//! the suggestions and remembering a used tag.
use crate::identities as ids;

/// The recipients the suggestions are made for (Bulwark: the To field).
pub fn recipients(to: &str) -> Vec<String> {
    use crate::recipients::{expand, is_valid_email, parse_list};
    expand(&parse_list(to)).into_iter().map(|entry| entry.email).filter(|email| is_valid_email(email)).collect()
}

/// From as it reads with `tag` (`base` is the identity's address).
pub fn preview(base: &str, tag: &str) -> String {
    if tag.is_empty() { base.to_string() } else { ids::generate_sub_address(base, tag, &ids::delimiter()) }
}

/// The helper's explanation line.
pub fn help_text() -> String {
    format!("Emails sent to user{}tag@domain.com will arrive in your inbox", ids::delimiter())
}

/// The five most recent tags and the tags suggested for the To field.
pub fn offered(to: &str) -> (Vec<String>, Vec<String>) {
    let prefs = crate::settings::snapshot();
    let history = prefs.get(ids::KEY_SUB_TAGS);
    let recipients = recipients(to);
    let remembered = recipients.iter().filter_map(|r| ids::extract_domain(r)).flat_map(|domain| {
        history.and_then(|v| v["tagSuggestions"][domain].as_array()).into_iter().flatten().rev()
            .filter_map(|tag| tag.as_str().map(str::to_owned))
    });
    let mut seen = std::collections::HashSet::new();
    let mut unique = |tag: &String| ids::tag_error(tag).is_none() && seen.insert(tag.to_ascii_lowercase());
    let suggested = remembered.chain(ids::suggestions_for(&recipients)).filter(&mut unique).take(5).collect();
    let recent = ids::recent_tags(history).into_iter().filter(unique).take(5).collect();
    (recent, suggested)
}

/// Take tag `t` (trimmed) for the message: an error when it is no valid tag, else it is the
/// message's tag (`compose::set_sub_tag`; show the From list again) and is remembered as
/// Bulwark's helper does (the recent tags, and the tag for the first recipient domain).
pub fn use_tag(t: &str, to: &str) -> Result<(), String> {
    let t = t.trim();
    if let Some(e) = ids::tag_error(t) { return Err(e); }
    let domain = recipients(to).iter().find_map(|r| ids::extract_domain(r));
    let tag = t.to_string();
    crate::settings::update_pref(ids::KEY_SUB_TAGS, |v| ids::note_tag(v, &tag, domain.as_deref()));
    crate::compose::set_sub_tag(t);
    Ok(())
}

/// "Clear" in the helper: the message goes out from the identity's own address.
pub fn clear_tag() { crate::compose::set_sub_tag(""); }

#[test]
fn pr69_10_remembered_domain_tags_come_first_and_are_unique() {
    let _prefs = crate::settings::CacheScope::new();
    crate::settings::set_pref(ids::KEY_SUB_TAGS, serde_json::json!({
        "recentTags": ["unrelated", "northstar"],
        "tagSuggestions": {"workshop.example": ["northstar", "workshop", "northstar"]}
    }));
    let (_, tags) = offered("Ada <ada@workshop.example>");
    assert_eq!(&tags[..3], ["northstar", "workshop", "newsletter"]);
    assert_eq!(tags.iter().filter(|tag| *tag == "northstar").count(), 1);
}

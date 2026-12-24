//! Settings pages backed by server objects: Out of office (VacationResponse), Filters (Sieve),
//! Folders (Mailbox), Identities & signatures (Identity), masked addresses (x:MaskedEmail).
//! Values are cached here; edits are written back to the server (text edits are debounced).
//!
//! The identities and masked addresses are one account's: `owner` names it. A load for another
//! account clears them first, a load that finishes after another account's has started is
//! dropped, and a write checks it goes to the account the page showed, so nothing typed for one
//! account is saved in another.
use crate::jmap::Client;
use crate::ui_types::SettingRow;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Cache {
    /// The demo's pages: no server behind them (the parts that need one say so, `offline_note`).
    pub demo: bool,
    /// Composing > Email templates: the New template form is open (it is closed until asked for).
    pub tpl_open: bool,
    /// The account the pages are for (`Client::state_key`), set as the signed-in account changes
    /// (see [`set_account`]).
    pub account: String,
    /// Whose out-of-office data the `vac*` / `fwd*` fields hold ("" none yet).
    pub vac_account: String,
    /// Bumped whenever the out-of-office fields are dropped, so a load or save that started before
    /// writes nothing back.
    pub vac_epoch: u64,
    pub vacation: Option<Value>,
    /// What the filters script holds for the out-of-office page (audience, forwarding).
    pub vac_filters: Option<crate::vacation::Filters>,
    /// The account's own domains (its identities), for "internal" / "external" senders.
    pub vac_domains: Vec<String>,
    pub fwd_enabled: bool,
    pub fwd_to: String,
    pub fwd_keep: bool,
    /// The reply as the server has it (the page's "on" includes the filters script's include).
    pub vac_saved: Option<crate::vacation::Reply>,
    /// What was typed last: 1 the plain text, 2 the HTML, 0 neither.
    pub vac_src: u8,
    /// The date fields as typed (shown as typed, saved once both read as dates).
    pub vac_from_txt: Option<String>,
    pub vac_to_txt: Option<String>,
    /// The typed date is not saved yet (not a date, or the end is not after the start). A saved
    /// one keeps its text as typed, so the field is never rewritten while the user types in it.
    pub vac_from_pending: bool,
    pub vac_to_pending: bool,
    pub vac_reply_dirty: bool,
    /// A write did not send the reply change (refused, or failed): it waits for a Save, and the
    /// unsaved guard counts it. A change whose write is only queued is not counted.
    vac_reply_waits: bool,
    pub vac_forward_dirty: bool,
    pub vac_template: usize,
    pub(crate) vac_message: Option<Value>,
    pub(crate) vac_message_switch: Option<bool>,
    pub vac_audience_dirty: Option<Option<Value>>,
    /// The filters script still has to follow the reply (its last write failed).
    pub vac_sync_dirty: bool,
    /// The forwarding address was typed and not stored yet (a save with forwarding off and
    /// nothing stored keeps it in the field only, as Bulwark does).
    pub fwd_typed: bool,
    /// The typed address went out with a write that failed or was refused: it waits again (a
    /// forwarding change whose write is only on its way does not).
    fwd_waits: bool,
    /// The last write switched the reply off on the server but the filters script still runs it
    /// (the page shows "Still running"). Cleared by the next write of the filters part that works.
    pub vac_off_failed: bool,
    pub scripts: Vec<Value>,
    pub script_text: String,
    pub mailboxes: Vec<Value>,
    pub identities: Vec<Value>,
    /// Quota/get objects of the account (Account page, Storage usage).
    pub quota: Vec<Value>,
    pub new_folder: String,
    pub confirm_delete: String,
    pub error: String,
    pub archived: Vec<Value>,
    /// How many ids the server has handed out so far (the next page starts there, less the items
    /// restored since), and whether the last page was full (there may be more).
    pub archived_pos: usize,
    pub archived_more: bool,
    /// The server refused the archive to a browser (OAuth) sign-in: it only allows the `full` scope.
    pub archived_oauth: bool,
    /// The account (`account` key) whose server answered that the archive needs an Enterprise
    /// licence it does not have: Recover deleted items leaves the list for that account (L11).
    pub archive_unlicensed: Option<String>,
    pub templates: Vec<Value>,
    pub tpl_name: String,
    pub tpl_subject: String,
    pub tpl_body: String,
    /// Id of the template the form edits ("" while it makes a new one).
    pub tpl_edit: String,
    pub tpl_category: String,
    pub tpl_to: String,
    pub tpl_cc: String,
    pub tpl_bcc: String,
    pub tpl_html: bool,
    pub tpl_fav: bool,
    pub tpl_error: String,
    /// Whether the server keeps metadata: 0 not known yet (not loaded, or the load failed),
    /// 1 it does, 2 it does not.
    pub tpl_state: u8,
    /// Bumped whenever the form is cleared, switched to another template or typed in, so a save
    /// that finishes later clears only the form it was started from.
    pub tpl_gen: u64,
    /// The template the form edits, as it was loaded (its `updatedAt` is what a save checks).
    pub tpl_old: Option<Value>,
    /// The template form's Save is on its way, for the form as it was then (`tpl_gen`); its
    /// answer clears this, and typing after it counts as unsaved again.
    pub tpl_saving: Option<u64>,
    /// Bumped whenever the template editor opens (New, a template's Edit) or closes: a save
    /// that finishes later hands its template only to the editor it was started from.
    pub tpl_session: u64,
    /// A template save went through for the editor and form as they were then (its
    /// `tpl_session` and `tpl_gen`): the editor holds the template as stored, and the window
    /// closes it once the page is read again, unless it was typed into meanwhile, a field still
    /// holds typing or the body's editor is open ([`settle_template_save`]).
    pub tpl_close_due: Option<(u64, u64)>,
    pub rules: Vec<Value>,
    pub rules_locked: bool,
    pub rules_compact: bool,
    pub filters_loaded: bool,
    pub filter_state: String,
    pub rule_editor: Option<crate::rule_settings::Editor>,
    /// Stalwart's server-side mail rules (`x:MailRule`, read-only; src/server_rules.rs).
    pub srules: Vec<crate::server_rules::Rule>,
    /// 0 loading, 1 ready, 2 forbidden, 3 unavailable, 4 the load failed.
    pub srules_state: u8,
    pub srules_oauth: bool,
    pub sieve_ext: Vec<String>,
    pub calendars: Vec<Value>,
    pub books: Vec<Value>,
    pub(crate) contact_categories: Option<Result<crate::contacts::categories::Snapshot, String>>,
    pub new_cal: String,
    pub new_book: String,
    /// The account (`Client::state_key`) the identities, the identity form and the masked
    /// addresses belong to.
    pub owner: String,
    /// The LoginId-derived account scope of `owner` (the `preferredIdentityIds` key) and its login.
    pub owner_key: String,
    pub owner_user: String,
    /// The identities of `owner` were read (an empty list is then "no addresses yet").
    pub ids_loaded: bool,
    /// The identity create / edit form, when open.
    pub id_form: Option<IdForm>,
    /// Bumped whenever the form opens, closes or is typed in, so a save that finishes later
    /// closes only the form it was started from.
    pub id_gen: u64,
    /// An identity save or delete is on its way: no second one, and the form takes no input,
    /// until it is answered (a double click must not add the address twice).
    pub id_busy: bool,
    /// The change on its way is a delete (the form, when open, says so).
    pub id_deleting: bool,
    pub masked: Vec<crate::masked::Masked>,
    /// 0 loading, 1 ready, 2 forbidden, 3 unavailable, 4 the load failed.
    pub masked_state: u8,
    /// The server answered anything but "not supported" for `owner`: the section shows.
    pub masked_shown: bool,
    pub masked_page: usize,
    /// The address whose details are open, and its description as typed.
    pub masked_open: String,
    pub masked_desc: String,
    /// The open address's description when it was opened or last confirmed saved: what the
    /// typed one is unsaved against, whatever a later read of the list (failed, or refused) holds.
    pub masked_desc_base: String,
    /// The description whose save is on its way (the address and the text sent): that text is
    /// not unsaved until the server answers; a toggle or delete on its way is no save of it.
    pub masked_saving: Option<(String, String)>,
    /// A new address being created (its Website and Description are on their way).
    pub masked_creating: bool,
    pub masked_new_desc: String,
    pub masked_new_site: String,
    /// The domain picked for the next new address ("" the server's default), the domains the
    /// account has addresses on, and whether the session is a browser sign-in (a new one can cure a missing capability).
    pub masked_domain: String,
    pub masked_create_open: bool,
    pub masked_domains: Vec<String>,
    pub masked_oauth: bool, // browser sign-in that signing in again can cure
    pub masked_notice: String,
    pub masked_busy: bool,
    pub masked_no_create: bool,
    pub masked_no_update: bool,
    pub masked_no_delete: bool,
    /// A delete that could not be confirmed: no delete until the list was read again.
    pub masked_needs_refresh: bool,
    /// Settings > Password & sign-in (src/security.rs).
    pub sec: crate::security::State,
}

/// The identity form (Bulwark identity-form.tsx): `id` "" while it adds an address.
#[derive(Clone, Debug, Default)]
pub struct IdForm {
    pub id: String,
    pub f: crate::identities::Form,
    /// The identity as it was loaded (what an edit is compared with).
    pub old: Option<Value>,
    pub error: String,
}

/// What an "identity" row's `options` say (the page draws the row; `ui::settings_page`).
pub const IDENT_PRIMARY: &str = "~primary";
pub const IDENT_MORE: &str = "~more";
pub const IDENT_SET_PRIMARY: &str = "~setprimary";
pub const IDENT_DELETE: &str = "~delete";

/// The addresses of the mockup demo (`MDMAIL_DEMO=mockups`): a primary one, two that share an
/// address under different names, one with no name, and one the server keeps.
pub fn demo_identities() -> Shared {
    let c = Shared::default();
    {
        let mut k = c.lock().unwrap_or_else(|e| e.into_inner());
        (k.owner, k.owner_user, k.owner_key, k.ids_loaded) = ("demo".into(), "robin@example.com".into(), "robin@example.com@demo".into(), true);
        k.demo = true;
        k.tpl_state = 1;
        k.identities = vec![
            json!({"id": "i1", "email": "robin@example.com", "name": "Robin Ashgrove", "mayDelete": false,
                "textSignature": "Robin Ashgrove
Example Studio"}),
            json!({"id": "i2", "email": "robin@example.com", "name": "Robin (work)", "mayDelete": true,
                "replyTo": [{"email": "desk@example.com"}]}),
            json!({"id": "i3", "email": "robin@example.com", "name": "Robin A.", "mayDelete": true}),
            json!({"id": "i4", "email": "billing@example.com", "name": "", "mayDelete": true}),
            json!({"id": "i5", "email": "support@example.org", "name": "Support desk", "mayDelete": false}),
        ];
    }
    c
}

const ACCOUNT_CHANGED: &str = "The account changed; nothing was saved.";

fn plain_only() -> bool { crate::settings::bool_pref("plainTextMode", false) }

/// Whether the open form holds input that is not saved.
fn form_dirty(k: &Cache) -> bool {
    k.id_form.as_ref().is_some_and(|x| x.f != crate::identities::form_of(x.old.as_ref(), plain_only()))
}

/// Save description of whichever masked address is open (`unsaved_forms`).
pub const MASKED_SAVE: &str = "server.masked.savedesc";

/// Save of the New masked address form (`unsaved_forms`): it creates the address the question
/// names, the question's Save being the confirmation the form's own button asks for.
pub const MASKED_CREATE: &str = "server.masked.createsave";

/// The open masked address's description differs from the one it was opened with (or last
/// saved), and is not the text a save on its way is sending. A failed or refused save, a list
/// that could not be read again and another address's toggle on its way leave it unsaved.
fn masked_desc_unsaved(k: &Cache) -> bool {
    if k.masked_open.is_empty() || k.masked_desc == k.masked_desc_base { return false; }
    !k.masked_saving.as_ref().is_some_and(|(id, desc)| *id == k.masked_open && *desc == k.masked_desc)
}

/// A save of the open address's description is on its way: the address stays open until the
/// server answers (its failure brings the typed text back as unsaved, on that address).
fn masked_desc_saving(k: &Cache) -> bool {
    k.masked_saving.as_ref().is_some_and(|(id, _)| *id == k.masked_open)
}

/// The open masked address's description goes back to the one it was opened with (or, while
/// its save is on its way, to the text being sent: the server's answer decides that one).
fn discard_masked_desc(k: &mut Cache) {
    k.masked_desc = match &k.masked_saving {
        Some((id, desc)) if *id == k.masked_open => desc.clone(),
        _ => k.masked_desc_base.clone(),
    };
}

/// The New masked address form holds a typed Website or Description not being created.
fn masked_create_unsaved(k: &Cache) -> bool {
    k.masked_create_open && !k.masked_creating && (!k.masked_new_desc.is_empty() || !k.masked_new_site.is_empty())
}

fn discard_masked_create(k: &mut Cache) {
    if k.masked_creating { return; }
    k.masked_new_desc.clear(); k.masked_new_site.clear();
    if k.confirm_delete == "masked:create" { k.confirm_delete.clear(); }
}

/// The unsaved form that pressing `key` would close or replace (another address or template
/// opened, its Cancel, another masked address opened or this one collapsed, another page of
/// them): its page and its Save, as [`unsaved_forms`] names them. None when nothing typed is lost.
pub fn form_replaced_by(cache: &Shared, key: &str) -> Option<(&'static str, &'static str)> {
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    let current = |id: &str| k.id_form.as_ref().is_some_and(|x| x.id == id);
    if (key == "server.ident.new" || key == "server.ident.cancel"
        || key.strip_prefix("server.ident.edit:").is_some_and(|id| !current(id)))
        && !k.id_busy && form_dirty(&k) {
        return Some((crate::settings::page::ACCOUNT, "server.ident.save"));
    }
    if (key == "server.tpl.new" || key == "server.tpl.cancel"
        || key.strip_prefix("server.tpl.edit:").is_some_and(|id| k.tpl_edit != id))
        && tpl_unsaved(&k) {
        return Some((crate::settings::page::COMPOSING, "server.tpl.create"));
    }
    if (key.starts_with("server.masked.open:") || matches!(key, "server.masked.prev" | "server.masked.next"))
        && masked_desc_unsaved(&k) {
        return Some((crate::settings::page::SECURITY, MASKED_SAVE));
    }
    if key == "server.masked.cancel" && masked_create_unsaved(&k) {
        return Some((crate::settings::page::SECURITY, MASKED_CREATE));
    }
    // a typed New app password or New API key: its Cancel asks, as the masked address's does
    for (kind, cancel, save) in CREDENTIAL_FORMS {
        if key == cancel && crate::security::credential_changed(&k.sec, kind) {
            return Some((crate::settings::page::SECURITY, save));
        }
    }
    None
}

/// The New app password and New API key forms: their kind, Cancel and Create.
const CREDENTIAL_FORMS: [(crate::security::Kind, &str, &str); 2] = [
    (crate::security::Kind::AppPassword, "server.sec.app.cancel", "server.sec.app.create"),
    (crate::security::Kind::ApiKey, "server.sec.key.cancel", "server.sec.key.create"),
];

/// The discard-only form (`security::DISCARD_ONLY`: the password change, two-step sign-in,
/// turning on encryption at rest) whose typing pressing `key` would drop: its Cancel, Set up
/// two-step sign-in again (a new secret, the fields cleared), another key picked for
/// encryption (its choices cleared). `None` when it is unchanged, or `key` drops nothing.
/// Asked Discard / Keep editing, never Save: a generic Save must not change a password or
/// turn on encryption.
pub fn discard_only_replaced_by(cache: &Shared, key: &str) -> Option<&'static str> {
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    let form = match key {
        "server.sec.pw.cancel" => "server.sec.pw.change",
        "server.sec.totp.cancel" | "server.sec.totp.start" => "server.sec.totp.confirm",
        "server.sec.enc.cancel" => "server.sec.enc.enable",
        _ if key.starts_with("server.sec.enc.pick:") => "server.sec.enc.enable",
        _ => return None,
    };
    crate::security::discard_only_changed(&k.sec, form).then_some(form)
}

/// The first form leaving Settings, quitting or changing accounts asks Discard / Keep editing
/// about (`security::LEAVE_DISCARD_ONLY`: the discard-only forms, then a typed New app password
/// or New API key): none of them is ever in [`unsaved_forms`], whose Save the leave question
/// presses, so leaving never changes a password, turns on encryption or creates a secret.
pub fn discard_only_unsaved(cache: &Shared) -> Option<&'static str> {
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    crate::security::LEAVE_DISCARD_ONLY.into_iter().find(|form| crate::security::discard_only_changed(&k.sec, form))
}

/// Whether form `save` (its Save, as [`unsaved_forms`] or [`form_replaced_by`] names it) still
/// holds typing its Save has not sent: a New app password or New API key too, whose own Cancel
/// asks Save / Discard / Cancel although no leave question saves it.
pub fn form_unsaved(cache: &Shared, save: &str) -> bool {
    if let Some((kind, _, _)) = CREDENTIAL_FORMS.into_iter().find(|(_, _, create)| *create == save) {
        return crate::security::credential_changed(&cache.lock().unwrap_or_else(|e| e.into_inner()).sec, kind);
    }
    unsaved_forms(cache).iter().any(|f| f.save == save)
}

/// The asked Discard of a form [`discard_only_unsaved`] names: closed, what was typed cleared.
pub fn discard_only_form(cache: &Shared, form: &str) {
    crate::security::discard_only(&mut cache.lock().unwrap_or_else(|e| e.into_inner()).sec, form);
}

/// The words of the discard question of form `form`: its title, its text and the field the
/// keyboard goes back to on Keep editing.
pub fn discard_only_words(cache: &Shared, form: &str) -> (&'static str, &'static str, &'static str) {
    crate::security::discard_only_words(&cache.lock().unwrap_or_else(|e| e.into_inner()).sec, form)
}

/// Whether the press [`form_replaced_by`] asks about closes its form (a Cancel, the open masked
/// address collapsed or paged away from) rather than opening another one in its place.
pub fn press_closes_form(cache: &Shared, key: &str) -> bool {
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    key.ends_with(".cancel") || matches!(key, "server.masked.prev" | "server.masked.next")
        || key.strip_prefix("server.masked.open:").is_some_and(|id| id == k.masked_open)
}

fn reset_masked(k: &mut Cache) {
    k.masked.clear();
    (k.masked_state, k.masked_shown, k.masked_page, k.masked_busy) = (0, false, 0, false);
    (k.masked_no_create, k.masked_no_update, k.masked_no_delete, k.masked_needs_refresh) = (false, false, false, false);
    k.masked_open.clear(); k.masked_desc.clear(); k.masked_new_desc.clear(); k.masked_new_site.clear(); k.masked_notice.clear();
    k.masked_desc_base.clear(); k.masked_saving = None; k.masked_creating = false;
    k.masked_domain.clear(); k.masked_domains.clear(); k.masked_oauth = false;
    k.masked_create_open = false;
}

/// Make `c`'s account the one the page holds; another account's identities, form and masked
/// addresses are dropped first. Returns the owner to check the load's result against.
pub fn claim(cache: &Shared, owner: &str, username: &str, scope: &str) -> String {
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    if k.owner != owner {
        k.owner = owner.to_string();
        k.owner_key = scope.to_owned();
        k.owner_user = username.to_string();
        k.identities.clear();
        k.quota.clear();
        k.ids_loaded = false;
        k.id_form = None;
        k.id_gen += 1;
        k.id_busy = false;
        k.id_deleting = false;
        k.confirm_delete.clear();
        reset_masked(&mut k);
    }
    owner.to_string()
}

pub fn claim_client(cache: &Shared, c: &Client) -> String {
    claim(cache, &c.state_key(), &c.username, &c.account_scope())
}

/// The identities of the page in the user's order (the default sender first).
fn ordered_identities(k: &Cache) -> Vec<Value> {
    let p = crate::settings::Settings::load();
    let pref = crate::identities::decode_preferred(p.prefs.get(crate::identities::KEY_PREFERRED), &k.owner_key);
    crate::identities::ordered(&k.identities, &k.owner_user, pref.as_deref())
}

fn identity_form_rows(k: &Cache, out: &mut Vec<SettingRow>) {
    let Some(x) = k.id_form.as_ref() else { return };
    let editing = !x.id.is_empty();
    if k.id_busy {
        // while it is saved the form is shown, not editable
        out.push(row("section", "", if editing { "Edit address" } else { "Add address" }, "", "", false));
        for (label, v) in [("Your name", &x.f.name), ("Email address", &x.f.email), ("Reply-to", &x.f.reply_to), ("Bcc", &x.f.bcc)] {
            out.push(row("value", "", label, "", v, false));
        }
        let sig: String = (if x.f.html { crate::identities::text_from_html(&x.f.signature) } else { x.f.signature.clone() }).chars().take(300).collect();
        out.push(row("value", "", "Signature", &sig, "", false));
        out.push(row("value", "", if k.id_deleting { "Deleting…" } else { "Saving…" }, "", "", false));
        return;
    }
    let plain = plain_only();
    out.push(row("section", "", if editing { "Edit address" } else { "Add address" }, "", "", false));
    out.push(row("text", "server.ident.f.name", "Your name", "The name recipients see. It may be left empty.", &x.f.name, false));
    if editing {
        out.push(row("value", "", "Email address", "The address cannot be changed.", &x.f.email, false));
    } else {
        out.push(row("text", "server.ident.f.email", "Email address", "Required. The server decides which addresses you may send from.", &x.f.email, false));
    }
    out.push(row("text", "server.ident.f.replyTo", "Reply-to", "Optional; replies go here. Separate several with commas.", &x.f.reply_to, false));
    out.push(row("text", "server.ident.f.bcc", "Bcc", "Optional; every message sent from this address also goes to these, as a blind copy.", &x.f.bcc, false));
    if plain {
        out.push(row("value", "", "Plain-text signature", "Composing > Plain text only is on, so the signature is plain text. A formatted version stays as it is.", "", false));
    } else {
        out.push(row("toggle", "server.ident.f.html", "Formatted signature (HTML)", "On: the signature below is HTML (bold, links, a picture by web address). Scripts and the like are removed when it is saved, and a plain-text copy is made from it.", "", x.f.html));
    }
    out.push(row("textarea", "server.ident.f.sig", if x.f.html { "Signature (HTML)" } else { "Signature" }, "", &x.f.signature, false));
    if x.f.html && crate::identities::has_html_content(&x.f.signature) {
        let t: String = crate::identities::text_from_html(&x.f.signature).chars().take(300).collect();
        out.push(row("value", "", "Plain-text version", &t, "", false));
    }
    if !x.error.is_empty() { out.push(row("value", "", "Not saved", &x.error, "", false)); }
    out.push(row("button", "server.ident.save", "", "", if editing { "Save changes" } else { "Add address" }, false));
    out.push(row("button", "server.ident.cancel", "", "", if k.confirm_delete == "identcancel" { "Click again to discard what you typed" } else { "Cancel" }, false));
}

/// The masked addresses section of the Password & sign-in page, once the server has them.
/// Account security without the server's management capability: the reason, and for a browser
/// sign-in the button that signs in again asking for the Stalwart scopes (Z58, F74, F75).
pub(crate) fn security_missing_rows(oauth: bool) -> Vec<SettingRow> {
    let mut out = vec![row("section", "", "Account security", "Two-step sign-in, app passwords, API keys and encryption at rest.", "", false)];
    if oauth {
        out.push(row("value", "", "Not available with this sign-in", "Your browser sign-in does not include the permission account security needs, or the server does not offer it. Sign in again to allow it. If this stays the same, your server or sign-in provider does not offer it.", "", false));
        out.push(row("button", "server.signin.again.security", "", "Opens your browser to sign in with the account settings permission.", "Sign in again", false));
    } else {
        out.push(row("value", "", "Not available", "This account or server does not offer account security here.", "", false));
    }
    out
}

fn masked_rows(k: &Cache) -> Vec<SettingRow> {
    use crate::masked::PAGE_SIZE;
    let mut out = vec![row("section", "", "Masked addresses", "Hide your main address. Turning one off rejects new mail. Receive only.", "", false)];
    match k.masked_state {
        0 => out.push(row("value", "", "Loading masked addresses…", "", "", false)),
        2 | 3 => {
            let (label, why, again) = crate::masked::why_missing(k.masked_oauth, k.masked_state == 2);
            out.push(row("value", "", label, why, "", false));
            if again { out.push(row("button", "server.signin.again.masked", "", "Opens your browser to sign in with the account settings permission.", "Sign in again", false)); }
        }
        4 => out.push(row("value", "", "Could not load", "Could not load the complete address list. Refresh to try again.", "", false)),
        _ => {}
    }
    // a description typed and not saved stays on the page (and asked about) when the list could
    // not be read again: Refresh, then save it, or discard it
    if k.masked_state != 1 && masked_desc_unsaved(k) {
        out.push(row("text", "server.masked.desc", "Unsaved description", "Not saved. Refresh the list, then save it on its address, or discard it.", &k.masked_desc, false));
    }
    match k.masked_state {
        0 | 2 | 3 | 4 => {}
        _ => {
            let n = k.masked.len();
            if !k.masked_no_create && !k.masked_create_open {
                out.push(row("button", "server.masked.new", "", "", "New masked address", false));
            }
            out.push(row("value", "", &if n == 1 { "1 address".to_string() } else { format!("{n} addresses") }, "", "", false));
            if n == 0 { out.push(row("value", "", "No masked addresses yet.", "", "", false)); }
            let pages = n.div_ceil(PAGE_SIZE).max(1);
            let page = k.masked_page.min(pages - 1);
            for m in k.masked.iter().skip(page * PAGE_SIZE).take(PAGE_SIZE) {
                let desc = format!("{} · {} · {}", m.description.as_deref().filter(|d| !d.is_empty()).unwrap_or("No description"),
                    m.for_domain.as_deref().filter(|d| !d.is_empty()).unwrap_or("Not specified"), if m.enabled { "Enabled" } else { "Disabled" });
                let open = k.masked_open == m.id;
                let mut item = row("button", &format!("server.masked.open:{}", m.id), &m.email, &desc, if open { "Close" } else { "Edit" }, m.enabled);
                item.options.extend([m.for_domain.clone().unwrap_or_default(), m.description.clone().unwrap_or_default()]);
                out.push(item);
                if open {
                    if k.masked_no_update && !masked_desc_unsaved(k) {
                        out.push(row("value", "", "Description", m.description.as_deref().unwrap_or(""), "", false));
                    } else if k.masked_no_update {
                        // refused after it was typed: shown until it is discarded
                        out.push(row("text", "server.masked.desc", "Description (optional)", "Not saved: the server did not allow editing.", &k.masked_desc, false));
                    } else {
                        out.push(row("text", "server.masked.desc", "Description (optional)", "", &k.masked_desc, false));
                        out.push(row("button", &format!("server.masked.savedesc:{}", m.id), "", "", "Save description", false));
                        out.push(row("button", &format!("server.masked.toggle:{}", m.id), "", if m.enabled { "New mail to this address is rejected while it is disabled." } else { "" }, if m.enabled { "Disable" } else { "Enable" }, false));
                    }
                    // Delete asks with the shared dialog (`delete_prompt`)
                    if !k.masked_no_delete && !k.masked_needs_refresh {
                        out.push(row("button", &format!("server.masked.delete:{}", m.id), "", "", "Delete\u{2026}", false));
                    }
                }
            }
            if pages > 1 {
                out.push(row("value", "", &format!("Page {} of {pages}", page + 1), "", "", false));
                if page > 0 { out.push(row("button", "server.masked.prev", "", "", "Previous", false)); }
                if page + 1 < pages { out.push(row("button", "server.masked.next", "", "", "Next", false)); }
            }
            if k.masked_no_update { out.push(row("value", "", "Editing not allowed", "The server did not allow editing masked addresses with this session. You can still copy addresses.", "", false)); }
            if k.masked_no_delete { out.push(row("value", "", "Deleting not allowed", "Your current session is not allowed to delete masked addresses. Other permitted actions remain available.", "", false)); }
            if k.masked_no_create {
                out.push(row("value", "", "Creating not allowed", "The server did not allow creating a masked address with this session.", "", false));
            } else if k.masked_create_open {
                out.push(row("section", "", "Create masked address", "", "", false));
                out.push(row("text", "server.masked.newsite", "Website (optional)", "The site you will give the address to.", &k.masked_new_site, false));
                out.push(row("text", "server.masked.newdesc", "Description (optional)", "", &k.masked_new_desc, false));
                // one domain leaves nothing to choose; the server picks it
                if k.masked_domains.len() > 1 {
                    let opts: Vec<&str> = std::iter::once("Server default").chain(k.masked_domains.iter().map(String::as_str)).collect();
                    let at = k.masked_domains.iter().position(|d| *d == k.masked_domain).map_or(0, |i| i + 1);
                    out.push(sel("server.masked.newdomain", "Domain", &opts, at as i32));
                }
                // one press creates, as a folder's Create does
                out.push(row("button", "server.masked.create", "", "Mail sent to this new address will be delivered to your account.", "Create masked address", false));
                out.push(row("button", "server.masked.cancel", "", "", "Cancel", false));
            }
        }
    }
    if !k.masked_notice.is_empty() { out.push(row("value", "", &k.masked_notice, "", "", false)); }
    if k.masked_state != 0 && k.masked_state != 3 { out.push(row("button", "server.masked.refresh", "", "", "Refresh", false)); }
    out
}

type Job = Box<dyn FnOnce(&Client, &Shared) -> Result<(), String> + Send>;

fn noop() -> Option<Job> { Some(Box::new(|_, _| Ok(()))) }

/// A masked-address change (Bulwark mutate): one at a time, for the account the page shows;
/// the outcome is a line on the page.
fn masked_job(cache: &Shared, kind: &'static str, op: impl FnOnce(&Client) -> Result<(), crate::masked::MErr> + Send + 'static) -> Option<Job> {
    masked_job_saving(cache, kind, None, op)
}

/// [`masked_job`] that, for Save description, records the text on its way (`described`: the
/// address and its description) and, once the server took it, stores it in the list and as the
/// address's saved description: the typed description is then no longer unsaved
/// ([`masked_desc_unsaved`]). A failure is the job's error (the write is not reported as saved),
/// and the typed text stays unsaved, on the page, until a confirmed save or a discard.
fn masked_job_saving(cache: &Shared, kind: &'static str, described: Option<(String, String)>, op: impl FnOnce(&Client) -> Result<(), crate::masked::MErr> + Send + 'static) -> Option<Job> {
    let (owner, epoch) = {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.masked_busy || k.masked_state != 1 { return None; }
        k.masked_busy = true;
        k.masked_saving = described.clone();
        k.masked_creating = kind == "create";
        k.masked_notice.clear();
        (k.owner.clone(), k.sec.epoch)
    };
    // a job dropped without running (no session to run it on) leaves nothing on its way: the
    // typed text is unsaved again
    let pending = MaskedPending { cache: cache.clone(), owner: owner.clone(), epoch, ran: false };
    Some(Box::new(move |c: &Client, k: &Shared| {
        let mut pending = pending;
        pending.ran = true;
        if c.state_key() != owner {
            let mut g = k.lock().unwrap_or_else(|e| e.into_inner());
            if g.owner == owner && g.sec.epoch == epoch { settle_masked(&mut g); }
            return Err(ACCOUNT_CHANGED.into());
        }
        let r = op(c);
        let mut g = k.lock().unwrap_or_else(|e| e.into_inner());
        // the page shows another account by now, or was reset (signed out, Settings closed and
        // opened again): nothing of this belongs there, but a failure is still not a save
        if g.owner != owner || g.sec.epoch != epoch { return r.map_err(|e| crate::masked::notice(kind, &e).to_string()); }
        settle_masked(&mut g);
        match r {
            Ok(()) => {
                g.masked_notice = if kind == "destroy" { "Address permanently deleted.".into() } else { "Change saved.".into() };
                if kind == "create" { g.masked_new_desc.clear(); g.masked_new_site.clear(); g.masked_create_open = false; }
                if kind == "destroy" { g.masked_open.clear(); }
                if let Some((id, desc)) = described {
                    if g.masked_open == id { g.masked_desc_base = desc.clone(); }
                    if let Some(m) = g.masked.iter_mut().find(|m| m.id == id) { m.description = (!desc.is_empty()).then_some(desc); }
                }
                Ok(())
            }
            Err(e) => {
                if e.forbidden() {
                    match kind { "create" => g.masked_no_create = true, "update" => g.masked_no_update = true, _ => g.masked_no_delete = true }
                }
                if e.unavailable() { g.masked.clear(); g.masked_state = 3; }
                if kind == "destroy" && !e.forbidden() { g.masked_needs_refresh = true; }
                let notice = crate::masked::notice(kind, &e);
                g.masked_notice = notice.into();
                Err(notice.into())
            }
        }
    }))
}

/// No masked-address change is on its way any more.
fn settle_masked(k: &mut Cache) { k.masked_busy = false; k.masked_saving = None; k.masked_creating = false; }

/// A masked-address change handed out as a job: dropped before it ran, it settles the page.
struct MaskedPending { cache: Shared, owner: String, epoch: u64, ran: bool }

impl Drop for MaskedPending {
    fn drop(&mut self) {
        if self.ran { return; }
        let mut k = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.owner == self.owner && k.sec.epoch == self.epoch { settle_masked(&mut k); }
    }
}

/// Bulwark's calendar colour presets (lib/shared-calendar-colors.ts CALENDAR_COLORS).
pub const CAL_COLORS: [(&str, &str); 14] = [
    ("#3b82f6", "Blue"), ("#ef4444", "Red"), ("#22c55e", "Green"), ("#f59e0b", "Amber"), ("#8b5cf6", "Violet"), ("#ec4899", "Pink"), ("#14b8a6", "Teal"),
    ("#f97316", "Orange"), ("#06b6d4", "Cyan"), ("#84cc16", "Lime"), ("#6366f1", "Indigo"), ("#a855f7", "Purple"), ("#e11d48", "Rose"), ("#0ea5e9", "Sky"),
];

fn form_fields(k: &Cache) -> crate::templates::Fields {
    crate::templates::Fields {
        name: k.tpl_name.clone(), subject: k.tpl_subject.clone(), body: k.tpl_body.clone(), html: k.tpl_html, category: k.tpl_category.clone(),
        to: crate::templates::split_addrs(&k.tpl_to), cc: crate::templates::split_addrs(&k.tpl_cc), bcc: crate::templates::split_addrs(&k.tpl_bcc), favorite: k.tpl_fav,
    }
}

/// The template form holds typing its Save has not sent: what it shows differs from the
/// template being edited, or from an empty form.
fn tpl_dirty(k: &Cache) -> bool {
    // the stored recipients as the form shows and reads them back (joined, then split again)
    let mut old = k.tpl_old.as_ref().map(crate::templates::fields_of).unwrap_or_default();
    for l in [&mut old.to, &mut old.cc, &mut old.bcc] { *l = crate::templates::split_addrs(&l.join(", ")); }
    format!("{:?}", form_fields(k)) != format!("{:?}", old)
}

/// The template form holds typing that no Save on its way carries.
fn tpl_unsaved(k: &Cache) -> bool { k.tpl_saving != Some(k.tpl_gen) && tpl_dirty(k) }

/// A forwarding address typed on the out-of-office page and not stored, which Save forwarding
/// would store (with forwarding off and nothing stored, it only stays in the field).
fn fwd_unsaved(k: &Cache) -> bool {
    let stored = k.vac_filters.as_ref().and_then(|f| f.forward.as_ref());
    vac_current(k) && k.fwd_typed && (k.fwd_enabled || stored.is_some()) && (!k.vac_forward_dirty || k.fwd_waits)
        && (k.fwd_to != stored.and_then(|x| x["to"].as_str()).unwrap_or("")
            || (k.fwd_waits && stored.is_some_and(|f| k.fwd_keep != (f["keepCopy"] == true)
                || k.fwd_enabled != (f["enabled"] == true))))
}

/// The template form shows `f` (a template as stored).
fn set_tpl_form(k: &mut Cache, f: &crate::templates::Fields) {
    (k.tpl_name, k.tpl_subject, k.tpl_body, k.tpl_category, k.tpl_html, k.tpl_fav) =
        (f.name.clone(), f.subject.clone(), f.body.clone(), f.category.clone(), f.html, f.favorite);
    (k.tpl_to, k.tpl_cc, k.tpl_bcc) = (f.to.join(", "), f.cc.join(", "), f.bcc.join(", "));
}

fn clear_tpl_form(k: &mut Cache) {
    k.tpl_open = false;
    k.tpl_close_due = None;
    k.tpl_old = None;
    k.tpl_gen += 1;
    k.tpl_session += 1;
    k.tpl_edit.clear(); k.tpl_name.clear(); k.tpl_subject.clear(); k.tpl_body.clear(); k.tpl_category.clear();
    k.tpl_to.clear(); k.tpl_cc.clear(); k.tpl_bcc.clear(); k.tpl_html = false; k.tpl_fav = false; k.tpl_error.clear();
}

/// Calendars as the management page lists them: by sortOrder, then name.
pub fn sorted_calendars(list: &[Value]) -> Vec<Value> {
    let mut v = list.to_vec();
    v.sort_by_key(|c| (c["sortOrder"].as_i64().unwrap_or(0), c["name"].as_str().unwrap_or("").to_lowercase()));
    v
}

pub(crate) fn sel(key: &str, label: &str, opts: &[&str], idx: i32) -> SettingRow {
    let mut r = row("select", key, label, "", "", false);
    r.options = opts.iter().map(|o| String::from(*o)).collect::<Vec<_>>();
    r.index = idx;
    r
}

/// Validate, upload and activate a Sieve script (shared by the rule editor and the raw editor).
pub fn save_raw_script(c: &Client, text: &str, before: &str) -> Result<(), String> {
    crate::vacation::serialized(c, || {
        let script = read_filter_script(c)?;
        if script.text != before { return Err("The script changed on the server. Reopen it to see the latest version.".into()); }
        if standalone_vacation(&script.scripts) {
            return Err("Turn off automatic replies before replacing the mail filter script.".into());
        }
        save_script_at(c, text, &script.scripts, &script.state).map(|_| ())
    })
}

fn save_script_at(c: &Client, text: &str, scripts: &[Value], state: &str) -> Result<String, String> {
    let existing = crate::vacation::target_script(scripts).and_then(|script| script["id"].as_str());
    let saved = write_filter_script(c, text, existing, "mdmail", true, Some(state), &|_| Ok(()))?;
    saved.ok_or_else(|| "The server saved the script but did not report its new state. Reopen the filter.".into())
}

/// The Settings rule editor and vacation sync share the upload, validation and guarded set.
pub(crate) fn write_filter_script(c: &Client, text: &str, target: Option<&str>, name: &str, activate: bool,
    state: Option<&str>, check: &dyn Fn(bool) -> Result<(), String>) -> Result<Option<String>, String> {
    let acc = c.account_for("urn:ietf:params:jmap:sieve");
    check(true)?;
    let (blob, _) = c.upload_to(&acc, text.as_bytes().to_vec(), "application/sieve")?;
    check(false)?;
    let v = c.call(json!([["SieveScript/validate", {"accountId": acc, "blobId": blob}, "v"]]))?;
    if v[0][0] == "error" { return Err(crate::jmap::method_error(&v[0][1])); }
    if let Some(err) = v[0][1]["error"].as_object() {
        return Err(format!("Not saved: {}", err.get("description").and_then(|d| d.as_str()).unwrap_or("invalid script")));
    }
    let mut args = match target {
        Some(id) => json!({"accountId": acc, "update": {id: {"blobId": blob}}}),
        None => json!({"accountId": acc, "create": {"n": {"name": name, "blobId": blob}}}),
    };
    if activate { args["onSuccessActivateScript"] = json!(target.unwrap_or("#n")); }
    if let Some(state) = state { args["ifInState"] = json!(state); }
    check(true)?;
    let r = c.call(json!([["SieveScript/set", args, "s"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    let saved = match target {
        Some(id) => r[0][1]["updated"].get(id).is_some(),
        None => r[0][1]["created"]["n"]["id"].is_string(),
    };
    if saved {
        Ok(r[0][1]["newState"].as_str().filter(|s| !s.is_empty()).map(String::from))
    } else {
        let failure = r[0][1]["notUpdated"].as_object().and_then(|o| o.values().next())
            .or(r[0][1]["notCreated"].as_object().and_then(|o| o.values().next()));
        Err(format!("Not saved: {}", crate::jmap::set_error(failure.unwrap_or(&Value::Null))))
    }
}

const ARCHIVE_USING: [&str; 2] = ["urn:ietf:params:jmap:core", "urn:stalwart:jmap"];

pub type Shared = Arc<Mutex<Cache>>;

const DUPLICATE_RULE_IDS: &str = "Some filters share the same ID. Open Edit as code (Sieve) to fix the IDs.";

impl Cache {
    pub(crate) fn rule_lock_reason(&self) -> Option<&'static str> {
        if crate::sieve::has_duplicate_rule_ids(&self.rules) { Some(DUPLICATE_RULE_IDS) }
        else if self.rules_locked { Some("These filters use options the rules editor does not recognise. The server still runs the script below.") }
        else { None }
    }
}

/// Forget everything the pages cached, secrets first: Settings was closed, or the account signed
/// out or changed. The security page's epoch moves on, so a job or load still running for the old
/// account drops its answer instead of writing it into the next page.
pub fn reset(cache: &Shared) {
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    let epoch = g.sec.epoch + 1;
    // the identity generation keeps counting too: a save answered after the reset, once this
    // account is claimed again, must not close or touch the new form
    let generation = g.id_gen + 1;
    let old = std::mem::take(&mut *g);
    g.sec.epoch = epoch;
    g.id_gen = generation;
    // the out-of-office page is kept: an edit still waiting for its debounce is written after
    // Settings closes. It holds no secret, and [`set_account`] drops it when the account changes.
    keep_vacation(&mut g, old);
}

fn keep_vacation(g: &mut Cache, old: Cache) {
    g.account = old.account;
    g.vac_account = old.vac_account;
    g.vac_epoch = old.vac_epoch;
    g.vacation = old.vacation;
    g.vac_filters = old.vac_filters;
    g.vac_domains = old.vac_domains;
    (g.fwd_enabled, g.fwd_to, g.fwd_keep) = (old.fwd_enabled, old.fwd_to, old.fwd_keep);
    g.vac_saved = old.vac_saved;
    g.vac_src = old.vac_src;
    (g.vac_from_txt, g.vac_to_txt, g.vac_from_pending, g.vac_to_pending) = (old.vac_from_txt, old.vac_to_txt, old.vac_from_pending, old.vac_to_pending);
    (g.vac_reply_dirty, g.vac_forward_dirty, g.vac_audience_dirty) = (old.vac_reply_dirty, old.vac_forward_dirty, old.vac_audience_dirty);
    (g.vac_reply_waits, g.fwd_waits) = (old.vac_reply_waits, old.fwd_waits);
    (g.vac_sync_dirty, g.fwd_typed, g.vac_off_failed) = (old.vac_sync_dirty, old.fwd_typed, old.vac_off_failed);
}

fn s(v: &str) -> String { String::from(v) }
pub(crate) fn row(kind: &str, key: &str, label: &str, desc: &str, text: &str, on: bool) -> SettingRow {
    SettingRow { kind: s(kind), key: s(key), label: s(label), desc: s(desc), on, text: s(text), ..Default::default() }
}

/// The Account page's storage lines (Bulwark account-settings.tsx "Storage usage"): a "meter" row
/// with the used / limit text, a percentage and a bar (`index` is the percent, -1: no bar).
fn quota_rows(list: &[Value]) -> Vec<SettingRow> {
    crate::quota::entries(list).into_iter().map(|e| {
        let mut r = row("meter", "", &e.label, &e.detail, &e.text, false);
        r.index = e.percent.map_or(-1, |p| p as i32);
        r
    }).collect()
}

/// The account the pages are for from now on (`Client::state_key`, "" when signed out). Another
/// account drops the out-of-office data held for the one before, so none of it is shown, edited
/// or written to the new one.
pub fn set_account(cache: &Shared, key: &str) {
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    if k.account == key { return; }
    k.account = key.to_string();
    k.books.clear();
    k.new_book.clear();
    k.contact_categories = None;
    k.mailboxes.clear();
    k.calendars.clear();
    k.new_cal.clear();
    k.filters_loaded = false;
    k.filter_state.clear();
    k.rule_editor = None;
    k.rules.clear();
    k.srules.clear();
    k.srules_state = 0;
    k.scripts.clear();
    k.script_text.clear();
    k.rules_locked = false;
    clear_tpl_form(&mut k);
    k.tpl_saving = None;
    (k.templates, k.tpl_state) = (vec![], 0);
    (k.archived, k.archived_pos, k.archived_more, k.archived_oauth) = (vec![], 0, false, false);
    k.archive_unlicensed = None;
    clear_vacation(&mut k);
}

fn store_mailboxes(cache: &Shared, account: &str, boxes: Vec<Value>) {
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    if k.account == account { k.mailboxes = boxes; }
}

fn clear_vacation(k: &mut Cache) {
    k.vac_epoch += 1;
    (k.vac_message, k.vac_message_switch) = (None, None);
    k.vac_account.clear();
    k.vacation = None;
    k.vac_filters = None;
    k.vac_domains.clear();
    (k.fwd_enabled, k.fwd_keep) = (false, false);
    k.fwd_to.clear();
    k.vac_saved = None;
    k.vac_src = 0;
    (k.vac_from_txt, k.vac_to_txt, k.vac_from_pending, k.vac_to_pending) = (None, None, false, false);
    (k.vac_reply_dirty, k.vac_forward_dirty, k.vac_audience_dirty) = (false, false, None);
    (k.vac_sync_dirty, k.fwd_typed, k.vac_off_failed) = (false, false, false);
    (k.vac_reply_waits, k.fwd_waits) = (false, false);
}

/// The out-of-office fields are loaded and belong to the account the pages are for.
pub(crate) fn vac_current(k: &Cache) -> bool { k.vacation.is_some() && !k.vac_account.is_empty() && k.vac_account == k.account }

fn vac_dirty(k: &Cache) -> bool { k.vac_reply_dirty || k.vac_forward_dirty || k.vac_audience_dirty.is_some() || k.vac_sync_dirty }

/// Stalwart keeps deleted items behind the OAuth `full` scope, which mdmail's browser sign-in does
/// not ask for (Z55, H2): a refusal on a browser sign-in says what works instead of a bare
/// "no permission". Signing in again cannot cure it, so no button.
fn archive_hint(err: String, oauth: bool) -> String {
    if oauth && err == crate::jmap::NO_PERMISSION {
        format!("{err} Recovering deleted items needs more access than a browser sign-in gives mdmail. Sign in with your password or an app password to use it.")
    } else { err }
}

/// Settings > Password & sign-in's masked addresses (Bulwark masked-email-settings.tsx). On an
/// account without them the section says why (never hidden without a word). Its result is
/// dropped when the page changed account or was reset.
fn load_masked(c: &Client, cache: &Shared) {
    let owner = claim_client(cache, c);
    let epoch = cache.lock().unwrap_or_else(|e| e.into_inner()).sec.epoch;
    // only a browser sign-in that lacks a scope it asked for can be cured by signing in again
    let oauth = c.tokens().is_some_and(|t| crate::oauth::lacks_requested_scope(&t));
    // no management capability on this account: Bulwark hides the section; mdmail says why
    // (a browser sign-in without the Stalwart scopes is the usual cause on v1.2.4)
    if crate::masked::context(c).is_none() {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.owner == owner && k.sec.epoch == epoch { (k.masked_shown, k.masked_state, k.masked_oauth) = (true, 3, oauth); }
        return;
    }
    let r = crate::masked::list(c);
    // the domains the new address may use: those of the account's own addresses (a courtesy)
    let domains = c.identities().map(|ids| crate::masked::address_domains(ids.iter().filter_map(|i| i["email"].as_str()))).unwrap_or_default();
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    // another account, or the page was reset (signed out, Settings closed) while it ran
    if k.owner != owner || k.sec.epoch != epoch { return; }
    k.masked_oauth = oauth;
    if !domains.contains(&k.masked_domain) { k.masked_domain.clear(); }
    k.masked_domains = domains;
    match r {
        Ok(list) => {
            let pages = list.len().div_ceil(crate::masked::PAGE_SIZE).max(1);
            k.masked_page = k.masked_page.min(pages - 1);
            if !list.iter().any(|m| m.id == k.masked_open) { k.masked_open.clear(); }
            // the open address as the server has it now, unless a description is typed or on its way
            if !masked_desc_unsaved(&k) && !masked_desc_saving(&k) {
                if let Some(m) = list.iter().find(|m| m.id == k.masked_open) {
                    k.masked_desc_base = m.description.clone().unwrap_or_default();
                    k.masked_desc = k.masked_desc_base.clone();
                }
            }
            k.masked = list;
            (k.masked_state, k.masked_shown, k.masked_needs_refresh) = (1, true, false);
        }
        Err(e) => {
            k.masked.clear();
            k.masked_state = if e.unavailable() { 3 } else if e.forbidden() { 2 } else { 4 };
            // "not supported" shows too, with its reason (never a silent hide)
            k.masked_shown = true;
        }
    }
}

/// Filters' read-only Server rules (Stalwart's `x:MailRule`): on an account or server without
/// them the section says why. Folder ids are shown by name.
fn load_server_rules(c: &Client, cache: &Shared, key: &str) {
    let oauth = c.tokens().is_some_and(|t| crate::oauth::lacks_requested_scope(&t));
    // no capability: say so without reading the folders for names
    if crate::masked::context(c).is_none() {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.account == key { (k.srules_oauth, k.srules_state) = (oauth, 3); k.srules.clear(); }
        return;
    }
    let names: std::collections::HashMap<String, String> = c.mailboxes().unwrap_or_default().iter()
        .filter_map(|m| Some((m["id"].as_str()?.to_string(), m["name"].as_str()?.to_string()))).collect();
    let folder = |id: &str| names.get(id).cloned().unwrap_or_else(|| "a folder".into());
    let r = crate::server_rules::list(c, &folder);
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    if k.account != key { return; }
    k.srules_oauth = oauth;
    match r {
        None => { k.srules.clear(); k.srules_state = 3; }
        Some(Ok(l)) => { k.srules = l; k.srules_state = 1; }
        Some(Err(e)) => { k.srules.clear(); k.srules_state = if e.unavailable() { 3 } else if e.forbidden() { 2 } else { 4 }; }
    }
}

/// The Server rules section of Filters (read-only).
pub(crate) fn server_rules_rows(k: &Cache, out: &mut Vec<SettingRow>) {
    out.push(row("section", "", "Server rules", "Rules kept on the server, such as those made in Outlook or Stalwart's web admin. They can only be changed where they were made.", "", false));
    if let Some((label, why)) = crate::server_rules::why_missing(k.srules_state, k.srules_oauth) {
        out.push(row("value", "", label, why, "", false));
        return;
    }
    if k.srules_state == 0 && !k.demo { out.push(row("value", "", "Loading server rules…", "", "", false)); return; }
    if k.srules.is_empty() { out.push(row("value", "", "No server rules", "", "", false)); }
    for r in &k.srules {
        let label = if r.enabled { r.name.clone() } else { format!("{} (off)", r.name) };
        out.push(row("value", "", &label, &format!("When {}. Then {}.", r.when, r.then), "", false));
    }
}

const SIEVE_CAP: &str = "urn:ietf:params:jmap:sieve";

pub(crate) struct FilterScript {
    pub scripts: Vec<Value>,
    pub state: String,
    pub text: String,
    pub extensions: Vec<String>,
}

fn standalone_vacation(scripts: &[Value]) -> bool {
    crate::vacation::active_vacation_script(scripts).is_some()
}

impl FilterScript {
    pub(crate) fn save_rules(&self, c: &Client, parsed: &crate::sieve::Parsed, rules: &[Value]) -> Result<String, String> {
        let text = self.render_rules(parsed, rules)?;
        save_script_at(c, &text, &self.scripts, &self.state)
    }

    pub(crate) fn render_rules(&self, parsed: &crate::sieve::Parsed, rules: &[Value]) -> Result<String, String> {
        let mut metadata = crate::sieve::with_rules(&parsed.metadata, rules);
        if standalone_vacation(&self.scripts) {
            if !self.extensions.iter().any(|ext| ext == "include") {
                return Err("This server cannot combine filters with automatic replies while the reply is on.".into());
            }
            metadata["includeVacation"] = json!(true);
        }
        let include = crate::vacation::vacation_include(&self.scripts, Some(&self.text));
        // Keep a single existing Bulwark include byte-for-byte during an unrelated rule edit.
        // New includes and scripts with possible handwritten includes use :once.
        let keep_bulwark_include = !standalone_vacation(&self.scripts) && include == crate::vacation::VACATION_SCRIPT_NAME
            && self.text.lines().filter(|line| line.trim() == r#"include :personal :optional "vacation";"#).count() == 1
            && !parsed.external.contains(r#""vacation""#);
        // an include written for every sender while the auto-reply is off stays so (Bulwark keeps
        // parsed.vacationAudienceIdle on a rule save)
        let idle = parsed.audience_idle && !standalone_vacation(&self.scripts);
        Ok(crate::sieve::generate_meta_with_vacation(&metadata, &parsed.external, &self.extensions, include, !keep_bulwark_include, idle))
    }

    pub(crate) fn commit_rules(&self, c: &Client, text: &str, check: &dyn Fn(bool) -> Result<(), String>) -> Result<(), String> {
        let target = crate::vacation::target_script(&self.scripts).and_then(|s| s["id"].as_str());
        write_filter_script(c, text, target, "mdmail", true, Some(&self.state), check).map(|_| ())
    }

    pub(crate) fn commit_vacation(&self, c: &Client, plan: crate::vacation::Plan,
        check: &dyn Fn(bool) -> Result<(), String>) -> Result<(), String> {
        crate::vacation::commit_filter_plan(c, plan, Some(&self.state), check)
    }
}

pub(crate) fn read_filter_script(c: &Client) -> Result<FilterScript, String> {
    read_filter_script_guarded(c, &|_| Ok(()))
}

pub(crate) fn read_filter_script_guarded(c: &Client, check: &dyn Fn(bool) -> Result<(), String>) -> Result<FilterScript, String> {
    let acc = c.account_for(SIEVE_CAP);
    check(false)?;
    let r = c.call(json!([["SieveScript/get", {"accountId": acc, "ids": null, "properties": ["id", "name", "blobId", "isActive"]}, "s"]]))?;
    let reply = r.first().ok_or("The server did not return its filters.")?;
    if reply[0] == "error" { return Err(crate::jmap::method_error(&reply[1])); }
    let scripts = reply[1]["list"].as_array().ok_or("The server did not return its filters.")?.clone();
    let state = reply[1]["state"].as_str().filter(|s| !s.is_empty()).ok_or("The server did not return the filter state.")?.to_string();
    let text = match crate::vacation::target_script(&scripts) {
        Some(active) => {
            let blob = active["blobId"].as_str().ok_or("The server did not return the script contents.")?;
            check(false)?;
            String::from_utf8(c.download_from(&acc, blob, "script.sieve", "application/sieve")?)
                .map_err(|_| "The script is not UTF-8.")?
        }
        None => String::new(),
    };
    let extensions = c.session["accounts"][&acc]["accountCapabilities"][SIEVE_CAP]["sieveExtensions"].as_array()
        .or_else(|| c.session["capabilities"][SIEVE_CAP]["sieveExtensions"].as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    Ok(FilterScript { scripts, state, text, extensions })
}

/// Refresh the script before a structured write. Keep the other client's changes, including
/// vacation metadata and hand-written blocks. An edit to this same rule needs a fresh review.
pub(crate) fn update_rules(c: &Client, cache: &Shared, state: &str, base: &Value, change: impl FnOnce(&[Value]) -> Vec<Value>) -> Result<String, String> {
    if cache.lock().unwrap_or_else(|e| e.into_inner()).account != c.state_key() { return Err("The account changed.".into()); }
    crate::vacation::serialized(c, || {
        let script = read_filter_script(c)?;
        if script.state != state { return Err("The script changed on the server. Reopen the filter to see the latest version.".into()); }
        let parsed = crate::sieve::parse(&script.text);
        let rules = parsed.metadata["rules"].as_array();
        if rules.is_some_and(|rules| crate::sieve::has_duplicate_rule_ids(rules)) { return Err(DUPLICATE_RULE_IDS.into()); }
        if parsed.locked { return Err("The script changed and its filters can no longer be edited here.".into()); }
        let rules = rules.ok_or("The script has no editable filters.")?;
        if let Some(id) = base["id"].as_str() {
            if rules.iter().find(|r| r["id"] == id) != Some(base) {
                return Err("This filter changed on the server. Cancel and reopen the filter to see the latest version.".into());
            }
        }
        let changed = change(rules);
        if changed == *rules { return Ok(script.state); }
        script.save_rules(c, &parsed, &changed)
    })
}

/// Fetch what a page needs. Runs on a background thread.
pub fn load(tab: &str, c: &Client, cache: &Shared) {
    let key = c.state_key();
    let epoch = cache.lock().unwrap_or_else(|e| e.into_inner()).vac_epoch;
    // typed passwords, codes and a secret just created are kept only while their page is open
    if tab != "security" { cache.lock().unwrap_or_else(|e| e.into_inner()).sec.forget_secrets(); }
    let res: Result<(), String> = (|| {
        match tab {
            // with the account's out-of-office writes held: a write taken from the page (its waiting
            // flags cleared) and not yet on the server would otherwise be overwritten by what the
            // server had before it, and sent back stale with the next edit
            "vacation" => crate::vacation::serialized(c, || -> Result<(), String> {
                let acc = c.account_for("urn:ietf:params:jmap:vacationresponse");
                let r = c.call(json!([["VacationResponse/get", {"accountId": acc, "ids": ["singleton"]}, "v"]]))?;
                let mut vac = r[0][1]["list"][0].clone();
                let emails: Vec<String> = c.identities().unwrap_or_default().iter().filter_map(|i| i["email"].as_str().map(String::from)).collect();
                let domains = crate::vacation::own_domains(&emails);
                let filters = crate::vacation::load_filters(c);
                // running from the filters script leaves the server's own script inactive, so the server reports "off"
                let on = vac["isEnabled"] == true || filters.as_ref().is_some_and(|f| f.includes_vacation);
                vac["isEnabled"] = json!(on);
                {
                    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                    // the pages moved on to another account (or signed out) meanwhile: not its data
                    if k.account != key || k.vac_epoch != epoch { return Ok(()); }
                    let ours = k.vac_account == key && k.vacation.is_some();
                    // what is typed and not written yet stays (a write still waiting, or one that failed)
                    let mut filters = filters;
                    if !(ours && k.vac_forward_dirty) {
                        (k.vac_forward_dirty, k.fwd_waits) = (false, false);
                        let f = filters.as_ref().and_then(|f| f.forward.as_ref());
                        k.fwd_enabled = f.is_some_and(|f| f["enabled"] == true);
                        k.fwd_keep = f.is_some_and(|f| f["keepCopy"] == true);
                        // an address typed while nothing is stored stays in the field (Bulwark keeps it
                        // too); once the server has one, the field shows that
                        if !(ours && k.fwd_typed && f.is_none()) {
                            k.fwd_typed = false;
                            k.fwd_to = f.and_then(|f| f["to"].as_str()).unwrap_or("").to_string();
                        }
                    }
                    if !ours { (k.vac_audience_dirty, k.vac_sync_dirty) = (None, false); }
                    if let (Some(a), Some(f)) = (k.vac_audience_dirty.clone(), filters.as_mut()) { f.audience = a; }
                    k.vac_filters = filters;
                    k.vac_domains = domains;
                    k.vac_saved = Some(reply_of(&vac, on));
                    if !(ours && k.vac_reply_dirty) {
                        (k.vac_reply_dirty, k.vac_reply_waits) = (false, false);
                        k.vac_src = 0;
                        k.vacation = Some(vac.clone());
                    }
                    // the date fields keep what was typed that is not a date (or not saved) yet
                    // a saved date shows as the server has it now; one not saved yet stays as typed
                    if !(ours && k.vac_from_pending) { (k.vac_from_txt, k.vac_from_pending) = (None, false); }
                    if !(ours && k.vac_to_pending) { (k.vac_to_txt, k.vac_to_pending) = (None, false); }
                    k.vac_account = key.clone();
                }
                Ok(())
            })?,
            "filters" => {
                load_server_rules(c, cache, &key);
                let FilterScript { scripts, state, text, extensions } = read_filter_script(c)?;
                let p = crate::sieve::parse(&text);
                // The rule editor needs mailbox paths. A failed load must not leave it using
                // an empty list that looks like a finished folder lookup.
                let boxes = c.mailboxes()?;
                let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                if k.account != key { return Ok(()); }
                k.filters_loaded = true;
                k.filter_state = state;
                k.sieve_ext = extensions;
                k.scripts = scripts;
                k.rules = p.metadata["rules"].as_array().cloned().unwrap_or_default();
                k.rules_locked = p.locked;
                k.script_text = text;
                k.mailboxes = boxes;
            }
            "organize" => store_mailboxes(cache, &c.state_key(), c.mailboxes()?),
            "recover" => {
                // Stalwart's deleted-item archive (x:ArchivedItem), as Bulwark's Recover deleted items
                // a reload (after a restore or a Load more) keeps how deep the list was read
                let depth = { let k = cache.lock().unwrap_or_else(|e| e.into_inner()); if k.account == key { k.archived_pos.max(ARCHIVE_PAGE) } else { ARCHIVE_PAGE } };
                let mut all = ArchivePage { items: vec![], ids: 0, more: false };
                loop {
                    let page = match fetch_archived(c, all.ids) {
                        Ok(p) => p,
                        // Stalwart only lets the `full` OAuth scope reach the archive; mdmail never asks for it
                        Err(e) if all.ids == 0 && e == crate::jmap::NO_PERMISSION && c.tokens().is_some() => {
                            let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                            if k.account == key { k.archived = vec![]; k.archived_pos = 0; k.archived_more = false; k.archived_oauth = true; }
                            return Ok(());
                        }
                        Err(e) if all.ids == 0 && e == UNLICENSED => {
                            let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                            if k.account == key { k.archived = vec![]; k.archived_pos = 0; k.archived_more = false; k.archive_unlicensed = Some(key.clone()); }
                            return Ok(());
                        }
                        Err(e) => return Err(e),
                    };
                    all.ids += page.ids;
                    all.more = page.more;
                    all.items.extend(page.items);
                    if !all.more || all.ids >= depth { break; }
                }
                let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                if k.account != key { return Ok(()); }
                k.archived_oauth = false;
                // the archive answered: a licence was added since, Recover is listed again
                k.archive_unlicensed = None;
                (k.archived, k.archived_pos) = (vec![], 0);
                absorb_archived(&mut k, all);
            }
            "calendars" => {
                let acc = c.personal_account_for(crate::calendar::CAL).ok_or("This login has no personal calendar account.")?;
                let r = c.call(json!([["Calendar/get", {"accountId": acc, "ids": null, "properties": ["id", "name", "color", "isDefault", "isVisible", "isSubscribed", "sortOrder", "myRights", "description", "defaultAlertsWithTime", "defaultAlertsWithoutTime"]}, "c"]]))?;
                if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
                let calendars = r[0][1]["list"].as_array().ok_or("The server did not return the calendars.")?;
                let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                if k.account == key && k.vac_epoch == epoch { k.calendars = sorted_calendars(calendars); }
            }
            "addressbooks" => {
                let acc = c.personal_account_for(crate::contacts::CAP).ok_or("This login has no personal address books.")?;
                let books = read_books(c, &acc, Value::Null);
                let categories = crate::contacts::categories::read(c);
                let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                if k.account != key { return Ok(()); }
                k.contact_categories = Some(categories);
                k.books = books?.0;
            }
            "account" => {
                let owner = claim_client(cache, c);
                // the storage line is a courtesy: a server without quotas, or one that refuses,
                // keeps the page. The identities are the `addresses` part's (on the same page since
                // lane 4), so their failure never blanks the storage line, nor this the identities.
                let quota = c.quotas().unwrap_or_default();
                let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                // another account's load started since: this one is out of date
                if k.owner != owner { return Ok(()); }
                k.quota = quota;
            }
            "addresses" => {
                let owner = claim_client(cache, c);
                let ids = c.identities()?;
                let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                if k.owner != owner { return Ok(()); }
                k.identities = ids;
                k.ids_loaded = true;
            }
            "composing" => {
                let owner = claim_client(cache, c);
                // a failed load is an error on the page, not an empty list
                let tpls = crate::templates::list(c)?;
                let supported = crate::templates::supported(c);
                let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                if k.owner != owner { return Ok(()); }
                k.templates = tpls;
                k.tpl_state = if supported { 1 } else { 2 };
            }
            "security" => {
                // the masked addresses load even when the account security part fails
                let sec = crate::security::load(c, cache);
                load_masked(c, cache);
                sec?;
            }
            _ => {}
        }
        Ok(())
    })();
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    // a load for an account the pages are no longer for leaves their error line alone, and a
    // failed load of another account's page does not speak for this one
    if k.account != key { return; }
    if matches!(tab, "account" | "addresses" | "composing" | "security") && k.owner != key { return; }
    if tab == "filters" && res.is_err() { k.filters_loaded = false; }
    k.error = res.err().map(|e| if tab == "recover" { archive_hint(e, c.tokens().is_some()) } else { e }).unwrap_or_default();
}

/// Password & sign-in has nothing of the server's to show, and the server has said so: the
/// account security load answered with no management capability (`sec.checked`, set by
/// security::load) and the masked addresses' load answered with nothing to show. Before both
/// answered the page stays empty rather than say "Nothing to manage on this server."
pub fn security_answered_empty(cache: &Shared) -> bool {
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    k.sec.checked && k.masked_state != 0 && k.sec.cap.is_none() && !k.masked_shown
}

const ARCHIVE_PAGE: usize = 100;

/// The archive's answer without an Enterprise licence (Stalwart v1.2.4
/// `jmap/src/registry/mod.rs` assert_enterprise_object: forbidden, "only available in the
/// Enterprise edition").
pub const UNLICENSED: &str = "Recovering deleted items requires a Stalwart Enterprise licence.";

fn unlicensed(err: &Value) -> bool {
    err["type"] == "forbidden" && ["description", "detail", "details"].iter()
        .any(|f| err[*f].as_str().is_some_and(|d| d.contains("Enterprise edition")))
}

/// Why a page left the list for this session (settings-plan.md §3, L11), shown at the top of
/// the page when a search or a link opens it anyway.
/// Recover deleted items: its one section, and the plain line in its box when there is nothing to list.
pub const RECOVER_HEADING: &str = "Recoverable items";
const SIGNED_OUT_RECOVER: &str = "Sign in to check for recoverable items.";
const NOTHING_TO_RECOVER: &str = "Nothing to recover. There are no recoverable items in the server\u{2019}s archive.";

/// A line of plain text in a page's box.
pub fn note(text: &str) -> SettingRow { row("value", "", text, "", "", false) }

/// The line a server page shows when it could not be read (with the server's own words under
/// it when they say more).
pub const LOAD_FAILED: &str = "Could not load from the server";

pub fn unavailable_note(reason: &str) -> SettingRow {
    row("section", "", "Not available on this server", reason, "", false)
}

/// One page of the archive, newest first: the ids from `position` (Stalwart sorts by id only, and
/// ids are time-ordered, so id descending is newest first), then their items.
struct ArchivePage { items: Vec<Value>, ids: usize, more: bool }

fn fetch_archived(c: &Client, position: usize) -> Result<ArchivePage, String> {
    let acc = c.account.clone();
    let query = |filter: bool, sort: bool| {
        let mut a = json!({"accountId": acc, "limit": ARCHIVE_PAGE + 1, "position": position});
        if filter { a["filter"] = json!({"accountId": acc}); }
        if sort { a["sort"] = json!([{"property": "id", "isAscending": false}]); }
        c.request_using(&ARCHIVE_USING, json!([["x:ArchivedItem/query", a, "q"]]))
    };
    let (mut filter, mut sort) = (true, true);
    let mut q = query(filter, sort)?;
    for _ in 0..2 {
        match q[0][1]["type"].as_str() {
            Some("unsupportedFilter") if q[0][0] == "error" && filter => filter = false,
            Some("unsupportedSort") if q[0][0] == "error" && sort => sort = false,
            _ => break,
        }
        q = query(filter, sort)?;
    }
    if q[0][0] == "error" {
        if unlicensed(&q[0][1]) { return Err(UNLICENSED.into()); }
        return Err(crate::jmap::method_error(&q[0][1]));
    }
    let mut ids: Vec<Value> = q[0][1]["ids"].as_array().cloned().unwrap_or_default();
    // one more than a page asked for tells whether there is a next page
    let more = ids.len() > ARCHIVE_PAGE;
    ids.truncate(ARCHIVE_PAGE);
    let mut items = vec![];
    for chunk in ids.chunks(c.max_get()) {
        let g = c.request_using(&ARCHIVE_USING, json!([["x:ArchivedItem/get", {"accountId": acc, "ids": chunk}, "g"]]))?;
        if g[0][0] == "error" { return Err(crate::jmap::method_error(&g[0][1])); }
        items.extend(g[0][1]["list"].as_array().cloned().unwrap_or_default());
    }
    Ok(ArchivePage { more, ids: ids.len(), items })
}

/// Add a page to the list: nothing twice, newest deletion first.
fn absorb_archived(k: &mut Cache, page: ArchivePage) {
    k.archived_pos += page.ids;
    k.archived_more = page.more;
    for it in page.items {
        if k.archived.iter().any(|x| x["id"] == it["id"]) { continue; }
        k.archived.push(it);
    }
    k.archived.sort_by(|a, b| b["archivedAt"].as_str().unwrap_or("").cmp(a["archivedAt"].as_str().unwrap_or("")));
}

/// What an archived item is called, what it is, and a detail line: by its real type, since the
/// archive also holds events, contacts, files and filter scripts.
fn archived_parts(it: &Value) -> (String, &'static str, String) {
    let text = |k: &str| it[k].as_str().filter(|s| !s.is_empty()).map(String::from);
    match it["@type"].as_str().unwrap_or("Email") {
        "CalendarEvent" => (text("title").unwrap_or_else(|| "(no title)".into()), "Event", crate::mail::parse_time(&it["startTime"]).map(|t| format!("Starts {}", crate::cal_fmt::DateFmt::current().stamp(t.naive_local(), true, false))).unwrap_or_default()),
        "ContactCard" => (text("name").unwrap_or_else(|| "(no name)".into()), "Contact", String::new()),
        "FileNode" => (text("name").unwrap_or_else(|| "(no name)".into()), "File", String::new()),
        "SieveScript" => (text("name").unwrap_or_else(|| "(no name)".into()), "Filter script", String::new()),
        _ => (text("subject").unwrap_or_else(|| "(no subject)".into()), "Message", text("from").unwrap_or_default()),
    }
}

/// What a part that lives on the server shows without one (the demo, signed out): a heading with
/// a line saying so (the page draws it as a note), never an endless "Loading…". Account and
/// Composing keep their own rows.
pub fn offline_note(part: &str) -> Option<SettingRow> {
    let (label, desc) = match part {
        "addresses" => ("Your addresses", "Sign in to edit sending addresses and their signatures."),
        "security" => ("Password & sign-in", "Your password, two-step sign-in and app passwords are kept on your mail server. Sign in to an account to change them."),
        "vacation" => ("Out of office", "The automatic reply is kept on your mail server. Sign in to an account to set it."),
        "filters" => ("Filters", "Sign in to see and change the filters for incoming mail."),
        "recover" => (RECOVER_HEADING, ""),
        "organize" => ("Your folders", "Your folders are on your mail server. Sign in to an account to create, rename and delete them."),
        "calendars" => ("Your calendars", "Sign in to an account to create, rename, colour and delete calendars."),
        "addressbooks" => ("Your address books", "Sign in to an account to create, rename and delete address books."),
        _ => return None,
    };
    Some(row("section", "", label, desc, "", false))
}

/// What a server part shows without a server (the demo, no session): its note, and for account
/// security the API keys and Encryption at rest sections too, unavailable, with why.
pub fn offline_rows(part: &str) -> Option<Vec<SettingRow>> {
    let mut out = vec![offline_note(part)?];
    if part == "recover" { out.push(note(SIGNED_OUT_RECOVER)); }
    if part == "security" {
        out.push(row("section", "", "Sign-in", "Sign in to see how mdmail connects to your account.", "", false));
        out.push(row("section", "", "Two-step sign-in", "Sign in to manage verification codes for your account.", "", false));
        out.push(row("section", "", "Your own sign-in client", "Sign in to set a Client ID and optional Client secret for your account.", "", false));
        out.push(row("section", "", "App passwords", "Sign in to create or remove passwords for other mail apps.", "", false));
        out.push(row("section", "", "API keys", "Keys for scripts and integrations that talk to the server directly.", "", false));
        out.push(row("value", "", "API keys", "They are created on your mail server. Sign in to an account to create and delete them.", "Needs a server", false));
        out.push(row("section", "", "Encryption at rest", "Encrypt the mail the server stores for you with your public key (S/MIME or PGP).", "", false));
        out.push(row("value", "", "Encryption at rest", "Your mail server encrypts what it stores. Sign in to an account to add a public key and turn it on.", "Needs a server", false));
    }
    Some(out)
}

/// Rows for server-backed pages; `None` for pages this module doesn't own. `prefs` are the
/// settings the caller holds: nothing here takes their lock again.
pub fn rows(tab: &str, cache: &Shared, prefs: &crate::settings::Settings) -> Option<Vec<SettingRow>> {
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    // The demo shows read-only snapshots of empty Rules and Recovery.
    if k.demo {
        match tab {
            // masked addresses only from the automation's fixture (`settings masked-fixture`)
            "security" => return offline_rows(tab).map(|mut r| { if k.masked_shown { r.extend(masked_rows(&k)); } r }),
            "vacation" => return Some(crate::ui::settings_page::vacation::demo_rows(&k)),
            "recover" => return Some(vec![row("section", "", RECOVER_HEADING, "", "", false), note(SIGNED_OUT_RECOVER)]),
            _ => {}
        }
    }
    let mut out = vec![];
    // the account part cannot fail (its storage line is a courtesy): an error on Account is the
    // addresses part's, said once, there
    if !k.error.is_empty() && tab != "account" {
        // nothing loaded yet: the error stands under the identities' own heading
        if tab == "addresses" && !k.ids_loaded && k.identities.is_empty() {
            out.push(row("section", "", "Your addresses", "The addresses you can send from, each with its own name and signature.", "", false));
        }
        if tab == "recover" { out.push(row("section", "", RECOVER_HEADING, "", "", false)); }
        // the server's words under the line, unless they only say the line again
        let same = |a: &str, b: &str| a.trim().trim_end_matches('.').eq_ignore_ascii_case(b.trim().trim_end_matches('.'));
        let detail = if same(&k.error, LOAD_FAILED) { "" } else { k.error.as_str() };
        out.push(row("value", "", LOAD_FAILED, detail, "", false));
        // Filters has its own Retry below; every other server page reads again from here
        if tab != "filters" { out.push(row("button", "server.rule.reload", "This page", "Read this page from the server again.", "Retry", false)); }
    }
    let quota = if tab == "account" { quota_rows(&k.quota) } else { vec![] };
    match tab {
        "security" => {
            // hidden (None) for an account without Stalwart's management capability, and the
            // masked addresses only once the server answered for them (most servers have none)
            let sec = crate::security::rows(&k.sec);
            let masked = k.masked_shown.then(|| masked_rows(&k));
            if sec.is_none() && masked.is_none() { return None; }
            out.extend(sec.unwrap_or_default());
            // A sign-in can offer local client settings even without the server-side capability.
            if k.sec.cap.is_none() && k.sec.checked && k.masked_state != 0 {
                out.extend(security_missing_rows(k.masked_oauth));
            }
            out.extend(masked.unwrap_or_default());
            return Some(out);
        }
        "vacation" => return Some(crate::ui::settings_page::vacation::rows(&k, out)),
        "filters" => {
            out.push(row("section", "", "Filters", "", "", false));
            let locked = k.rule_lock_reason();
            let empty = locked.is_none() && k.rules.is_empty() && k.error.is_empty() && k.rule_editor.is_none();
            if let Some(reason) = locked {
                if k.filters_loaded { out.push(row("section", "server.rule.toolbar", "Your filters", "", "", false)); }
                out.push(row("value", "", "Edit the mail filter script", reason, "", false));
            } else if k.filters_loaded || k.demo || k.rule_editor.is_some() {
                crate::rule_settings::rows(&k, &mut out);
            } else if !k.error.is_empty() {
                out.push(row("button", "server.rule.reload", "Filters and folders", "Read the filters and available folders again.", "Retry", false));
            }
            // (under New filter, in the list's box)
            if empty { out.push(row("empty", "", "No filters yet.", "Add a filter to act on incoming mail.", "filter", false)); }
            if locked.is_none() && k.rule_editor.is_some() { return Some(out); }
            server_rules_rows(&k, &mut out);
            out.push(row("section", "", "Script", "The mail filter script your server runs (advanced).", "", false));
            if let Some(script) = crate::vacation::target_script(&k.scripts) {
                let label = if script["isActive"] == true { "Active script" } else { "Filters script" };
                let name = script["name"].as_str().unwrap_or("Mail filters");
                out.push(row("value", "", &format!("{label}: {name}"), "", "", false));
            } else if k.error.is_empty() {
                out.push(row("empty", "", "No active script", "Edit the script to write your own mail filters.", "doc", false));
            }
            if k.filters_loaded {
                out.push(row("textarea", "server.sieve.text", "Script", "Example:  require \"fileinto\";  if address :is \"from\" \"news@example.com\" { fileinto \"Newsletters\"; }", &k.script_text, false));
            }
        }
        "recover" => {
            let empty = k.error.is_empty() && k.archived.is_empty() && !k.archived_oauth;
            if k.error.is_empty() { out.push(row("section", "", RECOVER_HEADING, "", "", false)); }
            if k.archived_oauth {
                out.push(row("button", crate::security::SIGN_IN_AGAIN_KEY, "Not available with this sign-in", "Use your password or an app password to open this server\u{2019}s archive.", "Sign in again\u{2026}", false));
            }
            if empty { out.push(note(NOTHING_TO_RECOVER)); }
            for it in k.archived.iter() {
                let id = it["id"].as_str().unwrap_or("");
                let when = crate::mail::parse_time(&it["archivedAt"])
                    .map(|t| crate::cal_fmt::DateFmt::current().stamp(t.naive_local(), true, false)).unwrap_or_default();
                let (title, kind, detail) = archived_parts(it);
                let desc = if detail.is_empty() { format!("{kind} \u{b7} Deleted {when}") } else { format!("{kind} \u{b7} {detail} \u{b7} Deleted {when}") };
                out.push(row("button", &format!("server.restore:{id}"), &title, &desc, "Restore", false));
            }
            if k.archived_more {
                out.push(row("button", "server.recover.more", "Older items", "There are more deleted items in the archive.", "Load more", false));
            }
        }
        "calendars" => {
            out.push(row("section", "", "Calendars", "Create, rename, colour, show or hide and delete your calendars.", "", false));
            out.push(row("text", "server.cal.newname", "New calendar", "Type a name, then press Create.", &k.new_cal, false));
            out.push(row("button", "server.cal.create", "", "", "Create", false));
            for cal in &k.calendars {
                let id = cal["id"].as_str().unwrap_or("");
                let name = cal["name"].as_str().unwrap_or("Calendar");
                let mut desc = vec![];
                if cal["isDefault"] == true { desc.push("Default"); }
                if cal["isVisible"] == false { desc.push("Hidden"); }
                out.push(row("section", &format!("calset:{id}"), name, &desc.join(" · "), "", false));
                out.push(row("text", &format!("server.cal.rename:{id}"), "Name", "", name, false));
                let color = cal["color"].as_str().unwrap_or("#3b82f6").to_lowercase();
                let mut labels: Vec<&str> = CAL_COLORS.iter().map(|c| c.1).collect();
                let idx = CAL_COLORS.iter().position(|c| c.0 == color).unwrap_or(labels.len());
                labels.push("Custom");
                let mut r = sel(&format!("server.cal.color:{id}"), "Colour", &labels, idx as i32);
                r.text = s(&color);
                out.push(r);
                out.push(row("toggle", &format!("server.cal.visible:{id}"), "Show in calendar", "", "", cal["isVisible"] != false));
                if cal["isDefault"] != true {
                    out.push(row("button", &format!("server.cal.default:{id}"), "Default calendar", "New events go here.", "Set as default", false));
                    out.push(row("button", &format!("server.cal.delete:{id}"), "", "Deletes the calendar and all its events.", "Delete calendar", false));
                }
            }
        }
        "addressbooks" => {
            out.push(row("section", "", "Address books", "Create, rename and delete your address books.", "", false));
            out.push(row("text", "server.book.newname", "New address book", "Type a name, then press Create.", &k.new_book, false));
            out.push(row("button", "server.book.create", "", "", "Create", false));
            for b in &k.books {
                let id = b["id"].as_str().unwrap_or("");
                let name = b["name"].as_str().unwrap_or("Address book");
                out.push(row("section", &format!("bookset:{id}"), name, if b["isDefault"] == true { "Default" } else { "" }, "", false));
                out.push(row("text", &format!("server.book.rename:{id}"), "Name", "", name, false));
                if b["isDefault"] != true {
                    out.push(row("button", &format!("server.book.default:{id}"), "Default address book", "New contacts go here.", "Set as default", false));
                    out.push(row("button", &format!("server.book.delete:{id}"), "", "Deletes the address book and its contacts.", "Delete address book", false));
                }
            }
        }
        "organize" => {
            let icons = crate::folders::appearance_map(prefs.prefs.get(crate::folders::KEY_ICONS), &k.account);
            let counts = crate::folders::appearance_map(prefs.prefs.get(crate::folders::KEY_COUNT_MODES), &k.account);
            if !k.mailboxes.is_empty() {
                out.push(row("section", "", "Standard folder roles", "Choose the folder that serves each role.", "", false));
                for (role, label) in crate::folders::STANDARD_ROLES {
                    let name = k.mailboxes.iter().find(|m| m["role"] == role)
                        .and_then(|m| m["name"].as_str()).unwrap_or("None");
                    out.push(row("button", &format!("folder.role:{role}"), label, "", name, false));
                }
            }
            out.push(row("section", "", "Your folders", "Create, rename and delete your folders.", "", false));
            out.push(row("text", "server.folder.newname", "New folder", "Type a name, then press Create.", &k.new_folder, false));
            out.push(row("button", "server.folder.create", "", "", "Create", false));
            let mut boxes: Vec<&Value> = k.mailboxes.iter().collect();
            boxes.sort_by_key(|m| (m["role"].is_null(), m["name"].as_str().unwrap_or("").to_lowercase()));
            for m in boxes {
                let id = m["id"].as_str().unwrap_or("");
                let role = m["role"].as_str().unwrap_or("");
                let desc = if role.is_empty() { format!("{} messages", m["totalEmails"]) } else { format!("System folder ({role}), {} messages", m["totalEmails"]) };
                out.push(row("text", &format!("server.folder.rename:{id}"), m["name"].as_str().unwrap_or(""), &desc, m["name"].as_str().unwrap_or(""), false));
                if role.is_empty() {
                    out.push(row("button", &format!("server.folder.delete:{id}"), "", "", "Delete", false));
                }
                let subscribed = m["isSubscribed"] != false;
                out.push(row("button", &format!("folder.subscribe:{id}"), "Folder subscription", "", if subscribed { "Unsubscribe" } else { "Subscribe" }, false));
                let icon = icons.and_then(|v| v[id].as_str()).unwrap_or("Default icon");
                out.push(row("button", &format!("folder.icon:{id}"), "Folder icon", "", icon, false));
                let count = counts.and_then(|v| v[id].as_str())
                    .and_then(crate::folders::CountMode::parse).map_or("Default", |mode| mode.label());
                out.push(row("button", &format!("folder.counter:{id}"), "Folder message count", "", count, false));
            }
        }
        "account" | "addresses" | "composing" if tab == "composing" || !k.identities.is_empty() || !quota.is_empty() || k.ids_loaded || (tab == "addresses" && !k.error.is_empty()) => {
            if tab == "account" { out.extend(quota); }
            let list = ordered_identities(&k);
            let edit_label = |id: &str| -> &str {
                if k.id_form.as_ref().is_some_and(|x| x.id == id) { "Editing" }
                else if k.confirm_delete == format!("identedit:{id}") { "Click again to discard what you typed" }
                else { "Edit" }
            };
            if tab == "addresses" && (k.ids_loaded || !k.identities.is_empty()) {
                // Bulwark's identity manager: the first is the primary (default) sender
                out.push(row("section", "", "Your addresses", "The addresses you can send from, each with its own name and signature.", "", false));
                // New in one place on every list page: the first row of its box (Phase 3, M02), its
                // form opening there; an address being edited opens its form under the list
                let add_at = out.len();
                if list.is_empty() { out.push(row("value", "", "No addresses yet.", "", "", false)); }
                let reply_only = crate::identities::reply_only_ids(crate::settings::Settings::load().prefs.get(crate::identities::KEY_REPLY_ONLY), &k.owner_key);
                for (n, i) in list.iter().enumerate() {
                    let id = i["id"].as_str().unwrap_or("");
                    let title = i["name"].as_str().map(str::trim).filter(|x| !x.is_empty()).unwrap_or("(no name)");
                    // one row per address: the page draws Edit and the overflow menu in it (the
                    // flags say what the menu offers; the primary has no menu, mail goes out from it)
                    let mut flags: Vec<String> = vec![];
                    if n == 0 { flags.push(IDENT_PRIMARY.into()); }
                    else if !k.id_busy {
                        flags.push(IDENT_MORE.into());
                        flags.push(IDENT_SET_PRIMARY.into());
                        // not one the server keeps
                        if crate::identities::may_delete(i) { flags.push(IDENT_DELETE.into()); }
                    }
                    let mut r = row("identity", &format!("server.ident.edit:{id}"), title, &crate::identities::hint(i), edit_label(id), false);
                    r.options = flags;
                    out.push(r);
                    // Bulwark's "Offer for new mail" (#1673): not for the default address, which new mail starts from
                    if n > 0 && !k.owner_key.is_empty() {
                        let offered = !reply_only.iter().any(|x| x == id);
                        out.push(row("toggle", &format!("server.ident.offer:{id}"), "Offer for new mail",
                            "Off: only used to reply to mail sent to this address.", "", offered));
                    }
                }
                if k.id_busy && k.id_form.is_none() { out.push(row("value", "", "Deleting…", "", "", false)); }
                let adding = k.id_form.as_ref().is_some_and(|x| x.id.is_empty());
                let mut add = vec![];
                if k.id_form.is_none() && !k.id_busy { add.push(row("button", "server.ident.new", "Add an address", "Send from another address you own.", "Add address", false)); }
                if adding { identity_form_rows(&k, &mut add); } else { identity_form_rows(&k, &mut out); }
                out.splice(add_at..add_at, add);
            }
            // the signatures are edited with their address on Account > Email addresses (Composing links there)
            if tab == "composing" {
                out.push(row("section", "", "Email templates", "Reusable messages, shared with Bulwark (kept in your Inbox's metadata). Insert them from the composer.", "", false));
                if k.tpl_state == 2 {
                    out.push(row("value", "", "This server keeps no metadata", "Templates need it (Stalwart 1.0 or later has it), so none can be stored or shown here.", "", false));
                }
                for t in &k.templates {
                    let id = t["id"].as_str().unwrap_or("");
                    let mut desc = t["subject"].as_str().unwrap_or("").to_string();
                    if let Some(c) = t["category"].as_str().filter(|c| !c.is_empty()) { desc = if desc.is_empty() { c.into() } else { format!("{c} · {desc}") }; }
                    if t["isHTML"] == true { desc = if desc.is_empty() { "Rich text".into() } else { format!("{desc} · rich text") }; }
                    out.push(row("button", &format!("server.tpl.edit:{id}"), t["name"].as_str().unwrap_or("(unnamed)"), &desc, if k.tpl_edit == id { "Editing" } else { "Edit" }, false));
                    out.push(row("button", &format!("server.tpl.delete:{id}"), "", "", "Delete", false));
                }
                let editing = !k.tpl_edit.is_empty();
                // the form only when asked for (or holding something typed): ten fields always open
                // under the list was most of the page
                let typed = format!("{:?}", form_fields(&k)) != format!("{:?}", crate::templates::Fields::default());
                if !editing && !k.tpl_open && !typed {
                    if k.tpl_state != 2 {
                        if k.templates.is_empty() {
                            if let Some(h) = out.iter_mut().rev().find(|r| r.kind == "section" && r.label == "Email templates") { h.desc = format!("No templates yet. {}", h.desc); }
                        }
                        out.push(row("button", "server.tpl.new", "", "", "New template", false));
                    }
                    return Some(out);
                }
                out.push(row("section", "", if editing { "Edit template" } else { "New template" }, "", "", false));
                out.push(row("text", "server.tpl.name", "Name", "", &k.tpl_name, false));
                out.push(row("text", "server.tpl.category", "Category", "Optional", &k.tpl_category, false));
                out.push(row("text", "server.tpl.subject", "Subject", "", &k.tpl_subject, false));
                out.push(row("toggle", "server.tpl.html", "Rich text (HTML) body", "Off: plain text. On: the body below is HTML; scripts and the like are removed when it is saved.", "", k.tpl_html));
                out.push(row("textarea", "server.tpl.body", if k.tpl_html { "Body (HTML)" } else { "Body" },
                    "Placeholders: {{recipient_name}}, {{company}}, {{date}}, {{short_date}}, {{day}}, {{month}}, {{year}}, {{day_of_week}}, {{sender_name}}, or your own; {{name:default}} gives a default.", &k.tpl_body, false));
                out.push(row("text", "server.tpl.to", "To", "Comma separated; put in new messages", &k.tpl_to, false));
                out.push(row("text", "server.tpl.cc", "Cc", "", &k.tpl_cc, false));
                out.push(row("text", "server.tpl.bcc", "Bcc", "", &k.tpl_bcc, false));
                out.push(row("toggle", "server.tpl.fav", "Favourite", "", "", k.tpl_fav));
                if !k.tpl_error.is_empty() { out.push(row("value", "", "Not saved", &k.tpl_error, "", false)); }
                out.push(row("button", "server.tpl.create", "", "", if k.tpl_saving.is_some() { "Saving\u{2026}" } else if editing { "Save changes" } else { "Save template" }, false));
                out.push(row("button", "server.tpl.cancel", "", "", "Cancel", false));
            }
            return Some(out);
        }
        _ => return None,
    }
    Some(out)
}

/// Apply an edit locally (instant) and return a server write to run in the background.
pub fn edit(key: &str, value: &Value, cache: &Shared) -> Option<Box<dyn FnOnce(&Client) -> Result<(), String> + Send>> {
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    // Offer for new mail: kept on this machine (and settings sync) per account, as the default sender
    if let Some(id) = key.strip_prefix("server.ident.offer:") {
        if k.owner_key.is_empty() || !k.identities.iter().any(|i| i["id"] == id) { return None; }
        let (account, reply_only) = (k.owner_key.clone(), !value.as_bool().unwrap_or(true));
        drop(k);
        crate::settings::update_pref(crate::identities::KEY_REPLY_ONLY, |v| crate::identities::set_reply_only(v, &account, id, reply_only));
        return None;
    }
    if let Some(field) = key.strip_prefix("server.sec.") {
        crate::security::edit(&mut k.sec, field, value);
        return None;
    }
    if key == "server.vacation.template" {
        k.vac_template = value.as_u64().unwrap_or_default() as usize;
        return None;
    }
    if let Some(field) = key.strip_prefix("server.vacation.") { return edit_vacation(field, value, &mut k, cache.clone()); }
    if let Some(field) = key.strip_prefix("server.rule.") {
        if field == "details" {
            if let Some(show) = value.as_bool() { k.rules_compact = !show; }
            return None;
        }
        if k.rule_lock_reason().is_some() { return None; }
        if let Some(id) = field.strip_prefix("toggle:") {
            if k.demo {
                if let Some(rule) = k.rules.iter_mut().find(|r| r["id"] == id) {
                    rule["enabled"] = value.clone();
                    k.script_text = crate::sieve::generate(&k.rules, "");
                }
                return None;
            }
            if !k.filters_loaded { return None; }
            let id = id.to_string();
            let base = k.rules.iter().find(|r| r["id"] == id)?.clone();
            let state = k.filter_state.clone();
            let enabled = value.as_bool()?;
            drop(k);
            let cache = cache.clone();
            return Some(Box::new(move |c| update_rules(c, &cache, &state, &base, |rules| {
                let mut rule = base.clone();
                rule["enabled"] = json!(enabled);
                crate::filters_x::with_rule(rules, rule, Some(&id))
            }).map(|_| ())));
        }
        if let Some(editor) = &mut k.rule_editor { crate::rule_settings::edit(editor, field, value); }
        return None;
    }
    if key.starts_with("server.tpl.") { k.tpl_gen += 1; }
    match key {
        "server.tpl.name" => { k.tpl_name = value.as_str().unwrap_or("").into(); return None; }
        "server.tpl.subject" => { k.tpl_subject = value.as_str().unwrap_or("").into(); return None; }
        "server.tpl.body" => { k.tpl_body = value.as_str().unwrap_or("").into(); return None; }
        "server.tpl.category" => { k.tpl_category = value.as_str().unwrap_or("").into(); return None; }
        "server.tpl.to" => { k.tpl_to = value.as_str().unwrap_or("").into(); return None; }
        "server.tpl.cc" => { k.tpl_cc = value.as_str().unwrap_or("").into(); return None; }
        "server.tpl.bcc" => { k.tpl_bcc = value.as_str().unwrap_or("").into(); return None; }
        "server.tpl.html" => {
            // the body changes format with the switch (Bulwark template-form.tsx toggleHTML)
            let on = value.as_bool().unwrap_or(false);
            if on != k.tpl_html {
                k.tpl_body = if on { crate::rte::html::export(&crate::rte::model::Doc { blocks: crate::rte::html::import_text(&k.tpl_body) }) } else { crate::rte::html::html_text(&k.tpl_body) };
            }
            k.tpl_html = on;
            return None;
        }
        "server.tpl.fav" => { k.tpl_fav = value.as_bool().unwrap_or(false); return None; }
        _ => {}
    }
    if key == "server.cal.newname" { k.new_cal = value.as_str().unwrap_or("").to_string(); return None; }
    if key == "server.book.newname" { k.new_book = value.as_str().unwrap_or("").to_string(); return None; }
    if let Some(rest) = key.strip_prefix("server.cal.").or(key.strip_prefix("server.book.")) {
        let book = key.starts_with("server.book.");
        let (field, id) = rest.split_once(':')?;
        let id = id.to_string();
        let patch = match field {
            "rename" => { let n = value.as_str().unwrap_or("").trim().to_string(); if n.is_empty() { return None; } json!({"name": n}) }
            "color" => { let i = value.as_i64().unwrap_or(-1); if i < 0 || i as usize >= CAL_COLORS.len() { return None; } json!({"color": CAL_COLORS[i as usize].0}) }
            "visible" => json!({"isVisible": value.as_bool().unwrap_or(true)}),
            _ => return None,
        };
        let list = if book { &mut k.books } else { &mut k.calendars };
        if let Some(x) = list.iter_mut().find(|x| x["id"] == id.as_str()) { for (pk, pv) in patch.as_object().unwrap() { x[pk] = pv.clone(); } }
        return Some(Box::new(move |c: &Client| collection_set(c, book, json!({"update": { id: patch }}))));
    }
    if key == "server.folder.newname" { k.new_folder = value.as_str().unwrap_or("").to_string(); return None; }
    if let Some(id) = key.strip_prefix("server.folder.rename:") {
        let (id, name) = (id.to_string(), value.as_str().unwrap_or("").trim().to_string());
        if name.is_empty() { return None; }
        return Some(Box::new(move |c: &Client| c.rename_mailbox(&id, &name)));
    }
    if let Some(field) = key.strip_prefix("server.ident.f.") {
        // the form is typed into locally; Save writes it (Bulwark identity-form.tsx). While a
        // save is on its way it takes no input (Bulwark disables it while submitting).
        if k.id_busy { return None; }
        let text = value.as_str().unwrap_or("").to_string();
        let mut next = k.id_gen;
        if let Some(x) = k.id_form.as_mut() {
            match field {
                "name" => x.f.name = text,
                "email" => x.f.email = text,
                "replyTo" => x.f.reply_to = text,
                "bcc" => x.f.bcc = text,
                "sig" => x.f.signature = text,
                "html" => {
                    let on = value.as_bool().unwrap_or(false);
                    if on != x.f.html { x.f.signature = crate::identities::switch_format(&x.f.signature, on); }
                    x.f.html = on;
                }
                _ => return None,
            }
            x.error.clear();
            next += 1;
        }
        k.id_gen = next;
        if k.confirm_delete.starts_with("ident") { k.confirm_delete.clear(); }
        return None;
    }
    match key {
        "server.masked.desc" => { k.masked_desc = value.as_str().unwrap_or("").into(); }
        "server.masked.newdomain" => {
            let i = value.as_u64().unwrap_or(0) as usize;
            k.masked_domain = i.checked_sub(1).and_then(|i| k.masked_domains.get(i)).cloned().unwrap_or_default();
            if k.confirm_delete == "masked:create" { k.confirm_delete.clear(); }
        }
        "server.masked.newdesc" | "server.masked.newsite" => {
            let text = value.as_str().unwrap_or("");
            let field = if key.ends_with("newdesc") { &mut k.masked_new_desc } else { &mut k.masked_new_site };
            if *field != text {
                *field = text.into();
                if k.confirm_delete == "masked:create" { k.confirm_delete.clear(); }
            }
        }
        _ => {}
    }
    None
}

/// A save or delete of an identity was answered (or refused before it went out). Only the page
/// of the account it was made for is touched: it takes input again, a saved form closes (so a
/// second Save cannot add the address again), a refused one shows why. `closes`: the identity
/// whose form a delete closes. `generation`: the page's `id_gen` when the change went out; a
/// late answer of an older one (the account was left and opened again meanwhile, so another
/// form or another change may be on the page) changes nothing.
pub fn identity_done(g: &mut Cache, owner: &str, generation: u64, r: &Result<(), String>, save: bool, closes: Option<&str>) {
    if g.owner != owner || g.id_gen != generation { return; }
    g.id_busy = false;
    g.id_deleting = false;
    match r {
        Ok(()) => {
            if save || g.id_form.as_ref().is_some_and(|x| Some(x.id.as_str()) == closes) { g.id_form = None; g.id_gen += 1; }
        }
        Err(e) => { if save { if let Some(x) = g.id_form.as_mut() { x.error = e.clone(); } } }
    }
}

/// The identity and masked-address buttons. None: not one of them.
fn identity_button(key: &str, cache: &Shared) -> Option<Option<Job>> {
    use crate::identities as ids;
    // one identity change at a time: nothing else of the identities while one is on its way
    if key.starts_with("server.ident.") && cache.lock().unwrap_or_else(|e| e.into_inner()).id_busy { return Some(None); }
    // opening, switching and closing the address form change only the page (no server job,
    // no Saving… and Saved.: review N4)
    if key == "server.ident.new" || key == "server.ident.cancel" {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        // what is half typed is not thrown away by one click (Bulwark confirmDiscard)
        let ask = if key == "server.ident.new" { "identnew" } else { "identcancel" };
        if form_dirty(&k) && k.confirm_delete != ask { k.confirm_delete = ask.into(); return Some(None); }
        k.confirm_delete.clear();
        k.id_gen += 1;
        k.id_form = (key == "server.ident.new").then(IdForm::default);
        return Some(None);
    }
    if let Some(id) = key.strip_prefix("server.ident.edit:") {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.id_form.as_ref().is_some_and(|x| x.id == id) { return Some(None); }
        let ask = format!("identedit:{id}");
        if form_dirty(&k) && k.confirm_delete != ask { k.confirm_delete = ask; return Some(None); }
        k.confirm_delete.clear();
        let Some(old) = k.identities.iter().find(|i| i["id"] == id).cloned() else { return Some(None) };
        k.id_gen += 1;
        k.id_form = Some(IdForm { id: id.to_string(), f: ids::form_of(Some(&old), plain_only()), old: Some(old), error: String::new() });
        return Some(None);
    }
    if key == "server.ident.save" {
        let (owner, form, plain, generation) = {
            let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
            let plain = plain_only();
            let Some(x) = k.id_form.as_mut() else { return Some(None) };
            // a refused form is a failed save (the dialog's Save counts it), with its reason
            if let Some(e) = ids::validate(&x.f, x.old.as_ref().filter(|_| !x.id.is_empty())) {
                x.error = e.clone();
                return Some(Some(Box::new(move |_, _| Err(e))));
            }
            x.error.clear();
            k.id_busy = true;
            (k.owner.clone(), k.id_form.clone().unwrap(), plain, k.id_gen)
        };
        return Some(Some(Box::new(move |c: &Client, k: &Shared| {
            let r = if c.state_key() != owner { Err(ACCOUNT_CHANGED.to_string()) } else {
                match form.old.as_ref().filter(|_| !form.id.is_empty()) {
                    Some(old) => ids::update(c, &form.id, ids::update_patch(old, &form.f, plain)),
                    None if form.id.is_empty() => ids::create(c, &form.f).map(|_| ()),
                    None => Err("This address is no longer in the list; reload and try again.".into()),
                }
            };
            identity_done(&mut k.lock().unwrap_or_else(|e| e.into_inner()), &owner, generation, &r, true, None);
            r
        })));
    }
    if let Some(id) = key.strip_prefix("server.ident.delete:") {
        let id = id.to_string();
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        let list = ordered_identities(&k);
        let Some(pos) = list.iter().position(|i| i["id"] == id.as_str()) else { return Some(noop()) };
        if pos == 0 || !ids::may_delete(&list[pos]) { return Some(Some(Box::new(|_, _| Err("This identity cannot be deleted".into())))); }
        let ask = format!("ident:{id}");
        if k.confirm_delete != ask { k.confirm_delete = ask; return Some(noop()); }
        k.confirm_delete.clear();
        (k.id_busy, k.id_deleting) = (true, true);
        let (owner, generation) = (k.owner.clone(), k.id_gen);
        return Some(Some(Box::new(move |c: &Client, k: &Shared| {
            let r = if c.state_key() != owner { Err(ACCOUNT_CHANGED.to_string()) } else { ids::destroy(c, &id) };
            identity_done(&mut k.lock().unwrap_or_else(|e| e.into_inner()), &owner, generation, &r, false, Some(&id));
            r
        })));
    }
    if let Some(id) = key.strip_prefix("server.ident.primary:") {
        let id = id.to_string();
        let owner = {
            let k = cache.lock().unwrap_or_else(|e| e.into_inner());
            if !k.identities.iter().any(|i| i["id"] == id.as_str()) { return Some(noop()); }
            k.owner.clone()
        };
        return Some(Some(Box::new(move |c: &Client, _| {
            if c.state_key() != owner { return Err(ACCOUNT_CHANGED.into()); }
            // per account, as Bulwark keys it (JMAP identity ids are the account's own)
            let account = c.account_scope();
            crate::settings::update_pref(ids::KEY_PREFERRED, |v| ids::encode_preferred(v, &account, &id));
            // the default sender is offered for new mail (Bulwark drops its reply-only mark)
            crate::settings::update_pref(ids::KEY_REPLY_ONLY, |v| ids::set_reply_only(v, &account, &id, false));
            Ok(())
        })));
    }
    // ---- masked addresses ----
    if matches!(key, "server.masked.new" | "server.masked.cancel") {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.masked_state == 1 && !k.masked_busy && !k.masked_no_create {
            k.masked_create_open = key == "server.masked.new";
            if !k.masked_create_open { discard_masked_create(&mut k); }
        }
        return Some(None);
    }
    if let Some(id) = key.strip_prefix("server.masked.open:") {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        // its description's save is on its way: the address stays open for the answer
        if masked_desc_saving(&k) { return Some(None); }
        if k.masked_open == id { k.masked_open.clear(); } else {
            k.masked_desc = k.masked.iter().find(|m| m.id == id).and_then(|m| m.description.clone()).unwrap_or_default();
            k.masked_desc_base = k.masked_desc.clone();
            k.masked_open = id.to_string();
        }
        k.masked_notice.clear();
        return Some(noop());
    }
    if let Some(id) = key.strip_prefix("server.masked.copy:") {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        let Some(email) = k.masked.iter().find(|m| m.id == id).map(|m| m.email.clone()) else { return Some(noop()) };
        k.masked_notice = if crate::mail::copy_to_clipboard(&email) { "Address copied.".into() } else { "Could not copy. Select and copy the address above.".into() };
        return Some(noop());
    }
    if key == "server.masked.prev" || key == "server.masked.next" {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if masked_desc_saving(&k) { return Some(None); }
        let pages = k.masked.len().div_ceil(crate::masked::PAGE_SIZE).max(1);
        k.masked_page = if key.ends_with("prev") { k.masked_page.saturating_sub(1) } else { (k.masked_page + 1).min(pages - 1) };
        k.masked_open.clear();
        return Some(noop());
    }
    if key == "server.masked.refresh" {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.masked_busy { return Some(None); }
        k.masked_notice.clear();
        // the page reloads after every button
        return Some(noop());
    }
    if key == "server.masked.create" {
        let (desc, site, domain) = {
            let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
            if k.masked_no_create || k.masked_busy { return Some(None); }
            k.confirm_delete.clear();
            (k.masked_new_desc.clone(), k.masked_new_site.clone(), k.masked_domain.clone())
        };
        return Some(masked_job(cache, "create", move |c| crate::masked::create_in(c, &desc, &site, &domain).map(|_| ())));
    }
    // Save description of the open address (the unsaved question's Save, `unsaved_forms`)
    if key == MASKED_SAVE {
        let open = cache.lock().unwrap_or_else(|e| e.into_inner()).masked_open.clone();
        if open.is_empty() { return Some(None); }
        return identity_button(&format!("server.masked.savedesc:{open}"), cache);
    }
    // the New masked address form's Save in the unsaved question: that answer is the confirmation
    if key == MASKED_CREATE {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if !k.masked_create_open || k.masked_no_create || k.masked_busy { return Some(None); }
        k.confirm_delete = "masked:create".into();
        drop(k);
        return identity_button("server.masked.create", cache);
    }
    for (prefix, kind) in [("server.masked.savedesc:", "update"), ("server.masked.toggle:", "update"), ("server.masked.delete:", "destroy")] {
        let Some(id) = key.strip_prefix(prefix) else { continue };
        let id = id.to_string();
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        // only an address of the list just read (Bulwark ownedIds); a description typed for one
        // the list no longer holds (it could not be read again) is not saved anywhere
        let Some(m) = k.masked.iter().find(|m| m.id == id).cloned() else {
            if prefix != "server.masked.savedesc:" { return Some(noop()) }
            let notice = "The address list could not be read. Refresh it, then save the description again.";
            k.masked_notice = notice.into();
            return Some(Some(Box::new(move |_, _| Err(notice.into()))));
        };
        if kind == "update" && k.masked_no_update { return Some(None); }
        if prefix == "server.masked.delete:" {
            if k.masked_no_delete || k.masked_needs_refresh || k.masked_busy { return Some(None); }
            let ask = format!("masked:{id}");
            if k.confirm_delete != ask { k.confirm_delete = ask; return Some(noop()); }
            k.confirm_delete.clear();
            drop(k);
            return Some(masked_job(cache, "destroy", move |c| crate::masked::destroy(c, &id)));
        }
        let desc = (prefix == "server.masked.savedesc:").then(|| k.masked_desc.clone());
        if desc.as_deref().is_some_and(|d| d == m.description.as_deref().unwrap_or("")) { return Some(None); }
        let enabled = (prefix == "server.masked.toggle:").then_some(!m.enabled);
        drop(k);
        let described = desc.clone().map(|d| (id.clone(), d));
        return Some(masked_job_saving(cache, "update", described, move |c| crate::masked::update(c, &id, desc.as_deref(), enabled)));
    }
    None
}

/// A Settings delete that uses the shared dialog (Composing's template delete: the item named,
/// Cancel first and focused, a red Delete). Every server-kept item a page deletes is asked about
/// here: folders, calendars, address books, templates, filters, sender addresses, masked
/// addresses, app passwords, API keys and public keys. Locked rules, standard folders, default
/// collections, the primary address and what the session may not delete are not offered; check
/// again when the dialog is accepted.
pub fn delete_prompt(key: &str, cache: &Shared) -> Option<(String, &'static str)> {
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    let named = |noun: &str, name: &str| if name.trim().is_empty() { format!("Delete this {noun}?") } else { format!("Delete {noun} \u{201c}{name}\u{201d}?") };
    if let Some(what) = key.strip_prefix("server.sec.") {
        return crate::security::delete_prompt(&k.sec, what).map(|(noun, name, body)| (named(noun, &name), body));
    }
    let (kind, id) = key.split_once(".delete:")?;
    if id.is_empty() { return None; }
    if kind == "server.ident" {
        let list = ordered_identities(&k);
        let pos = list.iter().position(|i| i["id"] == id)?;
        if pos == 0 || !crate::identities::may_delete(&list[pos]) { return None; }
        // addresses can share an email: its name tells them apart (review S5)
        let email = list[pos]["email"].as_str().unwrap_or("");
        let name = list[pos]["name"].as_str().map(str::trim).filter(|n| !n.is_empty() && *n != email)
            .map_or_else(|| email.to_string(), |n| format!("{n} <{email}>"));
        return Some((named("address", &name), "You can no longer send from it. Messages you sent from it are kept."));
    }
    if kind == "server.masked" {
        if k.masked_no_delete || k.masked_needs_refresh || k.masked_busy { return None; }
        let m = k.masked.iter().find(|m| m.id == id)?;
        return Some((named("masked address", &m.email), "This cannot be undone. Mail sent to this address will no longer be delivered."));
    }
    let (items, noun, body, eligible): (&[Value], _, _, fn(&Value) -> bool) = match kind {
        "server.folder" => (&k.mailboxes, "folder", "The server may refuse to delete a folder that is in use.", |m| m["role"].as_str().unwrap_or("").is_empty()),
        "server.cal" => (&k.calendars, "calendar", "This also deletes all events in the calendar.", |v| v["isDefault"] != true),
        "server.book" => (&k.books, "address book", "This also deletes all contacts in the address book.", |v| v["isDefault"] != true),
        "server.tpl" => (&k.templates, "template", "Existing messages are kept.", |_| true),
        "server.rule" if k.rule_lock_reason().is_none() => (&k.rules, "filter", "The filter will stop acting on incoming mail.", |_| true),
        _ => return None,
    };
    let item = items.iter().find(|v| v["id"] == id && eligible(v))?;
    Some((named(noun, item["name"].as_str().unwrap_or("")), body))
}

/// The write for a shared Settings dialog, created only after the user confirms: the dialog's
/// Delete is the confirmation, so no second press is asked for.
pub fn confirmed_delete(key: &str, cache: &Shared) -> Option<crate::security::Job> {
    delete_prompt(key, cache)?;
    if let Some(what) = key.strip_prefix("server.sec.") {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        return crate::security::confirmed_button(&mut k.sec, what);
    }
    // the sender and masked address deletes take a first press as their question (`identity_button`)
    for (prefix, ask) in [("server.ident.delete:", "ident:"), ("server.masked.delete:", "masked:")] {
        if let Some(id) = key.strip_prefix(prefix) {
            cache.lock().unwrap_or_else(|e| e.into_inner()).confirm_delete = format!("{ask}{id}");
        }
    }
    button_impl(key, cache, true)
}

pub fn rule_delete_state(key: &str, k: &Cache) -> Option<String> {
    let id = key.strip_prefix("server.rule.delete:")?;
    if k.rule_lock_reason().is_some() { return None; }
    Some(k.rule_editor.as_ref().filter(|e| e.id() == Some(id))
        .map(|e| &e.state).unwrap_or(&k.filter_state).clone())
}

pub fn confirmed_rule_delete(key: &str, cache: &Shared, state: String) -> Option<crate::security::Job> {
    let id = key.strip_prefix("server.rule.delete:")?.to_string();
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    if k.rule_lock_reason().is_some() || !k.filters_loaded { return None; }
    let base = k.rules.iter().find(|r| r["id"] == id)?.clone();
    Some(Box::new(move |c, cache| {
        update_rules(c, cache, &state, &base, |rules| rules.iter().filter(|r| r["id"] != id).cloned().collect())?;
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.rule_editor.as_ref().is_some_and(|e| e.id() == Some(&id)) { k.rule_editor = None; }
        Ok(())
    }))
}

/// Button actions on server pages; a returned job reloads the page after the write.
pub fn button(key: &str, cache: &Shared) -> Option<crate::security::Job> {
    button_impl(key, cache, false)
}

fn button_impl(key: &str, cache: &Shared, confirmed: bool) -> Option<crate::security::Job> {
    if key == "server.vacation.useTemplate" {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if !vac_current(&k) { return None; }
        let v = k.vacation.as_ref()?;
        let (subject, body) = crate::vacation::message_template(k.vac_template, v)?;
        let (text, html) = crate::vacation::parts_from_text(&body);
        k.vac_message = Some(json!({"subject": subject, "textBody": text, "htmlBody": html}));
        return None;
    }
    if key == "server.vacation.discardMessage" {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        (k.vac_message, k.vac_message_switch) = (None, None);
        return None;
    }
    if matches!(key, "server.vacation.saveMessage" | "server.vacation.saveAndSwitch") {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        let enabled = if key == "server.vacation.saveAndSwitch" { Some(k.vac_message_switch?) } else { None };
        if let Err(err) = save_vacation_message(&mut k, enabled) {
            return Some(Box::new(move |_, _| Err(err)));
        }
        return Some(Box::new(vacation_run));
    }
    if key == "server.vacation.retry" {
        // the filters part is written again (with whatever else waits)
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if vacation_draft_dirty(&k) { return Some(Box::new(|_, _| Err(VACATION_DRAFT_FIRST.into()))); }
        if vac_current(&k) { k.vac_sync_dirty = true; }
        return Some(Box::new(|c: &Client, k: &Shared| vacation_run(c, k)));
    }
    if key == "server.vacation.forwardDiscard" {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if vac_current(&k) && k.fwd_typed && (!k.vac_forward_dirty || k.fwd_waits) {
            // After a failed write, read the server's address without dropping the message draft.
            if k.fwd_waits {
                return Some(Box::new(discard_failed_forwarding));
            }
            k.fwd_to = k.vac_filters.as_ref().and_then(|f| f.forward.as_ref()).and_then(|f| f["to"].as_str()).unwrap_or("").into();
            k.fwd_typed = false;
        }
        return None;
    }
    if key == "server.vacation.forwardSave" {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if vacation_draft_dirty(&k) { return Some(Box::new(|_, _| Err(VACATION_DRAFT_FIRST.into()))); }
        let edit = apply_edit("forwardSave", &Value::Null, &mut k);
        return match edit {
            // what else is waiting still goes out
            Edit::Refuse(m) => Some(Box::new(move |c: &Client, k: &Shared| refused(c, k, m))),
            Edit::Save => Some(Box::new(|c: &Client, k: &Shared| vacation_run(c, k))),
            Edit::Local => None,
        };
    }
    if let Some(job) = identity_button(key, cache) { return job; }
    if let Some(what) = key.strip_prefix("server.sec.") {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if crate::security::disclosure(&mut k.sec, what) { return None; }
        let job = crate::security::button(&mut k.sec, what);
        return if k.sec.confirm.is_empty() { job } else { None };
    }
    if key == "server.folder.create" {
        let name = cache.lock().unwrap_or_else(|e| e.into_inner()).new_folder.trim().to_string();
        if name.is_empty() { return None; }
        return Some(Box::new(move |c: &Client, k: &Shared| { c.create_mailbox(&name, None)?; k.lock().unwrap_or_else(|e| e.into_inner()).new_folder.clear(); Ok(()) }));
    }
    if let Some(id) = key.strip_prefix("server.folder.delete:") {
        if !confirmed { return None; }
        let id = id.to_string();
        return Some(Box::new(move |c: &Client, _| c.delete_mailbox(&id)));
    }
    if key == "server.cal.create" || key == "server.book.create" {
        let book = key == "server.book.create";
        let name = { let k = cache.lock().unwrap_or_else(|e| e.into_inner()); if book { k.new_book.trim().to_string() } else { k.new_cal.trim().to_string() } };
        if name.is_empty() { return None; }
        return Some(Box::new(move |c: &Client, k: &Shared| {
            let n = if book { k.lock().unwrap_or_else(|e| e.into_inner()).books.len() } else { k.lock().unwrap_or_else(|e| e.into_inner()).calendars.len() };
            let obj = if book { json!({"name": name}) } else { calendar_create(&name, CAL_COLORS[n % CAL_COLORS.len()].0) };
            collection_set(c, book, json!({"create": {"n": obj}}))?;
            let mut g = k.lock().unwrap_or_else(|e| e.into_inner());
            if book { g.new_book.clear() } else { g.new_cal.clear() }
            Ok(())
        }));
    }
    if let Some(rest) = key.strip_prefix("server.cal.").or(key.strip_prefix("server.book.")) {
        let book = key.starts_with("server.book.");
        let (what, id) = rest.split_once(':')?;
        let id = id.to_string();
        match what {
            "default" => return Some(Box::new(move |c: &Client, _| default_collection(c, book, &id))),
            "delete" => {
                if !confirmed { return None; }
                let args = if book { json!({"destroy": [id], "onDestroyRemoveContents": true}) } else { json!({"destroy": [id], "onDestroyRemoveEvents": true}) };
                return Some(Box::new(move |c: &Client, _| collection_set(c, book, args)));
            }
            _ => {}
        }
    }
    if let Some(field) = key.strip_prefix("server.rule.") {
        let tags = if field == "new" || field.starts_with("edit:") { crate::tags::defs() } else { vec![] };
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        return crate::rule_settings::press(&mut k, field, tags);
    }
    // the New template form opens on this page only (nothing goes to the server)
    if key == "server.tpl.new" {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if !k.tpl_open { k.tpl_session += 1; }
        k.tpl_open = true;
        return None;
    }
    if key == "server.tpl.cancel" {
        clear_tpl_form(&mut cache.lock().unwrap_or_else(|e| e.into_inner()));
        return None;
    }
    // a saved template opens in its editor on this page only (nothing goes to the server); what
    // is typed in another is asked about first (`form_replaced_by`)
    if let Some(id) = key.strip_prefix("server.tpl.edit:") {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.tpl_edit == id { return None; }
        if let Some(t) = k.templates.iter().find(|t| t["id"] == id).cloned() {
            k.tpl_edit = id.to_string();
            k.tpl_gen += 1;
            k.tpl_session += 1;
            set_tpl_form(&mut k, &crate::templates::fields_of(&t));
            k.tpl_error.clear();
            k.tpl_old = Some(t);
        }
        return None;
    }
    if key == "server.tpl.create" {
        let (old, f, generation, session) = {
            let k = cache.lock().unwrap_or_else(|e| e.into_inner());
            // one save at a time: a second press (or Ctrl+S) while it is on its way would
            // create the template twice
            if k.tpl_saving.is_some() { return None; }
            if !k.tpl_edit.is_empty() && k.tpl_old.is_none() {
                let session = k.tpl_session;
                return Some(Box::new(move |_, k: &Shared| {
                    let e = "This template is no longer in the list; reload and try again.".to_string();
                    // said on the editor it was pressed in; another one open meanwhile keeps its
                    // own line (the window's status says it)
                    let mut k = k.lock().unwrap_or_else(|e| e.into_inner());
                    if k.tpl_session == session { k.tpl_error = e.clone(); }
                    Err(e)
                }));
            }
            (k.tpl_old.clone().filter(|_| !k.tpl_edit.is_empty()), form_fields(&k), k.tpl_gen, k.tpl_session)
        };
        cache.lock().unwrap_or_else(|e| e.into_inner()).tpl_saving = Some(generation);
        let saving = TemplateSave { cache: cache.clone(), generation };
        return Some(Box::new(move |c: &Client, k: &Shared| {
            // the save is over when the job ends (or is dropped without running: `TemplateSave`)
            let _saving = saving;
            let res = crate::templates::save(c, old.as_ref(), &f);
            let mut k = k.lock().unwrap_or_else(|e| e.into_inner());
            if k.tpl_saving == Some(generation) { k.tpl_saving = None; }
            let same_editor = k.tpl_session == session;
            match res {
                // the editor is now the template as stored. A new one becomes that template, so
                // its next Save updates it rather than creating a second; an edited one checks
                // its next Save against this save, not against the copy it was opened with.
                // Whether it closes (as a filter's does) is the window's to decide once the page
                // is read again, against the editor as it is then (`settle_template_save`):
                // typing between this answer and that read, a field still being typed in and
                // the body's own editor keep it open (closing it here dropped them). Changed
                // while it was saved (`template_typed`): it stays open, nothing to decide.
                Ok(saved) if same_editor && match &old {
                    None => k.tpl_open && k.tpl_edit.is_empty(),
                    Some(_) => saved["id"].as_str().is_some_and(|id| k.tpl_edit == id),
                } => {
                    k.tpl_edit = saved["id"].as_str().unwrap_or_default().to_string();
                    k.tpl_old = Some(saved.clone());
                    k.tpl_error.clear();
                    // the form is the template as stored (a name or category trimmed, an HTML
                    // body cleaned), so it compares as saved and the editor can close: only when
                    // nothing was typed since the save left (`tpl_gen`), which stays as typed
                    if k.tpl_gen == generation { set_tpl_form(&mut k, &crate::templates::fields_of(&saved)); }
                    match k.templates.iter_mut().find(|t| t["id"] == saved["id"]) {
                        Some(t) => *t = saved,
                        None => k.templates.push(saved),
                    }
                    k.tpl_close_due = (k.tpl_gen == generation).then_some((session, generation));
                    Ok(())
                }
                // another editor is open meanwhile (this one closed, another template or a new
                // one opened): it stays as it is
                Ok(_) => Ok(()),
                // the failure is said on its own editor; another one open meanwhile keeps its
                // own line, and the window's status says it (`JobWords::SAVE`: Not saved: …)
                Err(e) => {
                    if same_editor { k.tpl_error = e.clone(); }
                    Err(e)
                }
            }
        }));
    }
    if let Some(id) = key.strip_prefix("server.tpl.delete:") {
        if !confirmed { return None; }
        let id = id.to_string();
        return Some(Box::new(move |c: &Client, k: &Shared| {
            crate::templates::delete(c, &id)?;
            // the form was editing the template just deleted
            let mut k = k.lock().unwrap_or_else(|e| e.into_inner());
            if k.tpl_edit == id { clear_tpl_form(&mut k); }
            Ok(())
        }));
    }
    if let Some(id) = key.strip_prefix("server.restore:") {
        let id = id.to_string();
        return Some(Box::new(move |c: &Client, k: &Shared| {
            let acc = c.account.clone();
            let r = c.request_using(&ARCHIVE_USING, json!([["x:ArchivedItem/set", {"accountId": acc, "update": { id.clone(): {"status": "requestRestore"} }}, "r"]]))?;
            if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
            if let Some(e) = r[0][1]["notUpdated"].get(&id) { return Err(crate::jmap::set_error(e)); }
            let mut g = k.lock().unwrap_or_else(|e| e.into_inner());
            g.archived.retain(|x| x["id"] != id.as_str());
            Ok(())
        }));
    }
    if key == "server.recover.more" {
        return Some(Box::new(|c: &Client, k: &Shared| {
            let (pos, owner) = { let g = k.lock().unwrap_or_else(|e| e.into_inner()); (g.archived_pos, g.account.clone()) };
            let page = fetch_archived(c, pos)?;
            let mut g = k.lock().unwrap_or_else(|e| e.into_inner());
            if g.account == owner { absorb_archived(&mut g, page); }
            Ok(())
        }));
    }
    None
}

type EditJob = Box<dyn FnOnce(&Client) -> Result<(), String> + Send>;

pub(crate) const VACATION_DRAFT_FIRST: &str = "Save or discard your message edits first.";

/// The reply was switched on or off while the message was typed, and waits for the message's
/// Save ("Save message and turn on/off").
pub(crate) fn vac_switch_pending(k: &Cache) -> bool {
    k.vac_message_switch.zip(k.vacation.as_ref()).is_some_and(|(on, v)| on != (v["isEnabled"] == true))
}

pub(crate) fn vacation_draft_dirty(k: &Cache) -> bool {
    k.vac_message.as_ref().zip(k.vacation.as_ref()).is_some_and(|(draft, saved)| {
        ["subject", "textBody", "htmlBody"].iter().any(|&field| draft[field].as_str().unwrap_or("") != saved[field].as_str().unwrap_or(""))
    })
}

/// What a Settings press's server job says while it runs, when it went through and when it
/// failed (Phase 3, M15: progress words name the real action, as Filters' "Script saved and
/// active." does). A press that only changes what the page shows says nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobWords { pub running: &'static str, pub done: &'static str, pub failed: &'static str }

impl JobWords {
    pub const SAVE: JobWords = JobWords { running: "Saving\u{2026}", done: "Saved.", failed: "Not saved" };
    /// A delete the shared dialog asked about.
    pub const DELETE: JobWords = JobWords { running: "Deleting\u{2026}", done: "Deleted.", failed: "Not deleted" };

    pub fn of(key: &str) -> JobWords {
        if key.starts_with("server.restore:") {
            JobWords { running: "Requesting the restore\u{2026}", done: "Restore requested.", failed: "Not restored" }
        } else if key == "server.recover.more" {
            JobWords { running: "Loading more\u{2026}", done: "", failed: "Could not load more" }
        } else if key.starts_with("server.masked.copy:") || key.starts_with("server.masked.open:")
            || matches!(key, "server.masked.prev" | "server.masked.next" | "server.masked.refresh" | "server.masked.new" | "server.masked.cancel") {
            // the page says what happened (Address copied.) or only shows another part
            JobWords { running: "", done: "", failed: "Not done" }
        } else if matches!(key, "server.sec.totp.copy" | "server.sec.secret.copy") || key.starts_with("server.sec.mailapp.copy:") {
            // a copy says on the page what it copied (Copied., Link copied.)
            JobWords { running: "", done: "", failed: "Not copied" }
        } else {
            JobWords::SAVE
        }
    }
}

/// The Save Ctrl+S presses on server page `page` (Phase 3, M05; review B2): the Save of the
/// form the keyboard is in (`focused`: the key of the focused row, a field or a button of the
/// form), typed into or not; with the keyboard outside every form, the one form open on the
/// page, if only one is. A form the keyboard is in whose Save cannot run now (an address on its
/// way, a closed form) presses nothing: another form is never saved in its place.
pub fn open_form_save(cache: &Shared, page: &str, focused: Option<&str>) -> Option<&'static str> {
    if let Some(form) = focused.and_then(form_of_row) {
        return form_save_now(&cache.lock().unwrap_or_else(|e| e.into_inner()), form);
    }
    let forms = open_forms(cache, page);
    match forms.as_slice() { [only] => Some(*only), _ => None }
}

/// The commit row of the form row `key` belongs to, as the page shows the form now (two-step
/// sign-in being managed ends with Turn off); `None` for a row of no form. Escape presses that
/// commit's footer Cancel.
pub fn form_commit(cache: &Shared, key: &str) -> Option<&'static str> {
    let form = form_of_row(key)?;
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    Some(if form == "server.sec.totp.confirm" && k.sec.totp.is_none() { "server.sec.totp.disable" } else { form })
}

/// The form of a server page's row `key` (one of its fields or buttons), named by its Save.
fn form_of_row(key: &str) -> Option<&'static str> {
    let field = |prefix: &str, buttons: &[&str]| key.strip_prefix(prefix).is_some_and(|rest| !buttons.contains(&rest));
    Some(match key {
        _ if field("server.sec.app.", &["new"]) => "server.sec.app.create",
        _ if field("server.sec.key.", &["new"]) => "server.sec.key.create",
        "server.masked.newsite" | "server.masked.newdesc" | "server.masked.newdomain" | "server.masked.create" | "server.masked.cancel" => "server.masked.create",
        "server.masked.desc" => MASKED_SAVE,
        _ if key.starts_with("server.masked.savedesc:") => MASKED_SAVE,
        _ if field("server.ident.f.", &[]) || matches!(key, "server.ident.save" | "server.ident.cancel") => "server.ident.save",
        _ if field("server.tpl.", &["new"]) && !key.starts_with("server.tpl.edit:") && !key.starts_with("server.tpl.delete:") => "server.tpl.create",
        _ if field("server.sec.pw.", &["open"]) => "server.sec.pw.change",
        "server.sec.totp.pw" | "server.sec.totp.code" | "server.sec.totp.copy" | "server.sec.totp.confirm" | "server.sec.totp.disable" | "server.sec.totp.cancel" => "server.sec.totp.confirm",
        "server.sec.pk.desc" | "server.sec.pk.key" | "server.sec.pk.add" => "server.sec.pk.add",
        // encryption at rest: its Turn on… asks first (the window's careful question)
        "server.sec.enc.append" | "server.sec.enc.spam" | "server.sec.enc.enable" | "server.sec.enc.cancel" => "server.sec.enc.enable",
        "server.sec.client.id" | "server.sec.client.secret" | "server.sec.client.remove-secret" | "server.sec.client.save" => "server.sec.client.save",
        // the template picker's commit is its Use template
        "server.vacation.template" | "server.vacation.useTemplate" => "server.vacation.useTemplate",
        // the message and the reply's switch are saved together only by their own button
        "server.vacation.saveAndSwitch" => "server.vacation.saveAndSwitch",
        "server.vacation.subject" | "server.vacation.textBody" | "server.vacation.htmlBody"
            | "server.vacation.discardMessage" | "server.vacation.saveMessage" => "server.vacation.saveMessage",
        "server.vacation.forwardTo" | "server.vacation.forwardSave" | "server.vacation.forwardDiscard" => "server.vacation.forwardSave",
        _ => return None,
    })
}

/// Form `form`'s Save as it is now: `None` while the form is closed or its save cannot run.
fn form_save_now(k: &Cache, form: &'static str) -> Option<&'static str> {
    match form {
        _ if form.starts_with("server.sec.") => crate::security::form_save(&k.sec, form),
        "server.masked.create" => (k.masked_create_open && !k.masked_busy && !k.masked_no_create).then_some(form),
        MASKED_SAVE => (!k.masked_open.is_empty()).then_some(form),
        "server.ident.save" => (k.id_form.is_some() && !k.id_busy).then_some(form),
        // one save at a time (`button`)
        "server.tpl.create" => ((k.tpl_open || !k.tpl_edit.is_empty()) && k.tpl_saving.is_none()).then_some(form),
        // the message's own Save: the reply's switch waits for its own button (an explicit choice)
        "server.vacation.saveMessage" => vac_current(k).then_some(form),
        "server.vacation.saveAndSwitch" => (vac_current(k) && vac_switch_pending(k)).then_some(form),
        "server.vacation.useTemplate" => (vac_current(k) && !k.demo).then_some(form),
        "server.vacation.forwardSave" => vac_current(k).then_some(form),
        _ => Some(form),
    }
}

/// The forms open (or typed into) on server page `page`, each by its Save.
fn open_forms(cache: &Shared, page: &str) -> Vec<&'static str> {
    use crate::settings::page::{ACCOUNT, COMPOSING, SECURITY};
    let mut out: Vec<&'static str> = unsaved_forms(cache).into_iter().filter(|f| f.page == page).map(|f| f.save).collect();
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    let open: Vec<(bool, &'static str)> = match page {
        ACCOUNT => vec![(k.id_form.is_some() && !k.id_busy, "server.ident.save")],
        COMPOSING => vec![(k.tpl_open || !k.tpl_edit.is_empty(), "server.tpl.create")],
        SECURITY => std::iter::once((k.masked_create_open, "server.masked.create"))
            .chain(crate::security::open_forms(&k.sec).into_iter().map(|f| (true, f))).collect(),
        _ => vec![],
    };
    for (is_open, save) in open {
        // the question's Save of the new masked address is the form's own Create
        let known = out.iter().any(|&f| f == save || (save == "server.masked.create" && f == MASKED_CREATE));
        if is_open && !known { out.push(save); }
    }
    out.iter_mut().for_each(|f| if *f == MASKED_CREATE { *f = "server.masked.create"; });
    // Ctrl+S outside the message saves the message alone: the reply's switch goes with it only
    // by its own button (the leave question's Save still sends both)
    out.iter_mut().for_each(|f| if *f == "server.vacation.saveAndSwitch" { *f = "server.vacation.saveMessage"; });
    out.into_iter().filter_map(|f| form_save_now(&k, f)).collect()
}

/// Typing in the template editor that has not reached the form yet (the page holds it while
/// the caret is in the field): a save on its way leaves the editor open, as for typing it has.
pub fn template_typed(cache: &Shared) {
    cache.lock().unwrap_or_else(|e| e.into_inner()).tpl_gen += 1;
}

/// A template's save went through and the page was read again (on the window's thread, after
/// the save's job and its read): the editor closes, as a filter's does, only when it is still
/// the one saved, nothing reached its form since, and `editing` is false (the page holds typing
/// in one of its fields, or the body's own editor is open, its typing in that editor alone).
/// Otherwise it stays open as the template stored, its typing kept. Answers whether it closed.
pub fn settle_template_save(cache: &Shared, editing: bool) -> bool {
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    let Some((session, generation)) = k.tpl_close_due.take() else { return false };
    if editing || k.tpl_session != session || k.tpl_gen != generation || tpl_dirty(&k) { return false; }
    clear_tpl_form(&mut k);
    true
}

/// A template's save on its way (`tpl_saving`), over when its job ends or is dropped without
/// running (the demo, an account change): the form's Save works again.
struct TemplateSave { cache: Shared, generation: u64 }

impl Drop for TemplateSave {
    fn drop(&mut self) {
        let mut k = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if k.tpl_saving == Some(self.generation) { k.tpl_saving = None; }
    }
}

/// A template's save is on its way: another press of its Save sends nothing.
pub fn template_saving(cache: &Shared) -> bool { cache.lock().unwrap_or_else(|e| e.into_inner()).tpl_saving.is_some() }

/// A section of a server page typed into and not sent: its page, the key of its own Save
/// button, and how a note names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsavedForm { pub page: &'static str, pub save: &'static str, pub label: &'static str }

/// What the server pages hold that their own Save has not sent yet: the out-of-office message
/// (subject and text), a reply change not written, a typed forwarding address, the address
/// form, the email template form, and a masked address's description or a new one. Only what
/// the cache holds for the account shown; a form whose save is on its way is not counted. The
/// password change, two-step sign-in, turning on encryption and a typed New app password or New
/// API key are never here: no generic Save may commit them ([`discard_only_unsaved`]).
pub fn unsaved_forms(cache: &Shared) -> Vec<UnsavedForm> {
    let k = cache.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = vec![];
    if k.sec.own_client_dirty() {
        out.push(UnsavedForm { page: crate::settings::page::SECURITY, save: "server.sec.client.save", label: "Your own sign-in client" });
    }
    if vac_current(&k) && vacation_draft_dirty(&k) {
        // the reply switched while the message was typed: its Save confirms both, as on the page
        // (the leave question's list then names the turn on or off its Save sends too)
        let (save, label) = match k.vac_message_switch.filter(|_| vac_switch_pending(&k)) {
            Some(true) => ("server.vacation.saveAndSwitch", "Out-of-office message and turning the reply on"),
            Some(false) => ("server.vacation.saveAndSwitch", "Out-of-office message and turning the reply off"),
            None => ("server.vacation.saveMessage", "Out-of-office message"),
        };
        out.push(UnsavedForm { page: crate::settings::page::VACATION, save, label });
    } else if vac_current(&k) && k.vac_reply_dirty && k.vac_reply_waits {
        // a reply change not written (refused, or its write failed): written again with the rest
        out.push(UnsavedForm { page: crate::settings::page::VACATION, save: "server.vacation.retry", label: "Automatic reply" });
    }
    if fwd_unsaved(&k) {
        out.push(UnsavedForm { page: crate::settings::page::VACATION, save: "server.vacation.forwardSave", label: "Forward to" });
    }
    if k.rule_lock_reason().is_none() && k.rule_editor.as_ref().is_some_and(|e| e.dirty()) {
        out.push(UnsavedForm { page: crate::settings::page::FILTERS, save: "server.rule.save", label: "Filter" });
    }
    if !k.id_busy && form_dirty(&k) {
        out.push(UnsavedForm { page: crate::settings::page::ACCOUNT, save: "server.ident.save", label: "Address" });
    }
    if tpl_unsaved(&k) {
        out.push(UnsavedForm { page: crate::settings::page::COMPOSING, save: "server.tpl.create", label: "Email template" });
    }
    if masked_desc_unsaved(&k) {
        out.push(UnsavedForm { page: crate::settings::page::SECURITY, save: MASKED_SAVE, label: "Masked address description" });
    }
    if masked_create_unsaved(&k) {
        out.push(UnsavedForm { page: crate::settings::page::SECURITY, save: MASKED_CREATE, label: "New masked address" });
    }
    out
}

/// Whether a server page holds typing its Save has not sent ([`unsaved_forms`]).
pub fn unsaved(cache: &Shared) -> bool { !unsaved_forms(cache).is_empty() }

/// The asked Discard of one form closing (its Save `save`, as [`unsaved_forms`] names it): a
/// filter, a template or an address closes without its typing. A form being saved is left to its answer.
pub fn discard_form(cache: &Shared, save: &str) {
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    match save {
        "server.rule.save" => crate::rule_settings::discard(&mut k),
        "server.tpl.create" if tpl_unsaved(&k) => clear_tpl_form(&mut k),
        "server.ident.save" if !k.id_busy => {
            k.id_form = None;
            k.id_gen += 1;
            if k.confirm_delete.starts_with("ident") { k.confirm_delete.clear(); }
        }
        MASKED_SAVE => discard_masked_desc(&mut k),
        MASKED_CREATE => discard_masked_create(&mut k),
        _ => if let Some((kind, _, _)) = CREDENTIAL_FORMS.into_iter().find(|(_, _, create)| *create == save) {
            crate::security::discard_credential(&mut k.sec, kind);
        },
    }
}

/// Drops what [`unsaved_forms`] reports, and a typed New app password or New API key (the asked
/// Discard, or an account change). A form being saved is left to its answer.
pub fn discard_unsaved(cache: &Shared) {
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    k.sec.discard_own_client();
    (k.vac_message, k.vac_message_switch) = (None, None);
    if k.rule_editor.as_ref().is_some_and(|e| e.dirty()) { k.rule_editor = None; }
    // a reply change not written: the page reads what the server has again
    if vac_current(&k) && k.vac_reply_dirty { clear_vacation(&mut k); }
    if !k.id_busy && form_dirty(&k) {
        k.id_form = None;
        k.id_gen += 1;
        if k.confirm_delete.starts_with("ident") { k.confirm_delete.clear(); }
    }
    // a typed address: the field shows the stored one again; one whose write failed: the page
    // reads what the server has again, as for the reply
    if fwd_unsaved(&k) {
        if k.fwd_waits { clear_vacation(&mut k); } else {
            k.fwd_to = k.vac_filters.as_ref().and_then(|f| f.forward.as_ref()).and_then(|x| x["to"].as_str()).unwrap_or("").to_string();
            k.fwd_typed = false;
        }
    }
    if tpl_unsaved(&k) {
        clear_tpl_form(&mut k);
    }
    discard_masked_desc(&mut k);
    discard_masked_create(&mut k);
    for (kind, _, _) in CREDENTIAL_FORMS {
        if crate::security::credential_changed(&k.sec, kind) { crate::security::discard_credential(&mut k.sec, kind); }
    }
}

fn edit_vacation_message(k: &mut Cache, field: &str, text: &str) {
    if !vac_current(k) { return; }
    let Some(v) = k.vacation.as_ref() else { return };
    let msg = k.vac_message.get_or_insert_with(|| json!({
        "subject": v["subject"], "textBody": v["textBody"], "htmlBody": v["htmlBody"],
    }));
    if msg[field].as_str().unwrap_or("") == text { return; }
    msg[field] = json!(text);
    match field {
        "textBody" => {
            let (_, html) = crate::vacation::parts_from_text(text);
            msg["htmlBody"] = json!(html);
        }
        "htmlBody" if text.trim().is_empty() => msg["htmlBody"] = Value::Null,
        "htmlBody" => {
            let (plain, html) = crate::vacation::parts_from_html(text);
            msg["textBody"] = json!(plain);
            msg["htmlBody"] = json!(html);
        }
        _ => {}
    }
    if !vacation_draft_dirty(k) { (k.vac_message, k.vac_message_switch) = (None, None); }
}

fn save_vacation_message(k: &mut Cache, enabled: Option<bool>) -> Result<(), String> {
    if !vac_current(k) { return Err("The reply is still loading.".into()); }
    let Some(msg) = k.vac_message.as_ref() else { return Err("There is no unsaved message.".into()); };
    let v = k.vacation.as_mut().ok_or("The reply is still loading.")?;
    let (text, html) = body_parts(msg, 0);
    let on = enabled.unwrap_or(v["isEnabled"] == true);
    crate::vacation::check_message(on, msg["subject"].as_str().unwrap_or(""), &text, html.as_deref())?;
    if enabled.is_some() { v["isEnabled"] = json!(on); }
    for field in ["subject", "textBody", "htmlBody"] { v[field] = msg[field].clone(); }
    k.vac_src = 0;
    k.vac_reply_dirty = true;
    (k.vac_message, k.vac_message_switch) = (None, None);
    Ok(())
}

/// The saved reply state used for filter updates.
fn reply_of(v: &Value, on: bool) -> crate::vacation::Reply {
    crate::vacation::Reply { is_enabled: on, from: v["fromDate"].as_str().map(String::from), to: v["toDate"].as_str().map(String::from) }
}

/// A forwarding address that can be saved: a valid address whose domain has a dot.
pub fn forward_usable(to: &str) -> bool {
    crate::sieve::valid_forward(&json!({"enabled": true, "to": to, "keepCopy": false})) && to.rsplit_once('@').is_some_and(|(_, d)| d.contains('.'))
}

/// What the stored message parts are: `(textBody, htmlBody)` as a save sends them. `src` is what
/// was typed last (1 the plain text, 2 the HTML, 0 neither).
fn body_parts(cur: &Value, src: u8) -> (String, Option<String>) {
    use crate::vacation as vac;
    let (text, html) = (cur["textBody"].as_str().unwrap_or(""), cur["htmlBody"].as_str().filter(|h| !h.trim().is_empty()));
    match src {
        1 => vac::parts_from_text(text),
        2 => match html { Some(h) => { let (t, h) = vac::parts_from_html(h); (t, h) } None => (text.to_string(), None) },
        _ => (text.to_string(), html.map(String::from)),
    }
}

/// Reconcile a failed forwarding write by rereading the server. If the read fails too,
/// keep the address editable and continue to count it as unsaved.
fn discard_failed_forwarding(c: &Client, cache: &Shared) -> Result<(), String> {
    let key = c.state_key();
    let (epoch, dirty, address, enabled, keep, filters) = {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if !vac_current(&k) || k.vac_account != key { return Err(OTHER_ACCOUNT.into()); }
        if !k.fwd_waits { return Ok(()); }
        let state = (k.vac_epoch, k.vac_forward_dirty, k.fwd_to.clone(), k.fwd_enabled, k.fwd_keep, k.vac_filters.clone());
        (k.vac_forward_dirty, k.fwd_waits, k.fwd_typed) = (false, false, false);
        state
    };
    load("vacation", c, cache);
    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
    if !same_vacation(&k, &key, epoch) { return Err(OTHER_ACCOUNT.into()); }
    if k.error.is_empty() && k.vac_filters.is_some() { return Ok(()); }
    k.vac_forward_dirty |= dirty;
    k.fwd_waits = true;
    if !k.fwd_typed { (k.fwd_to, k.fwd_typed) = (address, true); }
    if k.vac_filters.is_none() { (k.vac_filters, k.fwd_enabled, k.fwd_keep) = (filters, enabled, keep); }
    Err(if k.error.is_empty() { "Could not read forwarding from the server.".into() } else { k.error.clone() })
}

/// The result of an edit on the page.
#[derive(Debug, PartialEq)]
pub enum Edit {
    /// Kept in the cache only (typing that is not complete, or waiting for a Save).
    Local,
    /// Nothing is stored and the page goes back to what the server has.
    Refuse(String),
    /// The cache changed: write it.
    Save,
}

/// Apply one edit of the out-of-office page to the cache. Nothing here talks to the server: the
/// cache holds everything typed, and one write sends all of it (see [`take_run_plan`]).
pub fn apply_edit(field: &str, value: &Value, k: &mut Cache) -> Edit { apply_edit_in(field, value, k, crate::vacation::user_tz()) }

/// [`apply_edit`] with the dates read in `tz`.
fn apply_edit_in(field: &str, value: &Value, k: &mut Cache, tz: crate::zone::Tz) -> Edit {
    use crate::vacation as vac;
    // not loaded, or another account's: nothing to edit
    if !vac_current(k) { return Edit::Local; }
    let Some(mut cur) = k.vacation.clone() else { return Edit::Local };
    let shown_on = cur["isEnabled"] == true;
    let text = value.as_str().unwrap_or("").to_string();
    let mut src = k.vac_src;
    match field {
        "isEnabled" => {
            let on = value.as_bool().unwrap_or(false);
            let (t, h) = body_parts(&cur, src);
            if let Err(e) = vac::check_message(on, cur["subject"].as_str().unwrap_or(""), &t, h.as_deref()) { return Edit::Refuse(e); }
            cur["isEnabled"] = json!(on);
        }
        "subject" => {
            if let Err(e) = vac::check_message(false, &text, "", None) { return Edit::Refuse(e); }
            cur["subject"] = json!(text);
        }
        "textBody" => {
            let (t, h) = vac::parts_from_text(&text);
            if let Err(e) = vac::check_message(shown_on, "", &t, h.as_deref()) { return Edit::Refuse(e); }
            cur["textBody"] = json!(text);
            cur["htmlBody"] = json!(h);
            src = 1;
        }
        "htmlBody" => {
            if text.trim().is_empty() {
                // the plain text alone is the message now: no HTML made from it again
                cur["htmlBody"] = Value::Null;
                src = 0;
            } else {
                let (t, h) = vac::parts_from_html(&text);
                if let Err(e) = vac::check_message(shown_on, "", &t, h.as_deref()) { return Edit::Refuse(e); }
                cur["textBody"] = json!(t);
                cur["htmlBody"] = json!(text);
                src = 2;
            }
        }
        "fromDate" | "toDate" => {
            let other_typed = if field == "fromDate" { k.vac_to_pending } else { k.vac_from_pending };
            if field == "fromDate" { (k.vac_from_txt, k.vac_from_pending) = (Some(text), true); } else { (k.vac_to_txt, k.vac_to_pending) = (Some(text), true); }
            // a field that was not typed in keeps its stored instant: its text can name two moments
            // (02:30 twice when the clocks go back), and reading it again could move it by an hour
            let moment = |typed: &Option<String>, key: &str| match (typed, cur[key].as_str()) {
                (Some(t), _) => vac::parse_moment_dt(t, tz),
                (None, None) => Ok(None),
                (None, Some(d)) => vac::moment_instant(d).map(|x| Ok(Some(x))).unwrap_or_else(|| vac::parse_moment_dt(&vac::show_moment(d, tz), tz)),
            };
            // text that is not a date yet stays in the field and is not saved
            let pending = |t: &Option<String>, p: bool| if p { t.clone() } else { None };
            let (Ok(f), Ok(t)) = (moment(&pending(&k.vac_from_txt, k.vac_from_pending), "fromDate"), moment(&pending(&k.vac_to_txt, k.vac_to_pending), "toDate")) else { return Edit::Local };
            if let (Some(f), Some(t)) = (f, t) {
                if t <= f {
                    // both typed: refused, and the page goes back to what is stored. Only this one typed:
                    // it waits (marked "not saved yet") until the other date is set to match
                    if other_typed {
                        (k.vac_from_txt, k.vac_to_txt, k.vac_from_pending, k.vac_to_pending) = (None, None, false, false);
                        return Edit::Refuse("The end must be after the start.".into());
                    }
                    return Edit::Local;
                }
            }
            let iso = |d: Option<chrono::DateTime<chrono::Utc>>| d.map(|d| json!(d.format("%Y-%m-%dT%H:%M:%S.000Z").to_string())).unwrap_or(Value::Null);
            cur["fromDate"] = iso(f);
            cur["toDate"] = iso(t);
            // saved: the fields show the stored dates again, and the next edit is judged on its own
            // the texts stay as typed (the field is not rewritten under the caret: "2026-10-05 " is
            // saved as the day, and typing goes on to the time)
            (k.vac_from_pending, k.vac_to_pending) = (false, false);
        }
        "audience" => {
            if !k.vac_filters.as_ref().is_some_and(|f| f.audience_available) || k.vac_domains.is_empty() { return Edit::Local; }
            let a = vac::audience_for(value.as_i64().unwrap_or(0) as i32, &k.vac_domains);
            if let Some(f) = k.vac_filters.as_mut() { f.audience = a.clone(); }
            k.vac_audience_dirty = Some(a);
            return Edit::Save;
        }
        "forwardEnabled" => {
            let on = value.as_bool().unwrap_or(false);
            if on && !forward_usable(&k.fwd_to) { return Edit::Refuse("Enter the address to forward to first.".into()); }
            k.fwd_enabled = on;
            k.vac_forward_dirty = true;
            return Edit::Save;
        }
        "forwardKeep" => {
            k.fwd_keep = value.as_bool().unwrap_or(false);
            k.vac_forward_dirty = true;
            return Edit::Save;
        }
        // the address is committed by "Save forwarding" (or by switching forwarding on), never per keystroke
        "forwardTo" => { k.fwd_to = text.trim().to_string(); k.fwd_typed = true; return Edit::Local; }
        "forwardSave" => {
            if !forward_usable(&k.fwd_to) { return Edit::Refuse("That is not an address mail can be forwarded to.".into()); }
            k.vac_forward_dirty = true;
            return Edit::Save;
        }
        _ => return Edit::Local,
    }
    k.vacation = Some(cur);
    k.vac_src = src;
    k.vac_reply_dirty = true;
    Edit::Save
}

/// Everything a write sends, taken from the cache when the write runs.
#[derive(Debug)]
pub struct RunPlan {
    pub reply_dirty: bool,
    /// The forwarding could not go out (no usable address): it waits, the rest is written.
    pub refused: Option<String>,
    pub patch: serde_json::Map<String, Value>,
    pub after: crate::vacation::Reply,
    pub forward: Option<Option<Value>>,
    pub audience: Option<Option<Value>>,
    pub touches_filters: bool,
}

/// The one write for all that is waiting: the whole reply as typed (so a write that replaced an
/// earlier timer loses nothing), plus its filters.
/// A plan that is refused leaves everything waiting (the next edit tries again).
pub fn take_run_plan(k: &mut Cache) -> Result<Option<RunPlan>, String> {
    use crate::vacation as vac;
    if !vac_dirty(k) { return Ok(None); }
    let (reply_dirty, forward_dirty, sync_dirty) = (k.vac_reply_dirty, k.vac_forward_dirty, k.vac_sync_dirty);
    let cur = k.vacation.clone().ok_or("The page is not loaded.")?;
    let on = cur["isEnabled"] == true;
    let saved = k.vac_saved.clone().unwrap_or_else(|| reply_of(&cur, false));
    let (text, html) = body_parts(&cur, k.vac_src);
    let subject = cur["subject"].as_str().unwrap_or("");
    vac::check_message(on, subject, &text, html.as_deref())?;
    let after = reply_of(&cur, on);
    let dates_changed = !vac::same_opt_moment(saved.from.as_deref(), after.from.as_deref()) || !vac::same_opt_moment(saved.to.as_deref(), after.to.as_deref());
    let mut patch = serde_json::Map::new();
    if reply_dirty {
        if on != saved.is_enabled { patch.insert("isEnabled".into(), json!(on)); }
        patch.insert("subject".into(), json!(subject));
        patch.insert("textBody".into(), json!(text));
        patch.insert("htmlBody".into(), json!(html));
        patch.insert("fromDate".into(), cur["fromDate"].clone());
        patch.insert("toDate".into(), cur["toDate"].clone());
    }
    // forwarding as a save stores it: an address that is off is kept for next time if it is usable
    let stored_forward = k.vac_filters.as_ref().is_some_and(|f| f.forward.is_some());
    let mut refused = None;
    let forward = if !forward_dirty { None } else if k.fwd_enabled || (forward_usable(&k.fwd_to) && stored_forward) {
        if forward_usable(&k.fwd_to) { Some(Some(json!({"enabled": k.fwd_enabled, "to": k.fwd_to, "keepCopy": k.fwd_keep}))) }
        else { refused = Some("Enter the address to forward to first.".to_string()); None }
    } else { Some(None) };
    // a half-typed address holds back the forwarding only, never the reply or the rest
    if let Some(m) = &refused {
        if !reply_dirty && !sync_dirty && k.vac_audience_dirty.is_none() { return Err(m.clone()); }
    }
    // every check passed: what is sent is no longer waiting
    let audience = k.vac_audience_dirty.take();
    (k.vac_reply_dirty, k.vac_forward_dirty, k.vac_sync_dirty) = (false, refused.is_some(), false);
    // an address that goes to the server is stored from now on; one a save drops stays typed
    if matches!(forward, Some(Some(_))) { k.fwd_typed = false; }
    k.fwd_waits = refused.is_some();
    let enabled_changed = on != saved.is_enabled;
    Ok(Some(RunPlan {
        reply_dirty,
        refused,
        touches_filters: (reply_dirty && (enabled_changed || dates_changed)) || forward.is_some() || audience.is_some() || sync_dirty,
        patch, after, forward, audience,
    }))
}

/// The out-of-office data is `key`'s and still the one a job started from.
fn same_vacation(k: &Cache, key: &str, epoch: u64) -> bool { k.vac_epoch == epoch && vac_current(k) && k.vac_account == key }

pub const OTHER_ACCOUNT: &str = "The account changed before the out-of-office change was written; nothing was sent.";

/// Write what is waiting in the cache: the reply and its filters. Only to
/// the account the waiting data is of.
pub fn vacation_run(c: &Client, shared: &Shared) -> Result<(), String> {
    use crate::vacation as vac;
    vac::serialized(c, || {
        let key = c.state_key();
        let (plan, epoch) = {
            let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
            let epoch = k.vac_epoch;
            if !same_vacation(&k, &key, epoch) {
                // the page is still loading for `c`: nothing typed yet. Otherwise it holds another
                // account's data, and nothing of it goes to `c`
                return if k.account == key && k.vacation.is_none() { Ok(()) } else { Err(OTHER_ACCOUNT.into()) };
            }
            // a refused plan leaves what is typed waiting, and the page as it is
            match take_run_plan(&mut k) {
                Ok(Some(p)) => { k.vac_reply_waits = false; (p, epoch) }
                Ok(None) => return Ok(()),
                Err(e) => { k.vac_reply_waits |= k.vac_reply_dirty; k.fwd_waits |= k.vac_forward_dirty; return Err(e) }
            }
        };
        if !plan.patch.is_empty() {
            let acc = c.account_for("urn:ietf:params:jmap:vacationresponse");
            let r = c.update("VacationResponse/set", &acc, vec![("singleton".into(), Value::Object(plan.patch.clone()))]);
            if let Err(e) = r.and_then(|(_, bad)| if bad.is_empty() { Ok(()) } else { Err(bad.join("; ")) }) {
                // nothing was written: all of it waits for the next try, and stays on the page
                {
                    let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if same_vacation(&k, &key, epoch) { wait_again(&mut k, &plan, true); }
                }
                load("vacation", c, shared);
                return Err(e);
            }
        }
        let mut res = Ok(());
        if plan.touches_filters {
            let req = vac::SyncRequest { enabled: plan.after.is_enabled, forward: plan.forward.clone(), audience: plan.audience.clone(), from: plan.after.from.as_deref(), until: plan.after.to.as_deref() };
            res = vac::sync_filters(c, &req).map_err(|e| format!("The reply was saved, but its filters part was not: {e}"));
        }
        // read before the cache's lock is taken: the page never waits for the server
        let filters = vac::load_filters(c);
        let mut still_running = false;
        if let Some(e) = res.as_ref().err().cloned() {
            // switched off, and the filters script still runs the reply: the page says so
            if !plan.after.is_enabled && filters.as_ref().is_some_and(|f| f.includes_vacation) {
                still_running = true;
                res = Err(format!("The reply is still being sent: switching it off in the filters script did not go through ({e}). It is tried again with your next change."));
            }
        }
        {
            let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
            if same_vacation(&k, &key, epoch) {
                k.vac_saved = Some(plan.after.clone());
                // the filters script was rewritten: the Filters page reads it again when shown
                if plan.touches_filters { k.filters_loaded = false; }
                // only a write of the filters part speaks for it (a failed one is written again next);
                // a failed one whose script could not be read again keeps what was known
                if plan.after.is_enabled || (plan.touches_filters && (filters.is_some() || res.is_ok())) { k.vac_off_failed = still_running; }
                // the reply is on the server, its filters part is not: all of it waits to be written
                // again as set on the page (Bulwark keeps forwarding and recipients too), and a
                // reload keeps the page's "off" rather than showing what the script still does
                if res.is_err() { wait_again(&mut k, &plan, true); }
                if let Some(mut f) = filters {
                    // a reply-recipients choice made meanwhile is still the page's
                    if let Some(a) = k.vac_audience_dirty.clone() { f.audience = a; }
                    k.vac_filters = Some(f);
                }
            }
        }
        if let Some(m) = &plan.refused { res = res.and(Err(m.clone())); }
        res
    })
}

/// A write that did not go through: what it took from the page waits again. `reply`: the
/// reply itself too (it was not written).
fn wait_again(k: &mut Cache, plan: &RunPlan, reply: bool) {
    if reply { k.vac_reply_dirty |= plan.reply_dirty; k.vac_reply_waits |= plan.reply_dirty; }
    k.vac_forward_dirty |= plan.forward.is_some();
    if matches!(plan.forward, Some(Some(_))) { (k.fwd_typed, k.fwd_waits) = (true, true); }
    if k.vac_audience_dirty.is_none() { k.vac_audience_dirty = plan.audience.clone(); }
    k.vac_sync_dirty |= plan.touches_filters;
}

/// An edit on the out-of-office page: applied to the cache at once, written by one job that sends
/// the whole cache.
fn edit_vacation(field: &str, value: &Value, k: &mut Cache, shared: Shared) -> Option<EditJob> {
    if matches!(field, "subject" | "textBody" | "htmlBody") {
        edit_vacation_message(k, field, value.as_str().unwrap_or_default());
        return None;
    }
    if vacation_draft_dirty(k) {
        if field == "isEnabled" { k.vac_message_switch = value.as_bool(); }
        return Some(Box::new(|_| Err(VACATION_DRAFT_FIRST.into())));
    }
    match apply_edit(field, value, k) {
        Edit::Local => None,
        Edit::Refuse(m) => Some(Box::new(move |c: &Client| refused(c, &shared, m))),
        Edit::Save => Some(Box::new(move |c: &Client| vacation_run(c, &shared))),
    }
}

/// A refused edit: what else is waiting is written, then the refusal is the error.
fn refused(c: &Client, shared: &Shared, m: String) -> Result<(), String> {
    match vacation_run(c, shared) { Ok(()) => Err(m), Err(e) => Err(format!("{m} {e}")) }
}

/// Text fields whose note changes while typing (a date that does not read as one yet, an end
/// before the start): the page is redrawn after each edit so the note shows at once.
pub fn redraw_on_text(key: &str) -> bool { matches!(key, "server.vacation.fromDate" | "server.vacation.toDate") }

/// Which waiting server write a new one replaces: the out-of-office page's edits are one write
/// (each sends the whole page), any other key only its own earlier keystrokes.
pub fn job_slot(key: &str) -> String {
    if key.starts_with("server.vacation.") { "server.vacation".into() } else { key.to_string() }
}

/// The longest a waiting server write is held back while other edits keep restarting the timer.
pub const MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The debounce delay for a new edit when the oldest waiting write has waited `waited`: never
/// past [`MAX_WAIT`] in all.
pub fn debounce_delay(delay: std::time::Duration, waited: std::time::Duration) -> std::time::Duration {
    delay.min(MAX_WAIT.saturating_sub(waited))
}

/// Server writes waiting for the debounce: one per slot ([`job_slot`]), in the order they came;
/// a new one replaces only the one of its own slot, so an edit on another page never drops it.
pub struct PendingJobs<J> { items: Vec<(String, J)> }

impl<J> Default for PendingJobs<J> { fn default() -> Self { PendingJobs { items: vec![] } } }

impl<J> PendingJobs<J> {
    pub fn put(&mut self, slot: String, job: J) {
        match self.items.iter_mut().find(|(s, _)| *s == slot) { Some(x) => x.1 = job, None => self.items.push((slot, job)) }
    }
    pub fn take_all(&mut self) -> Vec<(String, J)> { std::mem::take(&mut self.items) }
}

/// Calendar/set or AddressBook/set with the account filled in; the first SetError is the error.
pub fn collection_set(c: &Client, book: bool, mut args: Value) -> Result<(), String> {
    let (method, cap) = if book { ("AddressBook/set", "urn:ietf:params:jmap:contacts") } else { ("Calendar/set", "urn:ietf:params:jmap:calendars") };
    args["accountId"] = json!(if book { c.account_for(cap) } else {
        c.personal_account_for(cap).ok_or("This login has no personal calendar account.")?
    });
    let r = c.call(json!([[method, args, "s"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    for k in ["notCreated", "notUpdated", "notDestroyed"] {
        if let Some(e) = r[0][1][k].as_object().and_then(|m| m.values().next()) { return Err(crate::jmap::set_error(e)); }
    }
    Ok(())
}

fn read_books(c: &Client, account: &str, ids: Value) -> Result<(Vec<Value>, String), String> {
    let replies = c.call(json!([["AddressBook/get", {"accountId": account, "ids": ids,
        "properties": ["id", "name", "isDefault", "isSubscribed", "sortOrder", "myRights", "description"]}, "a"]]))?;
    let response = &replies[0];
    if response[0] != "AddressBook/get" || response[1]["accountId"] != account { return Err("Unexpected address book response.".into()); }
    let state = response[1]["state"].as_str().ok_or("No address book state returned.")?;
    let mut books = response[1]["list"].as_array().cloned().ok_or("No address books returned.")?;
    books.sort_by_key(|b| (b["isDefault"] != true, b["name"].as_str().unwrap_or("").to_lowercase()));
    Ok((books, state.into()))
}

pub(crate) enum BookChange {
    Create(String),
    Rename { id: String, name: String },
    Default(String),
    Delete { id: String, name: String },
}

pub(crate) fn change_book(c: &Client, change: BookChange) -> Result<(), String> {
    let account = c.personal_account_for(crate::contacts::CAP).ok_or("This login has no personal address books.")?;
    if c.account_read_only(&account) == Some(true) { return Err("This contacts account is read-only.".into()); }
    match change {
        BookChange::Create(name) if !name.trim().is_empty() =>
            collection_set(c, true, json!({"create": {"n": {"name": name.trim()}}})),
        BookChange::Rename { id, name } if !id.is_empty() && !name.trim().is_empty() =>
            collection_set(c, true, json!({"update": {id: {"name": name.trim()}}})),
        BookChange::Default(id) if !id.is_empty() => default_collection(c, true, &id),
        BookChange::Delete { id, name } => {
            let (books, state) = read_books(c, &account, json!([id]))?;
            let book = books.iter().find(|b| !id.is_empty() && b["id"] == id && b["isDefault"] != true
                && b["name"].as_str().unwrap_or("Address book") == name)
                .ok_or("The address book changed or is now the default. Check the list and try again.")?;
            collection_set(c, true, json!({"destroy": [book["id"]], "onDestroyRemoveContents": true, "ifInState": state}))
        }
        _ => Err("Enter an address book name.".into()),
    }
}

pub(crate) fn calendar_create(name: &str, color: &str) -> Value {
    json!({"name": name, "color": color, "isVisible": true})
}

/// Read the affected calendars on the write worker, then apply a Calendar/set guarded
/// by that read's state. The normal Settings write queue reloads after either outcome.
pub(crate) fn calendar_update(
    c: &Client, ids: Option<&[String]>, properties: &[&str],
    plan: impl FnOnce(&[Value]) -> Result<Value, String>,
) -> Result<(), String> {
    let account = c.personal_account_for(crate::calendar::CAL).ok_or("This login has no personal calendar account.")?;
    let r = c.call(json!([["Calendar/get", {"accountId": account, "ids": ids, "properties": properties}, "c"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    let state = r[0][1]["state"].as_str().ok_or("The server did not return a calendar state.")?;
    let list = r[0][1]["list"].as_array().ok_or("The server did not return the calendars.")?;
    let update = plan(list)?;
    if update.as_object().is_some_and(|m| m.is_empty()) { return Ok(()); }
    collection_set(c, false, json!({"ifInState": state, "update": update}))
}

/// Make a calendar / address book the default. Stalwart sets it through the
/// `onSuccessSetIsDefault` argument (RFC 9553/8984 drafts); older servers take an isDefault patch.
pub fn default_collection(c: &Client, book: bool, id: &str) -> Result<(), String> {
    match collection_set(c, book, json!({"onSuccessSetIsDefault": id})) {
        Ok(()) => Ok(()),
        Err(_) => collection_set(c, book, json!({"update": { id: {"isDefault": true} }})),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn address_book_jobs_send_existing_writes_in_the_personal_account() {
        use super::{change_book, BookChange, Client, Arc, Mutex, json};
        let calls = Arc::new(Mutex::new(Vec::new()));
        let trace = calls.clone();
        let mut c = Client::fake("https://books.example.test", "mail", &[crate::contacts::CAP], move |request| {
            let call = &request[0];
            trace.lock().unwrap().push(call.clone());
            assert_eq!(call[1]["accountId"], "contacts");
            let method = call[0].as_str().unwrap();
            if method == "AddressBook/get" {
                let id = call[1]["ids"][0].as_str().unwrap();
                return Ok(vec![json!([method, {"accountId": "contacts", "state": "before",
                    "list": if id == "missing" { json!([]) } else { json!([{"id": id, "name": "Work", "isDefault": id == "default"}]) }}, call[2]])]);
            }
            let reply = if call[1]["onSuccessSetIsDefault"].is_string() {
                json!(["error", {"type": "invalidArguments"}, call[2]])
            } else { json!([method, {"accountId": "contacts"}, call[2]]) };
            Ok(vec![reply])
        });
        c.session["primaryAccounts"][crate::contacts::CAP] = json!("contacts");
        c.set_live_session(c.session.clone());
        assert!(change_book(&c, BookChange::Create("  ".into())).is_err());
        assert!(change_book(&c, BookChange::Rename { id: "work".into(), name: " ".into() }).is_err());
        assert!(calls.lock().unwrap().is_empty());
        change_book(&c, BookChange::Create("  Friends  ".into())).unwrap();
        change_book(&c, BookChange::Rename { id: "work".into(), name: "  Clients ".into() }).unwrap();
        change_book(&c, BookChange::Default("work".into())).unwrap();
        for (id, name) in [("default", "Work"), ("missing", "Work"), ("work", "A stale name")] {
            assert!(change_book(&c, BookChange::Delete { id: id.into(), name: name.into() }).is_err());
        }
        change_book(&c, BookChange::Delete { id: "work".into(), name: "Work".into() }).unwrap();
        let calls = calls.lock().unwrap();
        let changes: Vec<_> = calls.iter().filter(|call| call[0] == "AddressBook/set").map(|call| call[1].clone()).collect();
        assert_eq!(changes, [
            json!({"accountId": "contacts", "create": {"n": {"name": "Friends"}}}),
            json!({"accountId": "contacts", "update": {"work": {"name": "Clients"}}}),
            json!({"accountId": "contacts", "onSuccessSetIsDefault": "work"}),
            json!({"accountId": "contacts", "update": {"work": {"isDefault": true}}}),
            json!({"accountId": "contacts", "destroy": ["work"], "onDestroyRemoveContents": true, "ifInState": "before"}),
        ]);
    }

    #[test]
    fn recover_load_more_survives_the_reload_after_a_job() {
        use super::{button, load, set_account, Shared};
        use serde_json::{json, Value};
        let all: Vec<u32> = (1..=250).rev().collect();
        let gone = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u32>::new()));
        let g2 = gone.clone();
        let c = crate::jmap::Client::fake("https://recover.example.test", "acc", &[], move |calls| {
            let (m, a, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], calls[0][2].clone());
            let live: Vec<u32> = all.iter().copied().filter(|i| !g2.lock().unwrap().contains(i)).collect();
            Ok(vec![match m {
                "x:ArchivedItem/query" => {
                    let (pos, lim) = (a["position"].as_u64().unwrap() as usize, a["limit"].as_u64().unwrap() as usize);
                    json!([m, {"ids": live.iter().skip(pos).take(lim).map(|i| i.to_string()).collect::<Vec<_>>()}, tag])
                }
                "x:ArchivedItem/get" => {
                    let list: Vec<Value> = a["ids"].as_array().unwrap().iter().map(|i| json!({"id": i, "@type": "Email", "subject": format!("m{i}"), "archivedAt": format!("2026-01-01T00:{:02}:{:02}Z", i.as_str().unwrap().parse::<u32>().unwrap() / 60 % 60, i.as_str().unwrap().parse::<u32>().unwrap() % 60)})).collect();
                    json!([m, {"list": list}, tag])
                }
                "x:ArchivedItem/set" => {
                    for id in a["update"].as_object().unwrap().keys() { g2.lock().unwrap().push(id.parse().unwrap()); }
                    json!([m, {}, tag])
                }
                other => panic!("{other}"),
            }])
        });
        let cache = Shared::default();
        set_account(&cache, &c.state_key());
        // a licence answer from before goes once the archive answers
        cache.lock().unwrap().archive_unlicensed = Some(c.state_key());
        load("recover", &c, &cache);
        assert_eq!(cache.lock().unwrap().archive_unlicensed, None);
        let n = |cache: &Shared| { let k = cache.lock().unwrap(); (k.archived.len(), k.archived_more) };
        assert_eq!(n(&cache), (100, true));
        // Load more, then the reload every Settings job ends with
        button("server.recover.more", &cache).unwrap()(&c, &cache).unwrap();
        load("recover", &c, &cache);
        assert_eq!(n(&cache), (200, true));
        button("server.recover.more", &cache).unwrap()(&c, &cache).unwrap();
        assert_eq!(n(&cache), (250, false));
        // a restore and the reload: the depth stays, one item fewer
        button("server.restore:250", &cache).unwrap()(&c, &cache).unwrap();
        load("recover", &c, &cache);
        assert_eq!(n(&cache), (249, false));
    }

    #[test]
    fn recover_labels_items_by_type_and_pages_without_repeats() {
        use super::{absorb_archived, archived_parts, ArchivePage, Cache};
        use serde_json::json;
        let ev = json!({"id": "e", "@type": "CalendarEvent", "title": "Dentist", "startTime": "2026-12-01T09:00:00Z", "archivedAt": "2026-12-03T00:00:00Z"});
        assert_eq!(archived_parts(&ev).1, "Event");
        assert_eq!(archived_parts(&ev).0, "Dentist");
        assert_eq!(archived_parts(&json!({"@type": "ContactCard", "name": "Ann"})), ("Ann".into(), "Contact", String::new()));
        assert_eq!(archived_parts(&json!({"@type": "FileNode", "name": "a.txt"})).1, "File");
        assert_eq!(archived_parts(&json!({"@type": "Email", "subject": "", "from": "a@b.c"})), ("(no subject)".into(), "Message", "a@b.c".into()));
        let mut k = Cache::default();
        let mail = |id: &str, at: &str| json!({"id": id, "@type": "Email", "subject": id, "archivedAt": at});
        absorb_archived(&mut k, ArchivePage { items: vec![mail("a", "2026-12-02T00:00:00Z"), mail("b", "2026-12-03T00:00:00Z")], ids: 2, more: true });
        absorb_archived(&mut k, ArchivePage { items: vec![mail("b", "2026-12-03T00:00:00Z"), mail("c", "2026-12-01T00:00:00Z"), mail("d", "2026-11-30T00:00:00Z")], ids: 3, more: false });
        let ids: Vec<&str> = k.archived.iter().map(|x| x["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["b", "a", "c", "d"]);
        assert_eq!((k.archived_pos, k.archived_more), (5, false));
    }

    #[test]
    fn a_page_that_failed_to_load_offers_a_retry() {
        let shared = Shared::default();
        shared.lock().unwrap_or_else(|e| e.into_inner()).error = "timed out".into();
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        let r = rows("calendars", &shared, &prefs).unwrap();
        assert!(r.iter().any(|r| r.label.as_str() == "Could not load from the server"));
        assert!(r.iter().any(|r| r.key.as_str() == "server.rule.reload" && r.kind.as_str() == "button"));
        shared.lock().unwrap_or_else(|e| e.into_inner()).error.clear();
        assert!(!rows("calendars", &shared, &prefs).unwrap().iter().any(|r| r.key.as_str() == "server.rule.reload"));
    }

    #[test]
    fn settings_delete_requires_the_shared_confirmation_and_rechecks_the_item() {
        use super::{button, confirmed_delete, delete_prompt, Shared};
        let cache = Shared::default();
        let key = "server.cal.delete:review-cal";
        cache.lock().unwrap().calendars = vec![serde_json::json!({"id": "review-cal", "name": "Review"})];
        assert_eq!(delete_prompt(key, &cache).unwrap().0, "Delete calendar “Review”?");
        assert!(button(key, &cache).is_none());
        assert!(confirmed_delete(key, &cache).is_some());
        cache.lock().unwrap().calendars[0]["isDefault"] = serde_json::json!(true);
        assert!(delete_prompt(key, &cache).is_none());
        assert!(confirmed_delete(key, &cache).is_none());
    }

    #[test]
    fn a_missing_capability_says_why_and_offers_to_sign_in_again_for_a_browser_sign_in() {
        use super::{rows, security_missing_rows, Shared};
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        let page = |oauth: bool| {
            let c = Shared::default();
            {
                let mut k = c.lock().unwrap();
                (k.sec.checked, k.sec.password_session) = (true, !oauth);
                (k.masked_state, k.masked_shown, k.masked_oauth) = (3, true, oauth);
            }
            rows("security", &c, &prefs).expect("the page is never hidden without a word")
        };
        let again = |r: &[crate::ui_types::SettingRow]| r.iter().filter(|x| x.key.starts_with("server.signin.again")).count();
        let browser = page(true);
        assert_eq!(again(&browser), 2, "account security and masked addresses each offer it");
        assert!(browser.iter().any(|x| x.label.as_str() == "Not available with this sign-in"));
        assert!(!browser.iter().any(|x| x.label.as_str() == "Nothing to manage on this server."));
        let password = page(false);
        assert_eq!(again(&password), 0, "a password sign-in has nothing to sign in again for");
        assert!(password.iter().any(|x| x.label.as_str() == "Not available"));
        assert_eq!(again(&security_missing_rows(true)), 1);
        // refused by the server: said, and cured by signing in again only for a browser sign-in
        let c = Shared::default();
        { let mut k = c.lock().unwrap(); (k.sec.checked, k.sec.cap, k.masked_state, k.masked_shown, k.masked_oauth) = (true, Some("urn:stalwart:jmap"), 2, true, true); }
        let r = rows("security", &c, &prefs).unwrap();
        assert!(r.iter().any(|x| x.label.as_str() == "Not allowed with this sign-in") && again(&r) == 1);
    }

    #[test]
    fn the_domain_picker_shows_with_two_domains_and_goes_into_the_create() {
        use super::{button, edit, rows, Shared};
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        let c = Shared::default();
        { let mut k = c.lock().unwrap(); (k.sec.checked, k.masked_state, k.masked_shown) = (true, 1, true); k.masked_domains = vec!["a.example".into()]; }
        button("server.masked.new", &c);
        assert!(!rows("security", &c, &prefs).unwrap().iter().any(|x| x.key.as_str() == "server.masked.newdomain"), "one domain leaves nothing to choose");
        c.lock().unwrap().masked_domains = vec!["a.example".into(), "b.example".into()];
        let pick = |c: &Shared| rows("security", c, &prefs).unwrap().into_iter().find(|x| x.key.as_str() == "server.masked.newdomain").unwrap();
        let p = pick(&c);
        assert_eq!((p.options.len(), p.index), (3, 0));
        edit("server.masked.newdomain", &serde_json::json!(2), &c);
        assert_eq!(c.lock().unwrap().masked_domain, "b.example");
        assert_eq!(pick(&c).index, 2);
        edit("server.masked.newdomain", &serde_json::json!(0), &c);
        assert_eq!(c.lock().unwrap().masked_domain, "");
    }

    #[test]
    fn nothing_to_manage_only_once_the_server_answered() {
        use super::{security_answered_empty as empty, Shared};
        let c = Shared::default();
        // the page just opened: nothing has answered yet, so no note
        assert!(!empty(&c));
        // the account security answered (no management) but the masked addresses have not
        c.lock().unwrap().sec.checked = true;
        assert!(!empty(&c));
        // both answered, nothing to show: the note
        c.lock().unwrap().masked_state = 3;
        assert!(empty(&c));
        // a server with account security, or masked addresses to list, has something to show
        c.lock().unwrap().sec.cap = Some("urn:stalwart:jmap");
        assert!(!empty(&c));
        c.lock().unwrap().sec.cap = None;
        c.lock().unwrap().masked_shown = true;
        assert!(!empty(&c));
        // reset (another account, Settings closed): loading again, no note
        super::reset(&c);
        assert!(!empty(&c));
    }

    use super::*;

    fn cache_with(quota: Vec<Value>, identities: Vec<Value>) -> Shared {
        let c = Shared::default();
        { let mut k = c.lock().unwrap_or_else(|e| e.into_inner()); k.quota = quota; k.identities = identities; }
        c
    }

    #[test]
    fn composing_page_lists_templates_and_edit_and_delete_reach_them() {
        let cache = cache_with(vec![], vec![]);
        let t = json!({"id": "t1", "name": "Hello", "subject": "Hi {{name}}", "body": "b", "isHTML": false, "category": "Work", "isFavorite": false});
        { let mut k = cache.lock().unwrap(); k.templates = vec![t.clone()]; k.tpl_state = 1; }
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        let r = rows("composing", &cache, &prefs).expect("Composing has server rows");
        assert!(r.iter().any(|x| x.kind == "section" && x.label == "Email templates"));
        assert!(r.iter().any(|x| x.key == "server.tpl.edit:t1" && x.label == "Hello" && x.desc.contains("Work")));
        assert!(r.iter().any(|x| x.key == "server.tpl.delete:t1"));
        assert!(r.iter().any(|x| x.key == "server.tpl.new"));
        // the addresses page no longer carries them
        assert!(rows("addresses", &cache, &prefs).is_none_or(|r| r.iter().all(|x| !x.key.starts_with("server.tpl."))));
        assert!(crate::ui::settings_page::server_tab(crate::settings::page::COMPOSING));
        // Edit opens the form with the template's fields, on the page only (no server job:
        // review S6); the delete prompt names it
        assert!(button("server.tpl.edit:t1", &cache).is_none());
        assert_eq!(cache.lock().unwrap().tpl_name, "Hello");
        let r = rows("composing", &cache, &prefs).unwrap();
        assert!(r.iter().any(|x| x.key == "server.tpl.name" && x.text == "Hello"));
        assert!(r.iter().any(|x| x.key == "server.tpl.create" && x.text == "Save changes"));
        assert_eq!(delete_prompt("server.tpl.delete:t1", &cache).map(|p| p.0), Some("Delete template \u{201c}Hello\u{201d}?".to_string()));
        assert!(button_impl("server.tpl.delete:t1", &cache, true).is_some());
        // a new account starts without them
        set_account(&cache, "other");
        let k = cache.lock().unwrap();
        assert!(k.templates.is_empty() && k.tpl_edit.is_empty() && k.tpl_name.is_empty());
    }

    #[test]
    fn account_page_shows_storage_usage_even_without_identities() {
        let q = vec![
            json!({"id": "1", "resourceType": "octets", "scope": "account", "types": ["Email"], "used": 1024 * 1024, "hardLimit": 4 * 1024 * 1024}),
            json!({"id": "2", "resourceType": "count", "scope": "account", "types": ["ContactCard"], "used": 3, "hardLimit": 10}),
        ];
        let rows = rows("account", &cache_with(q, vec![]), &crate::settings::Settings::with_prefs(Default::default())).expect("the account page has rows");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind.as_str(), "meter");
        assert_eq!(rows[0].label.as_str(), "Storage usage");
        assert_eq!(rows[0].desc.as_str(), "1 MB of 4 MB used");
        assert_eq!(rows[0].text.as_str(), "25% used");
        assert_eq!(rows[0].index, 25);
        assert_eq!(rows[1].label.as_str(), "Item count (ContactCard)");
        assert_eq!(rows[1].index, 30);
    }

    #[test]
    fn no_quota_adds_nothing_and_other_pages_never_show_it() {
        assert!(rows("account", &cache_with(vec![], vec![]), &crate::settings::Settings::with_prefs(Default::default())).is_none());
        let q = vec![json!({"resourceType": "octets", "used": 1, "hardLimit": 2})];
        // Composing shows no storage (its rows are the templates')
        let composing = rows("composing", &cache_with(q.clone(), vec![]), &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        assert!(composing.iter().all(|x| x.kind != "meter"));
        // The account page keeps storage and the address page shows identities.
        let ids = vec![json!({"id": "i1", "email": "ann@example.test", "name": "Ann"})];
        let cache = cache_with(q, ids);
        let r = rows("account", &cache, &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        assert_eq!(r[0].kind.as_str(), "meter");
        assert!(r.iter().all(|x| x.kind != "identity"));
        let r = rows("addresses", &cache, &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        assert!(r.iter().all(|x| x.kind != "meter"));
        assert!(r.iter().any(|x| x.label.as_str() == "Ann" && x.desc.as_str().starts_with("ann@example.test")));
    }

    #[test]
    fn masked_settings_create_confirms_the_current_form() {
        let cache: Shared = Arc::new(Mutex::new(Cache { masked_state: 1, masked_shown: true, ..Cache::default() }));
        assert!(keys(&masked_rows(&cache.lock().unwrap())).iter().any(|row| row.ends_with("New masked address")));
        assert!(button("server.masked.new", &cache).is_none());
        // one press creates (M17): no "Confirm masked address creation" step
        assert!(keys(&masked_rows(&cache.lock().unwrap())).iter().any(|row| row.ends_with("=Create masked address")));
        assert!(!keys(&masked_rows(&cache.lock().unwrap())).iter().any(|row| row.contains("Confirm")));
        edit("server.masked.newsite", &json!("shop.example"), &cache);
        assert!(cache.lock().unwrap().confirm_delete.is_empty());
        // the job, held until it runs: on its way
        let create = button("server.masked.create", &cache).expect("the create job");
        assert!(cache.lock().unwrap().masked_busy);
        // dropped without running (no session to run it): nothing is on its way any more
        drop(create);
        assert!(!cache.lock().unwrap().masked_busy);
    }

    fn keys(r: &[SettingRow]) -> Vec<String> { r.iter().filter(|x| x.kind.as_str() == "button").map(|x| format!("{}={}", x.key, x.text)).collect() }

    fn identities_page() -> Shared {
        let c = Shared::default();
        {
            let mut k = c.lock().unwrap_or_else(|e| e.into_inner());
            (k.owner, k.owner_user, k.owner_key, k.ids_loaded) = ("A".into(), "ann@example.test".into(), "ann@example.test@mail.example.test".into(), true);
            k.identities = vec![
                json!({"id": "team", "email": "team@example.test", "name": "Team", "mayDelete": false}),
                json!({"id": "ann", "email": "ann@example.test", "name": "Ann", "mayDelete": false}),
                json!({"id": "alias", "email": "sales@example.test", "name": "", "mayDelete": true, "bcc": [{"email": "copy@example.test"}]}),
            ];
        }
        c
    }

    #[test]
    fn the_identity_list_puts_the_login_first_and_guards_the_primary() {
        let r = rows("addresses", &identities_page(), &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        let ids: Vec<&SettingRow> = r.iter().filter(|x| x.kind.as_str() == "identity").collect();
        // one row per address, the login's own first
        assert_eq!(ids.iter().map(|x| x.key.as_str()).collect::<Vec<_>>(), ["server.ident.edit:ann", "server.ident.edit:team", "server.ident.edit:alias"]);
        let flags = |k: &str| ids.iter().find(|x| x.key.as_str() == k).unwrap().options.clone();
        // the login's own address is the primary: no overflow menu (no Set as primary, no Delete)
        assert_eq!(flags("server.ident.edit:ann"), [IDENT_PRIMARY]);
        // the group address may be made primary but the server keeps it
        assert_eq!(flags("server.ident.edit:team"), [IDENT_MORE, IDENT_SET_PRIMARY]);
        assert_eq!(flags("server.ident.edit:alias"), [IDENT_MORE, IDENT_SET_PRIMARY, IDENT_DELETE]);
        // the name over the address; no name says so
        let alias = ids.iter().find(|x| x.key.as_str() == "server.ident.edit:alias").unwrap();
        assert_eq!((alias.label.as_str(), alias.desc.as_str()), ("(no name)", "sales@example.test"));
        assert_eq!(ids[0].label.as_str(), "Ann");
        assert_eq!(ids[0].text.as_str(), "Edit");
        // nothing else is a button of its own but Add address
        assert_eq!(keys(&r), ["server.ident.new=Add address"]);
        // the first row of its box, as every list page's New (Phase 3, M02)
        let section = r.iter().position(|x| x.kind == "section" && x.label == "Your addresses").unwrap();
        assert_eq!(r[section + 1].key.as_str(), "server.ident.new");
        // deleting the primary is not offered; another is asked about by the shared dialog
        let c = identities_page();
        assert!(delete_prompt("server.ident.delete:ann", &c).is_none());
        let (title, _) = delete_prompt("server.ident.delete:alias", &c).expect("the question");
        assert_eq!(title, "Delete address \u{201c}sales@example.test\u{201d}?");
        assert!(confirmed_delete("server.ident.delete:alias", &c).is_some(), "its Delete deletes at once");
        assert!(c.lock().unwrap_or_else(|e| e.into_inner()).id_deleting);
    }

    #[test]
    fn the_identity_form_checks_before_saving_and_keeps_what_is_typed() {
        let c = identities_page();
        // opening the form is the page's own: no server job (review N4)
        assert!(button("server.ident.new", &c).is_none());
        assert!(c.lock().unwrap_or_else(|e| e.into_inner()).id_form.as_ref().is_some_and(|x| x.id.is_empty()));
        edit("server.ident.f.email", &json!("not an address"), &c);
        edit("server.ident.f.bcc", &json!("copy@example.test, nope"), &c);
        // a refused form writes nothing: the job fails with the reason, which is on the page too
        let job = button("server.ident.save", &c).expect("the refusal");
        let err = c.lock().unwrap_or_else(|e| e.into_inner()).id_form.as_ref().unwrap().error.clone();
        assert_eq!(job(&fake("A", &Log::default(), |_, _| json!({})), &c), Err(err.clone()), "a failure, not a save");
        assert!(err.contains("valid email address") && err.contains("nope"), "{err}");
        assert!(rows("addresses", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap().iter().any(|x| x.label.as_str() == "Not saved"));
        // typing clears the error; one click on another identity does not throw the input away
        edit("server.ident.f.email", &json!("new@example.test"), &c);
        assert!(c.lock().unwrap_or_else(|e| e.into_inner()).id_form.as_ref().unwrap().error.is_empty());
        button("server.ident.edit:alias", &c);
        assert!(c.lock().unwrap_or_else(|e| e.into_inner()).id_form.as_ref().unwrap().id.is_empty(), "the first click only asks");
        assert!(rows("addresses", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap().iter().any(|x| x.key.as_str() == "server.ident.edit:alias" && x.text.as_str() == "Click again to discard what you typed"));
        button("server.ident.edit:alias", &c);
        let k = c.lock().unwrap_or_else(|e| e.into_inner());
        let x = k.id_form.as_ref().unwrap();
        assert_eq!((x.id.as_str(), x.f.email.as_str(), x.f.bcc.as_str()), ("alias", "sales@example.test", "copy@example.test"));
    }

    #[test]
    fn a_second_save_waits_for_the_first() {
        let c = identities_page();
        button("server.ident.new", &c);
        edit("server.ident.f.email", &json!("new@example.test"), &c);
        // the first Save goes out and the page waits for it
        assert!(button("server.ident.save", &c).is_some());
        assert!(c.lock().unwrap_or_else(|e| e.into_inner()).id_busy);
        // a double click, typing, another form or a delete do nothing meanwhile
        assert!(button("server.ident.save", &c).is_none());
        edit("server.ident.f.email", &json!("other@example.test"), &c);
        assert_eq!(c.lock().unwrap_or_else(|e| e.into_inner()).id_form.as_ref().unwrap().f.email, "new@example.test");
        assert!(button("server.ident.cancel", &c).is_none() && button("server.ident.edit:alias", &c).is_none() && button("server.ident.delete:alias", &c).is_none());
        let r = rows("addresses", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        assert!(r.iter().any(|x| x.label.as_str() == "Saving…"));
        assert!(!r.iter().any(|x| x.key.starts_with("server.ident.f.") || x.key.as_str() == "server.ident.save" || x.key.starts_with("server.ident.delete:")));
        // an answer for another account's page changes nothing here
        let g0 = c.lock().unwrap_or_else(|e| e.into_inner()).id_gen;
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "B", g0, &Ok(()), true, None);
        assert!(c.lock().unwrap_or_else(|e| e.into_inner()).id_busy);
        // a refused save gives the form back with the reason
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "A", g0, &Err("You are not authorized to send from this email address.".into()), true, None);
        { let k = c.lock().unwrap_or_else(|e| e.into_inner()); assert!(!k.id_busy); assert!(k.id_form.as_ref().unwrap().error.contains("not authorized")); }
        // a saved one closes the form: Save cannot add it again
        assert!(button("server.ident.save", &c).is_some());
        let g1 = c.lock().unwrap_or_else(|e| e.into_inner()).id_gen;
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "A", g1, &Ok(()), true, None);
        { let k = c.lock().unwrap_or_else(|e| e.into_inner()); assert!(!k.id_busy && k.id_form.is_none()); }
        assert!(button("server.ident.save", &c).is_none());
        // the account changed while it was out: the page takes input again
        button("server.ident.new", &c);
        edit("server.ident.f.email", &json!("x@example.test"), &c);
        button("server.ident.save", &c);
        let g2 = c.lock().unwrap_or_else(|e| e.into_inner()).id_gen;
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "A", g2, &Err(ACCOUNT_CHANGED.into()), true, None);
        assert!(!c.lock().unwrap_or_else(|e| e.into_inner()).id_busy);
        // switching account clears it as well
        c.lock().unwrap_or_else(|e| e.into_inner()).id_busy = true;
        claim(&c, "B", "bob@example.test", "account:B\nmail");
        assert!(!c.lock().unwrap_or_else(|e| e.into_inner()).id_busy);
    }

    #[test]
    fn a_delete_waits_too_and_a_missing_may_delete_is_kept() {
        let c = identities_page();
        c.lock().unwrap_or_else(|e| e.into_inner()).identities.push(json!({"id": "nokey", "email": "old@example.test", "name": ""}));
        let r = rows("addresses", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        // no mayDelete is no: its menu has no Delete
        assert!(r.iter().any(|x| x.key.as_str() == "server.ident.edit:nokey" && !x.options.iter().any(|f| f == IDENT_DELETE)));
        // refused before anything is sent
        c.lock().unwrap_or_else(|e| e.into_inner()).confirm_delete = "ident:nokey".into();
        assert!(button("server.ident.delete:nokey", &c).is_some());
        assert!(!c.lock().unwrap_or_else(|e| e.into_inner()).id_busy);
        button("server.ident.delete:alias", &c);
        assert!(button("server.ident.delete:alias", &c).is_some());
        assert!(c.lock().unwrap_or_else(|e| e.into_inner()).id_busy);
        assert!(rows("addresses", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap().iter().any(|x| x.label.as_str() == "Deleting…"));
        let g = c.lock().unwrap_or_else(|e| e.into_inner()).id_gen;
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "A", g, &Ok(()), false, Some("alias"));
        assert!(!c.lock().unwrap_or_else(|e| e.into_inner()).id_busy && !c.lock().unwrap_or_else(|e| e.into_inner()).id_deleting);
        // a delete with the form open: the form says Deleting…, not Saving…
        button("server.ident.edit:team", &c);
        button("server.ident.delete:alias", &c);
        button("server.ident.delete:alias", &c);
        let r = rows("addresses", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        assert!(r.iter().any(|x| x.label.as_str() == "Deleting…") && !r.iter().any(|x| x.label.as_str() == "Saving…"));
    }

    #[test]
    fn a_late_answer_of_an_older_change_leaves_the_page_alone() {
        let c = identities_page();
        button("server.ident.new", &c);
        edit("server.ident.f.email", &json!("first@example.test"), &c);
        assert!(button("server.ident.save", &c).is_some());
        let first = c.lock().unwrap_or_else(|e| e.into_inner()).id_gen;
        // to another account and back before the answer, then a new form and its own save
        claim(&c, "B", "bob@example.test", "account:B\nmail");
        claim(&c, "A", "ann@example.test", "account:A\nmail");
        c.lock().unwrap_or_else(|e| e.into_inner()).identities = identities_page().lock().unwrap_or_else(|e| e.into_inner()).identities.clone();
        button("server.ident.new", &c);
        edit("server.ident.f.email", &json!("second@example.test"), &c);
        assert!(button("server.ident.save", &c).is_some());
        let second = c.lock().unwrap_or_else(|e| e.into_inner()).id_gen;
        assert_ne!(first, second);
        // the first save's late answer, whatever it says: the second keeps its busy page and form
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "A", first, &Ok(()), true, None);
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "A", first, &Err("refused".into()), true, None);
        {
            let k = c.lock().unwrap_or_else(|e| e.into_inner());
            assert!(k.id_busy);
            let x = k.id_form.as_ref().unwrap();
            assert_eq!((x.f.email.as_str(), x.error.as_str()), ("second@example.test", ""));
        }
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "A", second, &Ok(()), true, None);
        let k = c.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!k.id_busy && k.id_form.is_none());
    }

    #[test]
    fn a_reset_forgets_the_identities_and_a_late_save_stays_out() {
        let c = identities_page();
        button("server.ident.new", &c);
        edit("server.ident.f.email", &json!("first@example.test"), &c);
        assert!(button("server.ident.save", &c).is_some());
        let first = c.lock().unwrap_or_else(|e| e.into_inner()).id_gen;
        {
            let mut k = c.lock().unwrap_or_else(|e| e.into_inner());
            (k.masked_shown, k.masked_state, k.masked_busy) = (true, 1, true);
            k.masked_new_desc = "Shop".into();
        }
        // signed out (or Settings closed): nothing of the page stays, nor is anything on its way
        reset(&c);
        {
            let k = c.lock().unwrap_or_else(|e| e.into_inner());
            assert!(k.owner.is_empty() && k.identities.is_empty() && !k.ids_loaded && k.id_form.is_none());
            assert!(!k.id_busy && !k.id_deleting && !k.masked_busy && !k.masked_shown && k.masked_new_desc.is_empty());
            assert!(k.id_gen > first, "the generation keeps counting across a reset");
        }
        assert!(rows("security", &c, &crate::settings::Settings::with_prefs(Default::default())).is_none());
        // the same account again, a new form; the old save answers only now
        claim(&c, "A", "ann@example.test", "account:A\nmail");
        button("server.ident.new", &c);
        edit("server.ident.f.email", &json!("second@example.test"), &c);
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "A", first, &Ok(()), true, None);
        identity_done(&mut c.lock().unwrap_or_else(|e| e.into_inner()), "A", first, &Err("refused".into()), true, None);
        let k = c.lock().unwrap_or_else(|e| e.into_inner());
        let x = k.id_form.as_ref().expect("the new form stays open");
        assert_eq!((x.f.email.as_str(), x.error.as_str()), ("second@example.test", ""));
    }

    #[test]
    fn the_formatted_switch_converts_the_signature() {
        let c = identities_page();
        button("server.ident.edit:ann", &c);
        edit("server.ident.f.sig", &json!("Ann\nSales"), &c);
        edit("server.ident.f.html", &json!(true), &c);
        let sig = c.lock().unwrap_or_else(|e| e.into_inner()).id_form.as_ref().unwrap().f.signature.clone();
        assert!(sig.contains('<') && sig.contains("Sales"), "{sig}");
        let r = rows("addresses", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        assert!(r.iter().any(|x| x.key.as_str() == "server.ident.f.sig" && x.label.as_str() == "Signature (HTML)"));
        assert!(r.iter().any(|x| x.label.as_str() == "Plain-text version" && x.desc.as_str().contains("Sales")));
        edit("server.ident.f.html", &json!(false), &c);
        assert!(!c.lock().unwrap_or_else(|e| e.into_inner()).id_form.as_ref().unwrap().f.signature.contains('<'));
    }

    #[test]
    fn another_account_never_sees_or_saves_this_ones_identities() {
        let c = identities_page();
        button("server.ident.new", &c);
        edit("server.ident.f.email", &json!("typed@example.test"), &c);
        { let mut k = c.lock().unwrap_or_else(|e| e.into_inner()); k.masked = vec![crate::masked::Masked { id: "m1".into(), email: "m1@mask.example.test".into(), for_domain: None, description: None, enabled: true }]; (k.masked_state, k.masked_shown) = (1, true); }
        // the same account keeps everything
        claim(&c, "A", "ann@example.test", "account:A\nmail");
        assert!(c.lock().unwrap_or_else(|e| e.into_inner()).id_form.is_some());
        // another account: the list, the form and the masked addresses go
        claim(&c, "B", "bob@example.test", "account:B\nmail");
        let k = c.lock().unwrap_or_else(|e| e.into_inner());
        assert!(k.identities.is_empty() && k.id_form.is_none() && k.masked.is_empty() && !k.masked_shown && !k.ids_loaded);
        assert_eq!((k.owner.as_str(), k.owner_key.as_str()), ("B", "account:B\nmail"));
        drop(k);
        // nothing of A's shows for B while B's list loads
        assert!(rows("addresses", &c, &crate::settings::Settings::with_prefs(Default::default())).is_none());
        assert!(rows("security", &c, &crate::settings::Settings::with_prefs(Default::default())).is_none());
    }

    /// Lane 4: Account shows both the storage line (`account` part) and the identities
    /// (`addresses` part). A failed identities read is said once, in the addresses part, with its
    /// Retry, and the storage line stays.
    #[test]
    fn account_page_error_is_the_addresses_parts_and_keeps_the_storage_line() {
        let c = Shared::default();
        {
            let mut k = c.lock().unwrap_or_else(|e| e.into_inner());
            k.quota = vec![json!({"used": 10, "hardLimit": 100, "resourceType": "octets"})];
            k.error = "server refused".into();
        }
        let p = crate::settings::Settings::with_prefs(Default::default());
        let account = rows("account", &c, &p).unwrap_or_default();
        assert!(!account.iter().any(|r| r.label.as_str() == "Could not load from the server"), "{account:?}");
        let addresses = rows("addresses", &c, &p).expect("the error shows without identities");
        assert_eq!(addresses.iter().filter(|r| r.label.as_str() == "Could not load from the server").count(), 1);
        assert_eq!(addresses[0].label.as_str(), "Your addresses", "{addresses:?}");
        assert!(addresses.iter().any(|r| r.key.as_str() == "server.rule.reload"));
    }

    fn masked_page(n: usize) -> Shared {
        let c = Shared::default();
        {
            let mut k = c.lock().unwrap_or_else(|e| e.into_inner());
            k.owner = "A".into();
            k.masked = (0..n).map(|i| crate::masked::Masked { id: format!("m{i}"), email: format!("m{i}@mask.example.test"), for_domain: (i == 0).then(|| "shop.example".into()), description: None, enabled: i != 1 }).collect();
            (k.masked_state, k.masked_shown) = (1, true);
        }
        c
    }

    #[test]
    fn masked_addresses_page_by_ten_and_open_one_at_a_time() {
        let c = masked_page(12);
        let r = rows("security", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        assert!(r.iter().any(|x| x.label.as_str() == "12 addresses"));
        assert_eq!(r.iter().filter(|x| x.key.starts_with("server.masked.open:")).count(), 10);
        assert!(r.iter().any(|x| x.key.as_str() == "server.masked.open:m0" && x.desc.as_str() == "No description · shop.example · Enabled"));
        assert!(r.iter().any(|x| x.key.as_str() == "server.masked.open:m1" && x.desc.as_str().ends_with("Disabled")));
        assert!(r.iter().any(|x| x.label.as_str() == "Page 1 of 2"));
        button("server.masked.next", &c);
        let r = rows("security", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        assert_eq!(r.iter().filter(|x| x.key.starts_with("server.masked.open:")).count(), 2);
        assert!(!keys(&r).contains(&"server.masked.next=Next".to_string()));
        button("server.masked.open:m10", &c);
        let b = keys(&rows("security", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap());
        assert!(b.contains(&"server.masked.toggle:m10=Disable".to_string()) && b.contains(&"server.masked.delete:m10=Delete\u{2026}".to_string()));
        // an id that is not in the list just read is not touched
        assert!(button("server.masked.toggle:zzz", &c).is_some());
        assert!(!c.lock().unwrap_or_else(|e| e.into_inner()).masked_busy);
        // a delete is asked about by the shared dialog (named), then runs on its Delete; one
        // change at a time
        let (title, body) = delete_prompt("server.masked.delete:m10", &c).expect("the question");
        assert!(title.starts_with("Delete masked address \u{201c}") && body.contains("cannot be undone"), "{title}");
        assert!(!c.lock().unwrap_or_else(|e| e.into_inner()).masked_busy);
        assert!(!keys(&rows("security", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap()).iter().any(|k| k.contains("Delete permanently")));
        let _delete = confirmed_delete("server.masked.delete:m10", &c).expect("the delete job");
        assert!(c.lock().unwrap_or_else(|e| e.into_inner()).masked_busy);
        assert!(button("server.masked.toggle:m10", &c).is_none(), "busy: no second change");
    }

    #[test]
    fn masked_addresses_hidden_until_the_server_has_them() {
        let c = Shared::default();
        assert!(rows("security", &c, &crate::settings::Settings::with_prefs(Default::default())).is_none());
        let c = masked_page(0);
        let r = rows("security", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap();
        assert!(r.iter().any(|x| x.label.as_str() == "No masked addresses yet."));
        assert!(keys(&r).contains(&"server.masked.new=New masked address".to_string()));
        // a delete that could not be confirmed is not offered again before a fresh read
        let c = masked_page(1);
        { let mut k = c.lock().unwrap_or_else(|e| e.into_inner()); k.masked_needs_refresh = true; k.masked_open = "m0".into(); }
        assert!(!keys(&rows("security", &c, &crate::settings::Settings::with_prefs(Default::default())).unwrap()).iter().any(|x| x.starts_with("server.masked.delete:")));
        assert!(button("server.masked.delete:m0", &c).is_none());
    }

    /// A masked-address server: its set answers `set` (None: the connection fails), its query
    /// fails (the list cannot be read again).
    fn masked_server(set: Option<Value>) -> Client {
        let mut c = Client::fake("https://mail.example.test", "A", &["urn:ietf:params:jmap:core"], move |calls| {
            let m = calls[0][0].as_str().unwrap_or("");
            match (&set, m) {
                (Some(set), "x:MaskedEmail/set") => Ok(vec![json!([m, set, calls[0][2]])]),
                _ => Err("Connection closed".into()),
            }
        });
        c.session["accounts"] = json!({"A": {"accountCapabilities": {"urn:stalwart:jmap": {}}}});
        c
    }

    fn security_rows(c: &Shared) -> Vec<SettingRow> {
        rows("security", c, &crate::settings::Settings::with_prefs(Default::default())).unwrap()
    }

    /// Code review round 3 (H, #118): a description save that fails is the write's failure (never
    /// "saved"), and the typed text stays unsaved and on the page, also when the list then cannot
    /// be read again (cleared) or the server refused editing, until a confirmed save or a discard.
    #[test]
    fn a_failed_masked_description_save_keeps_the_draft_unsaved_and_shown() {
        let unsaved = |c: &Shared| unsaved_forms(c).iter().any(|f| f.save == MASKED_SAVE);
        // the connection fails, then the list read again fails too
        let server = masked_server(None);
        let c = masked_page(3);
        c.lock().unwrap().owner = server.state_key();
        button("server.masked.open:m0", &c);
        edit("server.masked.desc", &json!("Groceries"), &c);
        assert!(unsaved(&c));
        let job = button(MASKED_SAVE, &c).expect("a save job");
        assert!(!unsaved(&c), "on its way: its answer decides");
        assert!(button("server.masked.open:m1", &c).is_none() && c.lock().unwrap().masked_open == "m0", "stays open for the answer");
        let r = job(&server, &c);
        assert_eq!(r, Err("The change could not be confirmed. Refresh the list before trying again.".to_string()));
        assert!(unsaved(&c), "a failed save is not a save");
        load_masked(&server, &c);
        {
            let k = c.lock().unwrap();
            assert!(k.masked.is_empty() && k.masked_state == 4, "the list could not be read again");
        }
        assert!(unsaved(&c), "a failed read of the list does not drop it");
        let typed = security_rows(&c).into_iter().find(|r| r.key == "server.masked.desc").expect("the draft is shown");
        assert_eq!(typed.text, "Groceries");
        // its Save again cannot reach the address: a failure, not a silent success
        let again = button(MASKED_SAVE, &c).expect("a save job");
        assert!(again(&server, &c).is_err());
        assert!(unsaved(&c));
        discard_form(&c, MASKED_SAVE);
        assert!(!unsaved(&c), "discarded");

        // the server refuses editing: still unsaved and shown; its Save has nothing to send
        let refused = json!({"accountId": "A", "notUpdated": {"m0": {"type": "forbidden"}}});
        let server = masked_server(Some(refused));
        let c = masked_page(3);
        c.lock().unwrap().owner = server.state_key();
        button("server.masked.open:m0", &c);
        edit("server.masked.desc", &json!("Groceries"), &c);
        let job = button(MASKED_SAVE, &c).expect("a save job");
        assert!(job(&server, &c).is_err());
        assert!(c.lock().unwrap().masked_no_update);
        assert!(unsaved(&c), "refused: not saved");
        let typed = security_rows(&c).into_iter().find(|r| r.key == "server.masked.desc").expect("the draft is shown");
        assert_eq!(typed.text, "Groceries");
        assert!(button(MASKED_SAVE, &c).is_none(), "nothing to send");
        assert!(unsaved(&c));
        discard_form(&c, MASKED_SAVE);
        assert!(!unsaved(&c));
        assert!(security_rows(&c).iter().all(|r| r.key != "server.masked.desc"), "discarded: read-only again");

        // a save that went through: saved, and no longer unsaved after the list is read again
        let server = masked_server(Some(json!({"accountId": "A", "updated": {"m0": null}})));
        let c = masked_page(3);
        c.lock().unwrap().owner = server.state_key();
        button("server.masked.open:m0", &c);
        edit("server.masked.desc", &json!("Groceries"), &c);
        let job = button(MASKED_SAVE, &c).expect("a save job");
        assert_eq!(job(&server, &c), Ok(()));
        assert!(!unsaved(&c));
        load_masked(&server, &c);
        assert!(!unsaved(&c), "confirmed: the failed read after it does not bring it back");
    }

    /// Flows F1 (round 3): another change on its way (Enable or Disable) is no save of the typed
    /// description: it stays unsaved, so opening another address asks. Typing more during its own
    /// save is unsaved too.
    #[test]
    fn a_toggle_on_its_way_does_not_hide_a_typed_description() {
        let c = masked_page(3);
        button("server.masked.open:m0", &c);
        edit("server.masked.desc", &json!("Groceries"), &c);
        let _toggle = button("server.masked.toggle:m0", &c).expect("a toggle job");
        assert!(c.lock().unwrap().masked_busy);
        assert!(unsaved_forms(&c).iter().any(|f| f.save == MASKED_SAVE), "the toggle sends no description");
        assert_eq!(form_replaced_by(&c, "server.masked.open:m1"), Some((crate::settings::page::SECURITY, MASKED_SAVE)));
        let c = masked_page(3);
        button("server.masked.open:m0", &c);
        edit("server.masked.desc", &json!("Groceries"), &c);
        let _save = button(MASKED_SAVE, &c).expect("a save job");
        assert!(unsaved_forms(&c).is_empty());
        edit("server.masked.desc", &json!("Groceries and more"), &c);
        assert!(unsaved_forms(&c).iter().any(|f| f.save == MASKED_SAVE), "typed after the save started");
    }

    /// Flows F1 (round 3): New masked address's Cancel with a Website or Description typed asks
    /// the shared question (as New address book does); its Save creates, its Discard empties it.
    #[test]
    fn new_masked_address_cancel_asks_when_typed() {
        let c = masked_page(1);
        button("server.masked.new", &c);
        assert_eq!(form_replaced_by(&c, "server.masked.cancel"), None, "nothing typed: closes at once");
        edit("server.masked.newsite", &json!("shop.example"), &c);
        assert_eq!(form_replaced_by(&c, "server.masked.cancel"), Some((crate::settings::page::SECURITY, MASKED_CREATE)));
        assert!(press_closes_form(&c, "server.masked.cancel"));
        assert!(unsaved_forms(&c).iter().any(|f| f.save == MASKED_CREATE && f.label == "New masked address"));
        // the question's Save is the confirmation: it creates
        let _create = button(MASKED_CREATE, &c).expect("the create job");
        {
            let k = c.lock().unwrap();
            assert!(k.masked_busy && k.masked_creating);
        }
        assert!(unsaved_forms(&c).is_empty(), "on its way");
        // Discard empties the form; the Cancel pressed after closes it
        let c = masked_page(1);
        button("server.masked.new", &c);
        edit("server.masked.newdesc", &json!("Newsletter"), &c);
        discard_form(&c, MASKED_CREATE);
        assert!(unsaved_forms(&c).is_empty());
        button("server.masked.cancel", &c);
        assert!(!c.lock().unwrap().masked_create_open);
    }

    #[test]
    fn closing_settings_keeps_a_waiting_out_of_office_edit_and_an_account_change_drops_it() {
        let mut k = vac_cache(true, "typed");
        k.vac_reply_dirty = true;
        k.sec.epoch = 4;
        let shared: Shared = Arc::new(Mutex::new(k));
        reset(&shared);
        {
            let k = shared.lock().unwrap();
            assert!(k.vac_reply_dirty && vac_current(&k));
            assert_eq!(k.vacation.as_ref().unwrap()["textBody"], "typed");
            assert_eq!(k.sec.epoch, 5);
        }
        set_account(&shared, &key_of("B"));
        let k = shared.lock().unwrap();
        assert!(k.vacation.is_none() && !k.vac_reply_dirty);
    }

    fn vac_cache(on: bool, text: &str) -> Cache {
        let mut k = Cache::default();
        k.vacation = Some(json!({"isEnabled": on, "subject": "Away", "textBody": text, "htmlBody": null, "fromDate": null, "toDate": null}));
        k.vac_saved = Some(reply_of(k.vacation.as_ref().unwrap(), on));
        k.account = key_of("A");
        k.vac_account = key_of("A");
        k
    }

    /// The calls a fake server got: (method, arguments).
    type Log = Arc<Mutex<Vec<(String, Value)>>>;

    /// A client of account `acc` whose server answers from `answer` (method, arguments) and logs every call.
    fn fake(acc: &str, log: &Log, answer: impl Fn(&str, &Value) -> Value + Send + Sync + 'static) -> Client {
        let log = log.clone();
        Client::fake("https://mail.example.test", acc, &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:vacationresponse"], move |calls| {
            Ok(calls.as_array().unwrap().iter().map(|c| {
                let m = c[0].as_str().unwrap_or("").to_string();
                log.lock().unwrap_or_else(|e| e.into_inner()).push((m.clone(), c[1].clone()));
                json!([m, answer(&m, &c[1]), c[2]])
            }).collect())
        })
    }

    /// The usual answers: the set succeeds, the get returns `server`.
    fn server(server: Value) -> impl Fn(&str, &Value) -> Value + Send + Sync + 'static {
        move |m, _| match m {
            "VacationResponse/set" => json!({"updated": {"singleton": null}}),
            "VacationResponse/get" => json!({"list": [server.clone()]}),
            "Identity/get" => json!({"list": [{"id": "i1", "email": "ann@example.test"}]}),
            _ => json!({}),
        }
    }

    fn key_of(acc: &str) -> String { fake(acc, &Log::default(), |_, _| json!({})).state_key() }

    fn sets(log: &Log) -> Vec<Value> { log.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(m, _)| m == "VacationResponse/set").map(|(_, a)| a.clone()).collect() }

    #[test]
    fn folder_settings_drop_late_reads_and_show_only_the_current_accounts_appearance() {
        use crate::folders::{with_appearance_map, KEY_COUNT_MODES, KEY_ICONS};
        let cache = Shared::default();
        let a = fake("A", &Log::default(), |_, _| json!({"list": [{"id": "a", "name": "Folder A"}]}));
        let b = fake("B", &Log::default(), |_, _| json!({"list": [{"id": "a", "name": "Folder B"}]}));
        let a_key = a.state_key();
        let b_key = b.state_key();
        let icons = with_appearance_map(None, &a_key, json!({"a": "Star"}));
        let counts = with_appearance_map(None, &a_key, json!({"a": "none"}));
        let prefs = crate::settings::Settings::with_prefs([
            (KEY_ICONS.into(), with_appearance_map(Some(&icons), &b_key, json!({"a": "Heart"}))),
            (KEY_COUNT_MODES.into(), with_appearance_map(Some(&counts), &b_key, json!({"a": "all"}))),
        ].into_iter().collect());
        let value = |key| rows("organize", &cache, &prefs).unwrap().into_iter().find(|r| r.key == key).map(|r| r.text);
        set_account(&cache, &a_key);
        load("organize", &a, &cache);
        assert_eq!(value("folder.icon:a"), Some("Star".into()));
        assert_eq!(value("folder.counter:a"), Some("No counter".into()));
        set_account(&cache, &b_key);
        assert_eq!(value("folder.icon:a"), None);
        load("organize", &a, &cache);
        assert_eq!(value("folder.icon:a"), None);
        load("organize", &b, &cache);
        assert_eq!(value("folder.icon:a"), Some("Heart".into()));
        assert_eq!(value("folder.counter:a"), Some("Unread and total".into()));
    }

    #[test]
    fn out_of_office_shows_its_rows_while_a_filter_editor_is_open() {
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "Away until Monday")));
        {
            let mut k = shared.lock().unwrap();
            k.filters_loaded = true;
            crate::rule_settings::press(&mut k, "new", vec![]);
            assert!(k.rule_editor.is_some());
        }
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(rows("vacation", &shared, &prefs).unwrap().iter().any(|r| r.key.as_str() == "server.vacation.textBody"));
    }

    #[test]
    fn filters_show_the_server_rules_read_only_or_say_why_not() {
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "Away")));
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        let labels = |s: &Shared| rows("filters", s, &prefs).unwrap().iter().map(|r| (r.label.to_string(), r.desc.to_string(), r.kind.to_string())).collect::<Vec<_>>();
        {
            let mut k = shared.lock().unwrap();
            k.filters_loaded = true;
            k.srules_state = 3;
        }
        let l = labels(&shared);
        assert!(l.iter().any(|(a, _, k)| a == "Server rules" && k == "section"));
        assert!(l.iter().any(|(a, d, _)| a == "Not available" && d.contains("Stalwart 1.2")));
        {
            let mut k = shared.lock().unwrap();
            k.srules_state = 1;
            k.srules = vec![crate::server_rules::Rule { id: "r1".into(), name: "From Outlook".into(), enabled: false, position: 0, when: "From contains \u{201C}x\u{201D}".into(), then: "Delete".into() }];
        }
        let l = labels(&shared);
        let r = l.iter().find(|(a, _, _)| a == "From Outlook (off)").unwrap();
        assert_eq!(r.1, "When From contains \u{201C}x\u{201D}. Then Delete.");
        assert_eq!(r.2, "value");
        // another account: the rules go with the rest
        set_account(&shared, "other");
        assert!(shared.lock().unwrap().srules.is_empty());
    }

    #[test]
    fn another_accounts_reply_is_never_shown_edited_or_sent() {
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "Away until Monday")));
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(rows("vacation", &shared, &prefs).unwrap().iter().any(|r| r.key.as_str() == "server.vacation.textBody"));
        // switched to B: A's reply is gone at once, the page waits for B's
        set_account(&shared, &key_of("B"));
        let r = rows("vacation", &shared, &prefs).unwrap();
        assert!(r.iter().any(|r| r.label.as_str() == "Loading…") && !r.iter().any(|r| r.key.as_str() == "server.vacation.textBody"));
        assert_eq!(apply_edit("isEnabled", &json!(true), &mut shared.lock().unwrap_or_else(|e| e.into_inner())), Edit::Local);
        // A's data back in the cache (a load that finished late) still is not B's
        { let mut k = shared.lock().unwrap_or_else(|e| e.into_inner()); let a = vac_cache(false, "A's"); k.vacation = a.vacation; k.vac_account = key_of("A"); k.vac_reply_dirty = true; }
        assert!(rows("vacation", &shared, &prefs).unwrap().iter().any(|r| r.label.as_str() == "Loading…"));
        assert_eq!(apply_edit("textBody", &json!("x"), &mut shared.lock().unwrap_or_else(|e| e.into_inner())), Edit::Local);
        // a write for B with the cache holding A's: nothing is sent
        let log = Log::default();
        let b = fake("B", &log, server(json!({})));
        assert_eq!(vacation_run(&b, &shared), Err(OTHER_ACCOUNT.into()));
        assert!(log.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
        // a write for A after the switch: nothing is sent either
        let a = fake("A", &log, server(json!({})));
        assert!(vacation_run(&a, &shared).is_err());
        assert!(log.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
    }

    #[test]
    fn a_load_or_save_of_the_account_before_writes_nothing_back() {
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
        // A's save is under way when the user switches to B (set_account runs while the request is out)
        let log = Log::default();
        let sh = shared.clone();
        let b_key = key_of("B");
        let a = fake("A", &log, move |m, _| {
            if m == "VacationResponse/set" { set_account(&sh, &b_key); }
            json!({"updated": {"singleton": null}})
        });
        assert_eq!(apply_edit("isEnabled", &json!(false), &mut shared.lock().unwrap_or_else(|e| e.into_inner())), Edit::Save);
        assert_eq!(apply_edit("textBody", &json!("Back on Monday"), &mut shared.lock().unwrap_or_else(|e| e.into_inner())), Edit::Save);
        assert!(vacation_run(&a, &shared).is_ok());
        assert_eq!(sets(&log).len(), 1);
        {
            let k = shared.lock().unwrap_or_else(|e| e.into_inner());
            assert!(k.vacation.is_none() && k.vac_saved.is_none() && k.vac_account.is_empty(), "A's save wrote into B's page");
        }
        // B's page loads; then A's late load finishes: B's stays
        let b = fake("B", &Log::default(), server(json!({"isEnabled": true, "subject": "B away", "textBody": "B", "fromDate": null, "toDate": null})));
        load("vacation", &b, &shared);
        let a = fake("A", &Log::default(), server(json!({"isEnabled": false, "subject": "A", "textBody": "A", "fromDate": null, "toDate": null})));
        load("vacation", &a, &shared);
        let k = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(k.vac_account, key_of("B"));
        assert_eq!(k.vacation.as_ref().unwrap()["subject"], "B away");
        assert_eq!(k.vac_saved.as_ref().map(|s| s.is_enabled), Some(true));
    }

    #[test]
    fn a_switch_made_while_the_message_was_typed_is_saved_with_it_by_the_guard() {
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "Old message")));
        assert!(edit_vacation("textBody", &json!("Back on Monday"), &mut shared.lock().unwrap(), shared.clone()).is_none());
        assert_eq!(unsaved_forms(&shared)[0].save, "server.vacation.saveMessage");
        // the switch waits for the message
        assert!(edit_vacation("isEnabled", &json!(true), &mut shared.lock().unwrap(), shared.clone()).is_some());
        let forms = unsaved_forms(&shared);
        assert_eq!(forms.iter().map(|f| f.save).collect::<Vec<_>>(), ["server.vacation.saveAndSwitch"], "the page's own Save for both");
        let log = Log::default();
        let c = fake("A", &log, server(json!({})));
        button(forms[0].save, &shared).expect("the Save")(&c, &shared).unwrap();
        let s = sets(&log);
        assert_eq!(s[0]["update"]["singleton"]["isEnabled"], true, "the switch went with the message");
        assert_eq!(s[0]["update"]["singleton"]["textBody"], "Back on Monday");
        assert!(!unsaved(&shared));
    }

    #[test]
    fn a_reply_change_not_written_counts_as_unsaved_until_written_or_discarded() {
        // a change the server refused waits
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "Back on Monday")));
        let refusing = fake("A", &Log::default(), |m, _| match m {
            "VacationResponse/set" => json!({"notUpdated": {"singleton": {"type": "invalidProperties", "description": "No"}}}),
            "VacationResponse/get" => json!({"list": [{"id": "singleton", "isEnabled": false, "subject": "Away", "textBody": "Back on Monday", "htmlBody": null, "fromDate": null, "toDate": null}]}),
            _ => json!({}),
        });
        let job = edit("server.vacation.fromDate", &json!("2026-10-02"), &shared).expect("the write");
        assert!(!unsaved(&shared), "queued, not refused yet");
        assert!(job(&refusing).is_err());
        let forms = unsaved_forms(&shared);
        assert_eq!(forms.iter().map(|f| f.save).collect::<Vec<_>>(), ["server.vacation.retry"], "the guard sees it");
        // its Save writes it again: still refused, still unsaved
        assert!(button(forms[0].save, &shared).expect("the Save")(&refusing, &shared).is_err());
        assert!(unsaved(&shared));
        // Discard drops it: the page reads the server again
        discard_unsaved(&shared);
        assert!(!unsaved(&shared) && shared.lock().unwrap().vacation.is_none());
        let log = Log::default();
        let c = fake("A", &log, server(json!({})));
        // a change whose write is only queued is not counted; one left waiting is, and the
        // guard's Save writes it
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "Back on Monday")));
        shared.lock().unwrap().vac_reply_dirty = true;
        assert!(!unsaved(&shared), "its write is on its way");
        shared.lock().unwrap().vac_reply_waits = true;
        assert!(unsaved(&shared));
        button(unsaved_forms(&shared)[0].save, &shared).expect("the Save")(&c, &shared).unwrap();
        assert!(!unsaved(&shared), "written");
        assert!(!sets(&log).is_empty());
    }

    #[test]
    fn the_block_switch_and_a_refusal_leave_the_reply_draft_unsaved() {
        for what in ["block", "forwardEnabled", "fromDate", "isEnabled"] {
            let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "Old message")));
            {
                let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
                let v = k.vacation.as_mut().unwrap();
                v["fromDate"] = json!("2026-10-01T00:00:00.000Z");
                v["toDate"] = json!("2026-10-08T00:00:00.000Z");
                k.vac_saved = Some(reply_of(v, false));
            }
            assert!(edit_vacation("textBody", &json!("Back on Monday"), &mut shared.lock().unwrap_or_else(|e| e.into_inner()), shared.clone()).is_none());
            let value = if what == "fromDate" { json!("2026-10-02") } else { json!(true) };
            let job = edit_vacation(what, &value, &mut shared.lock().unwrap(), shared.clone()).expect("a refusal");
            let log = Log::default();
            let c = fake("A", &log, server(json!({})));
            assert_eq!(job(&c), Err(VACATION_DRAFT_FIRST.into()));
            for action in ["forwardSave", "retry"] {
                assert_eq!(button(&format!("server.vacation.{action}"), &shared).unwrap()(&c, &shared), Err(VACATION_DRAFT_FIRST.into()));
            }
            assert!(sets(&log).is_empty());
            let action = if what == "isEnabled" { "saveAndSwitch" } else { "saveMessage" };
            button(&format!("server.vacation.{action}"), &shared).expect("explicit save")(&c, &shared).unwrap();
            let s = sets(&log);
            assert_eq!(s.len(), 1);
            assert_eq!(s[0]["update"]["singleton"]["textBody"], "Back on Monday");
            if what == "isEnabled" { assert_eq!(s[0]["update"]["singleton"]["isEnabled"], true); }
            assert!(!shared.lock().unwrap_or_else(|e| e.into_inner()).vac_reply_dirty);
        }
    }

    #[test]
    fn the_message_and_the_address_form_count_as_unsaved_until_their_save_runs() {
        // the out-of-office message: typed (an editor's Done puts it here), unsaved until sent
        let shared: Shared = Arc::new(Mutex::new(vac_cache(true, "Old message")));
        assert!(!unsaved(&shared));
        assert!(edit("server.vacation.subject", &json!("Back Monday"), &shared).is_none(), "the message waits for its Save");
        assert!(edit("server.vacation.textBody", &json!("Back on Monday"), &shared).is_none());
        let forms = unsaved_forms(&shared);
        assert_eq!(forms.iter().map(|f| (f.page, f.save)).collect::<Vec<_>>(), [(crate::settings::page::VACATION, "server.vacation.saveMessage")]);
        let log = Log::default();
        let c = fake("A", &log, server(json!({})));
        button(forms[0].save, &shared).expect("the message's Save")(&c, &shared).unwrap();
        assert_eq!(sets(&log).len(), 1);
        assert_eq!(sets(&log)[0]["update"]["singleton"]["subject"], "Back Monday");
        assert!(!unsaved(&shared), "sent: nothing left to save");
        // Discard drops a typed message; another account's never counts
        edit("server.vacation.subject", &json!("Typed"), &shared);
        assert!(unsaved(&shared));
        discard_unsaved(&shared);
        assert!(!unsaved(&shared));
        assert_eq!(shared.lock().unwrap().vacation.as_ref().unwrap()["subject"], "Back Monday");
        edit("server.vacation.subject", &json!("Typed"), &shared);
        set_account(&shared, &key_of("B"));
        assert!(!unsaved(&shared));

        // the address form: open and unchanged is nothing; typed is unsaved until its Save goes
        let ids = demo_identities();
        button("server.ident.edit:i2", &ids);
        assert!(!unsaved(&ids));
        edit("server.ident.f.name", &json!("Robin (desk)"), &ids);
        assert_eq!(unsaved_forms(&ids).iter().map(|f| (f.page, f.save)).collect::<Vec<_>>(), [(crate::settings::page::ACCOUNT, "server.ident.save")]);
        let job = button("server.ident.save", &ids).expect("the form's Save");
        assert!(!unsaved(&ids), "a save on its way is not counted");
        // refused (here: it reached another account's session): unsaved again, the error on the form
        assert!(job(&fake("A", &Log::default(), |_, _| json!({})), &ids).is_err());
        assert!(unsaved(&ids));
        assert!(!ids.lock().unwrap().id_form.as_ref().unwrap().error.is_empty());
        discard_unsaved(&ids);
        assert!(!unsaved(&ids) && ids.lock().unwrap().id_form.is_none());
    }

    #[test]
    fn an_email_template_counts_as_unsaved_until_its_save_answers() {
        let shared: Shared = Arc::new(Mutex::new(Cache::default()));
        let forms = |sh: &Shared| unsaved_forms(sh).iter().map(|f| (f.page, f.save)).collect::<Vec<_>>();
        // the form opened and empty is nothing; typed, it is
        assert!(button("server.tpl.new", &shared).is_none());
        assert!(!unsaved(&shared));
        edit("server.tpl.name", &json!("Weekly"), &shared);
        edit("server.tpl.body", &json!("Hello"), &shared);
        assert_eq!(forms(&shared), [(crate::settings::page::COMPOSING, "server.tpl.create")]);
        // its Save on its way is not counted; refused, it counts again with the reason on the form
        let job = button("server.tpl.create", &shared).expect("the template's Save");
        assert!(!unsaved(&shared), "a save on its way is not counted");
        assert!(job(&fake("A", &Log::default(), |_, _| json!({})), &shared).is_err(), "no metadata here");
        assert_eq!(forms(&shared), [(crate::settings::page::COMPOSING, "server.tpl.create")]);
        assert!(!shared.lock().unwrap().tpl_error.is_empty());
        // saved: the form closes, nothing left
        let log = Log::default();
        let c = fake_with("A", &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:metadata"], &log, |m, _| match m {
            "Mailbox/get" => json!({"list": [{"id": "mb1", "name": "Inbox", "role": "inbox"}]}),
            "Mailbox/set" => json!({"updated": {"mb1": null}}),
            _ => json!({}),
        });
        button("server.tpl.create", &shared).expect("the template's Save")(&c, &shared).unwrap();
        assert!(log.lock().unwrap().iter().any(|(m, _)| m == "Mailbox/set"));
        assert!(!unsaved(&shared));
        // the window's step once the page was read again: nothing typed, it closes
        assert!(settle_template_save(&shared, false));
        assert!(!shared.lock().unwrap().tpl_open && !unsaved(&shared));
        // an edit opened unchanged is nothing; typed into, Discard drops it and closes the form
        shared.lock().unwrap().templates = vec![json!({"id": "t1", "name": "Weekly", "subject": "Status", "body": "Hello"})];
        button("server.tpl.edit:t1", &shared);
        assert!(!unsaved(&shared));
        edit("server.tpl.subject", &json!("Status (draft)"), &shared);
        assert!(unsaved(&shared));
        discard_unsaved(&shared);
        assert!(!unsaved(&shared));
        {
            let k = shared.lock().unwrap();
            assert!(k.tpl_edit.is_empty() && k.tpl_subject.is_empty());
        }
        // a Save whose job never runs does not hide typing after it, nor outlive an account change
        button("server.tpl.new", &shared);
        edit("server.tpl.name", &json!("Draft"), &shared);
        let dropped = button("server.tpl.create", &shared).expect("the template's Save");
        assert!(!unsaved(&shared), "on its way");
        drop(dropped);
        assert!(unsaved(&shared), "a Save that never ran leaves its typing unsaved (review S4)");
        assert!(button("server.tpl.create", &shared).is_some(), "and it can be saved again");
        edit("server.tpl.body", &json!("More"), &shared);
        assert!(unsaved(&shared), "typed after the Save: not carried by it");
        let _on_its_way = button("server.tpl.create", &shared).expect("the template's Save");
        set_account(&shared, "B");
        assert_eq!(shared.lock().unwrap().tpl_saving, None);
        // recipients stored as the form cannot show them one to one (a comma in a name, spaces) are
        // not typing: the template opened untouched is nothing to save
        shared.lock().unwrap().templates = vec![json!({"id": "t2", "name": "Team", "subject": "", "body": "",
            "defaultRecipients": {"to": ["Smith, Ann <ann@example.test>", "  bob@example.test "], "cc": [], "bcc": []}})];
        button("server.tpl.edit:t2", &shared);
        assert!(!unsaved(&shared));
        edit("server.tpl.cc", &json!("cat@example.test"), &shared);
        assert!(unsaved(&shared));
    }

    #[test]
    fn backlog_refused_keep_copy_is_unsaved_even_with_the_old_address() {
        let mut k = vac_cache(false, "x");
        let stored = json!({"enabled":true,"to":"old@example.test","keepCopy":false});
        k.vac_filters = Some(crate::vacation::Filters { forward_available:true, forward:Some(stored), ..Default::default() });
        k.fwd_enabled = true;
        k.fwd_to = "old@example.test".into();
        k.fwd_typed = true;
        k.fwd_waits = true;
        k.vac_forward_dirty = true;
        k.fwd_keep = true;
        assert!(fwd_unsaved(&k));
        k.fwd_keep = false;
        assert!(!fwd_unsaved(&k));
    }

    #[test]
    fn a_typed_forwarding_address_counts_as_unsaved_until_stored_or_discarded() {
        let stored = json!({"enabled": true, "to": "old@example.test", "keepCopy": false});
        let page = || {
            let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
            {
                let mut k = shared.lock().unwrap();
                k.vac_filters = Some(crate::vacation::Filters { forward_available: true, forward: Some(stored.clone()), ..Default::default() });
                (k.fwd_enabled, k.fwd_to) = (true, "old@example.test".into());
            }
            shared
        };
        let forms = |sh: &Shared| unsaved_forms(sh).iter().map(|f| (f.page, f.save)).collect::<Vec<_>>();
        let shared = page();
        assert!(!unsaved(&shared));
        assert!(edit("server.vacation.forwardTo", &json!("new@example.test"), &shared).is_none(), "the address waits for its Save");
        assert_eq!(forms(&shared), [(crate::settings::page::VACATION, "server.vacation.forwardSave")]);
        // typed back to the stored one: nothing to save
        edit("server.vacation.forwardTo", &json!("old@example.test"), &shared);
        assert!(!unsaved(&shared));
        // Discard: the field shows the stored address again
        edit("server.vacation.forwardTo", &json!("new@example.test"), &shared);
        discard_unsaved(&shared);
        {
            let k = shared.lock().unwrap();
            assert_eq!(k.fwd_to, "old@example.test");
            assert!(!k.fwd_typed && k.vacation.is_some());
        }
        assert!(!unsaved(&shared));
        // with the message typed too, the guard presses the message's Save first, then this one
        edit("server.vacation.forwardTo", &json!("new@example.test"), &shared);
        edit("server.vacation.subject", &json!("Back Monday"), &shared);
        assert_eq!(forms(&shared).iter().map(|f| f.1).collect::<Vec<_>>(), ["server.vacation.saveMessage", "server.vacation.forwardSave"]);
        for save in ["server.vacation.saveMessage", "server.vacation.forwardSave"] { assert!(button(save, &shared).is_some()); }
        assert!(!unsaved(&shared), "both on their way");
        // a write that fails leaves it waiting, counted again; Discard then reads the server again
        let shared = page();
        edit("server.vacation.forwardTo", &json!("new@example.test"), &shared);
        let job = button("server.vacation.forwardSave", &shared).expect("Save forwarding");
        assert!(!unsaved(&shared), "a save on its way is not counted");
        let script = crate::sieve::generate_meta(&json!({"version": 1, "rules": [], "vacationForward": stored}), "", &[]);
        let c = fake_with("A", &SIEVE_CAPS, &Log::default(), sieve_server(script, json!({"isEnabled": false, "subject": "Away", "textBody": "x"})));
        assert!(job(&c, &shared).is_err(), "the fake takes no filters write");
        assert_eq!(forms(&shared), [(crate::settings::page::VACATION, "server.vacation.forwardSave")]);
        discard_unsaved(&shared);
        assert!(!unsaved(&shared) && shared.lock().unwrap().vacation.is_none());
        // an unusable address refuses a forwarding change (Keep in inbox): what is typed next still counts
        let shared = page();
        edit("server.vacation.forwardTo", &json!("abc"), &shared);
        let job = edit("server.vacation.forwardKeep", &json!(true), &shared).expect("the keep switch writes");
        assert!(job(&fake("A", &Log::default(), |_, _| json!({}))).is_err(), "no usable address");
        edit("server.vacation.forwardTo", &json!("new@example.test"), &shared);
        assert_eq!(forms(&shared), [(crate::settings::page::VACATION, "server.vacation.forwardSave")]);
        discard_unsaved(&shared);
        assert!(!unsaved(&shared));
        // nothing stored and forwarding off: Save forwarding keeps no address, so it is not asked about
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
        shared.lock().unwrap().vac_filters = Some(crate::vacation::Filters { forward_available: true, ..Default::default() });
        edit("server.vacation.forwardTo", &json!("ann@example.test"), &shared);
        assert!(!unsaved(&shared));
    }

    #[test]
    fn a_refused_or_failed_write_keeps_what_is_typed() {
        // forwarding switched on, then its address made unusable: the forwarding waits, the reply
        // still goes out (a half-typed address never holds back the rest)
        let make = || {
            let mut k = vac_cache(false, "x");
            k.vac_filters = Some(crate::vacation::Filters { forward_available: true, ..Default::default() });
            k.fwd_to = "ann@example.test".into();
            assert_eq!(apply_edit("forwardEnabled", &json!(true), &mut k), Edit::Save);
            assert_eq!(apply_edit("textBody", &json!("Back soon"), &mut k), Edit::Save);
            assert_eq!(apply_edit("forwardTo", &json!("ann@"), &mut k), Edit::Local);
            k
        };
        let mut k = make();
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert_eq!(plan.patch["textBody"], "Back soon");
        assert!(plan.forward.is_none() && plan.refused.is_some());
        assert!(!k.vac_reply_dirty && k.vac_forward_dirty);
        // the forwarding alone: refused, still waiting
        assert!(take_run_plan(&mut k).is_err());
        assert!(k.vac_forward_dirty);
        // vacation_run: the reply is written, the refusal is the error, nothing reloaded over it
        let shared: Shared = Arc::new(Mutex::new(make()));
        let log = Log::default();
        let res = vacation_run(&fake("A", &log, server(json!({"textBody": "old"}))), &shared);
        assert!(matches!(&res, Err(e) if e.contains("address")), "{res:?}");
        assert_eq!(sets(&log).len(), 1);
        assert!(!log.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(m, _)| m == "VacationResponse/get"));
        assert_eq!(shared.lock().unwrap_or_else(|e| e.into_inner()).vacation.as_ref().unwrap()["textBody"], "Back soon");
        assert!(shared.lock().unwrap_or_else(|e| e.into_inner()).vac_forward_dirty);
        assert!(vacation_run(&fake("A", &log, server(json!({}))), &shared).is_err());
        assert_eq!(sets(&log).len(), 1);
        // the server turns the write down: the text stays on the page and waits; the reload keeps it
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
        assert_eq!(apply_edit("textBody", &json!("Back soon"), &mut shared.lock().unwrap_or_else(|e| e.into_inner())), Edit::Save);
        let log = Log::default();
        let old = json!({"isEnabled": false, "subject": "Away", "textBody": "old", "fromDate": null, "toDate": null});
        let refuse = move |m: &str, a: &Value| if m == "VacationResponse/set" { json!({"notUpdated": {"singleton": {"type": "invalidProperties"}}}) } else { server(old.clone())(m, a) };
        assert!(vacation_run(&fake("A", &log, refuse), &shared).is_err());
        assert_eq!(sets(&log).len(), 1);
        assert!(log.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(m, _)| m == "VacationResponse/get"), "reloaded");
        let k = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert!(k.vac_reply_dirty);
        assert_eq!(k.vacation.as_ref().unwrap()["textBody"], "Back soon");
        assert_eq!(k.vac_saved.as_ref().map(|s| s.is_enabled), Some(false));
    }

    #[test]
    fn a_load_keeps_waiting_edits_and_typed_dates() {
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
        {
            let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
            k.vac_filters = Some(crate::vacation::Filters { forward_available: true, ..Default::default() });
            k.fwd_to = "ann@example.test".into();
            assert_eq!(apply_edit("textBody", &json!("Back soon"), &mut k), Edit::Save);
            assert_eq!(apply_edit("forwardSave", &Value::Null, &mut k), Edit::Save);
            assert_eq!(apply_edit("fromDate", &json!("2026-1"), &mut k), Edit::Local);
        }
        load("vacation", &fake("A", &Log::default(), server(json!({"isEnabled": true, "subject": "Server", "textBody": "old", "fromDate": null, "toDate": null}))), &shared);
        let k = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert!(k.vac_reply_dirty && k.vac_forward_dirty);
        assert_eq!(k.vacation.as_ref().unwrap()["textBody"], "Back soon");
        assert_eq!(k.fwd_to, "ann@example.test");
        assert_eq!(k.vac_from_txt.as_deref(), Some("2026-1"));
        // what the server has is what the next write is judged against
        assert_eq!(k.vac_saved.as_ref().map(|s| s.is_enabled), Some(true));
        drop(k);
        // with nothing waiting the page shows the server's reply
        { let mut k = shared.lock().unwrap_or_else(|e| e.into_inner()); k.vac_reply_dirty = false; k.vac_forward_dirty = false; }
        load("vacation", &fake("A", &Log::default(), server(json!({"isEnabled": false, "subject": "S2", "textBody": "new", "fromDate": null, "toDate": null}))), &shared);
        assert_eq!(shared.lock().unwrap_or_else(|e| e.into_inner()).vacation.as_ref().unwrap()["textBody"], "new");
    }

    #[test]
    fn editing_one_date_keeps_the_other_at_its_stored_instant() {
        // 2026-10-25 01:30Z is 02:30 CET, the second 02:30 of that night in Berlin; read again from
        // its text it would be the first (00:30Z)
        let berlin: crate::zone::Tz = "Europe/Berlin".parse().unwrap();
        let shown = crate::vacation::show_moment("2026-10-25T01:30:00.000Z", berlin);
        assert_eq!(shown, "2026-10-25 02:30");
        assert_eq!(crate::vacation::parse_moment(&shown, berlin).unwrap().as_deref(), Some("2026-10-25T00:30:00.000Z"));
        let mut k = vac_cache(false, "x");
        k.vacation.as_mut().unwrap()["fromDate"] = json!("2026-10-25T01:30:00.000Z");
        k.vacation.as_mut().unwrap()["toDate"] = json!("2026-10-30T00:00:00.000Z");
        assert_eq!(apply_edit_in("toDate", &json!("2026-10-31"), &mut k, berlin), Edit::Save);
        let v = k.vacation.as_ref().unwrap();
        assert_eq!(v["fromDate"], "2026-10-25T01:30:00.000Z");
        assert_eq!(v["toDate"], "2026-10-30T23:00:00.000Z");
    }

    #[test]
    fn typed_text_and_the_switch_go_out_together() {
        // the switch's timer replaces the text's, so the one write has to carry both
        let mut k = vac_cache(false, "");
        assert_eq!(apply_edit("textBody", &json!("Back on Monday\n\nAnn"), &mut k), Edit::Save);
        assert_eq!(apply_edit("isEnabled", &json!(true), &mut k), Edit::Save);
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert_eq!(plan.patch["isEnabled"], true);
        assert_eq!(plan.patch["textBody"], "Back on Monday\n\nAnn");
        assert_eq!(plan.patch["htmlBody"], "<p>Back on Monday</p><p>Ann</p>");
        assert!(plan.touches_filters && plan.after.is_enabled);
        // nothing is left waiting
        assert!(take_run_plan(&mut k).unwrap().is_none());
    }

    #[test]
    fn an_empty_message_cannot_be_switched_on_or_left_empty_while_on() {
        let mut k = vac_cache(false, "");
        assert!(matches!(apply_edit("isEnabled", &json!(true), &mut k), Edit::Refuse(m) if m.contains("message")));
        assert_eq!(k.vacation.as_ref().unwrap()["isEnabled"], false);
        // the page shows the reply on although the server says off (the filters include): clearing the text is refused
        let mut k = vac_cache(true, "Away");
        assert!(matches!(apply_edit("textBody", &json!("  "), &mut k), Edit::Refuse(_)));
        assert_eq!(k.vacation.as_ref().unwrap()["textBody"], "Away");
        assert!(matches!(apply_edit("subject", &json!("s".repeat(600)), &mut k), Edit::Refuse(m) if m.contains("subject")));
    }

    #[test]
    fn html_typed_in_the_html_field_is_cleaned_and_the_text_follows() {
        let mut k = vac_cache(false, "old");
        assert_eq!(apply_edit("htmlBody", &json!("<p>Hi</p><script>x</script><p onclick=\"y\">there</p>"), &mut k), Edit::Save);
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert_eq!(plan.patch["htmlBody"], "<p>Hi</p><p>there</p>");
        assert_eq!(plan.patch["textBody"], "Hi\n\nthere");
        // emptying the HTML field removes the formatted version only
        assert_eq!(apply_edit("htmlBody", &json!(""), &mut k), Edit::Save);
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert_eq!(plan.patch["htmlBody"], Value::Null);
        assert_eq!(plan.patch["textBody"], "Hi\n\nthere");
    }

    #[test]
    fn from_and_until_are_checked_against_each_other() {
        let mut k = vac_cache(false, "x");
        // not a date yet: kept in the field, nothing to save
        assert_eq!(apply_edit("fromDate", &json!("2026-1"), &mut k), Edit::Local);
        assert_eq!(apply_edit("fromDate", &json!("2026-10-10"), &mut k), Edit::Save);
        // an end before the saved start waits, marked unsaved; once both are typed and still inverted the
        // edit is refused and the typed dates are dropped (the page redraws from the cache)
        assert_eq!(apply_edit("toDate", &json!("2026-10-05"), &mut k), Edit::Local);
        assert!(k.vac_to_txt.is_some());
        assert!(matches!(apply_edit("fromDate", &json!("2026-10-20"), &mut k), Edit::Refuse(m) if m.contains("after the start")));
        assert!(k.vac_from_txt.is_none() && k.vac_to_txt.is_none());
        assert_eq!(k.vacation.as_ref().unwrap()["toDate"], Value::Null);
        // both typed before either was saved: judged by what is typed, not by the old stored value
        let mut k = vac_cache(false, "x");
        k.vacation.as_mut().unwrap()["fromDate"] = json!("2026-01-01T00:00:00.000Z");
        k.vacation.as_mut().unwrap()["toDate"] = json!("2026-01-02T00:00:00.000Z");
        assert_eq!(apply_edit("fromDate", &json!("2026-12-01"), &mut k), Edit::Local); // waits for the end to match
        assert_eq!(k.vacation.as_ref().unwrap()["fromDate"], "2026-01-01T00:00:00.000Z");
        assert_eq!(apply_edit("toDate", &json!("2026-12-10"), &mut k), Edit::Save);
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        let (f, t) = (plan.patch["fromDate"].as_str().unwrap().to_string(), plan.patch["toDate"].as_str().unwrap().to_string());
        assert!(f < t && f.starts_with("2026-1") && t.starts_with("2026-12"), "{f} {t}");
        assert!(!k.vac_from_pending && !k.vac_to_pending);
    }

    #[test]
    fn the_forward_address_is_saved_only_on_request() {
        let mut k = vac_cache(false, "x");
        k.vac_filters = Some(crate::vacation::Filters { forward_available: true, ..Default::default() });
        // typing never writes, whatever the text is
        for t in ["a", "ann@", "ann@example", "ann@example.te", "ann@example.test"] {
            assert_eq!(apply_edit("forwardTo", &json!(t), &mut k), Edit::Local);
            assert!(!k.vac_forward_dirty);
        }
        assert!(!forward_usable("ann@example") && !forward_usable("ann@") && forward_usable("ann@example.test"));
        // switching it on with no usable address is refused
        k.fwd_to = "ann@example".into();
        assert!(matches!(apply_edit("forwardEnabled", &json!(true), &mut k), Edit::Refuse(_)));
        assert!(matches!(apply_edit("forwardSave", &Value::Null, &mut k), Edit::Refuse(_)));
        k.fwd_to = "ann@example.test".into();
        assert_eq!(apply_edit("forwardEnabled", &json!(true), &mut k), Edit::Save);
        assert_eq!(apply_edit("forwardKeep", &json!(true), &mut k), Edit::Save);
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert_eq!(plan.forward, Some(Some(json!({"enabled": true, "to": "ann@example.test", "keepCopy": true}))));
        assert!(plan.touches_filters && plan.patch.is_empty());
        // forwarding that is off and was never stored is removed, not saved with an address
        let mut k = vac_cache(false, "x");
        k.fwd_to = "ann@example.test".into();
        assert_eq!(apply_edit("forwardSave", &Value::Null, &mut k), Edit::Save);
        assert_eq!(take_run_plan(&mut k).unwrap().unwrap().forward, Some(None));
    }

    #[test]
    fn the_audience_choice_waits_for_the_write() {
        let mut k = vac_cache(false, "x");
        assert_eq!(apply_edit("audience", &json!(1), &mut k), Edit::Local); // not available on this server
        k.vac_filters = Some(crate::vacation::Filters { audience_available: true, ..Default::default() });
        k.vac_domains = vec!["example.test".into()];
        assert_eq!(apply_edit("audience", &json!(2), &mut k), Edit::Save);
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert_eq!(plan.audience, Some(Some(json!({"only": "external", "domains": ["example.test"]}))));
        assert_eq!(apply_edit("audience", &json!(0), &mut k), Edit::Save);
        assert_eq!(take_run_plan(&mut k).unwrap().unwrap().audience, Some(None));
    }

    fn fake_with(acc: &str, caps: &[&str], log: &Log, answer: impl Fn(&str, &Value) -> Value + Send + Sync + 'static) -> Client {
        let log = log.clone();
        Client::fake("https://mail.example.test", acc, caps, move |calls| {
            Ok(calls.as_array().unwrap().iter().map(|c| {
                let m = c[0].as_str().unwrap_or("").to_string();
                log.lock().unwrap_or_else(|e| e.into_inner()).push((m.clone(), c[1].clone()));
                json!([m, answer(&m, &c[1]), c[2]])
            }).collect())
        })
    }

    #[test]
    fn a_reload_during_a_write_waits_for_it() {
        // the page is reopened (a load starts) while the switch's write is out: the load must not
        // land with the reply as it was before the write
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "Away")));
        let stored = Arc::new(Mutex::new(json!({"isEnabled": false, "subject": "Away", "textBody": "Away", "htmlBody": null, "fromDate": null, "toDate": null})));
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let tx = Mutex::new(tx);
        let st = stored.clone();
        let answer = Arc::new(move |m: &str, a: &Value| -> Value {
            match m {
                "VacationResponse/set" => {
                    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(());
                    // the server takes its time
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    for (k, v) in a["update"]["singleton"].as_object().unwrap() { s[k.as_str()] = v.clone(); }
                    json!({"updated": {"singleton": null}})
                }
                "VacationResponse/get" => json!({"list": [st.lock().unwrap_or_else(|e| e.into_inner()).clone()]}),
                "Identity/get" => json!({"list": [{"id": "i1", "email": "ann@example.test"}]}),
                _ => json!({}),
            }
        });
        let log = Log::default();
        let (a1, a2) = (answer.clone(), answer.clone());
        let writer = fake("A", &log, move |m, a| a1(m, a));
        let reader = fake("A", &log, move |m, a| a2(m, a));
        assert_eq!(apply_edit("isEnabled", &json!(true), &mut shared.lock().unwrap_or_else(|e| e.into_inner())), Edit::Save);
        let sh = shared.clone();
        let t = std::thread::spawn(move || vacation_run(&writer, &sh));
        rx.recv().unwrap(); // the write is out, the page's waiting flags are cleared
        load("vacation", &reader, &shared);
        assert_eq!(t.join().unwrap(), Ok(()));
        let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(k.vacation.as_ref().unwrap()["isEnabled"], true, "the reload put the reply back to off");
        assert_eq!(k.vac_saved.as_ref().map(|s| s.is_enabled), Some(true));
        // and the next edit does not send the old reply back
        assert_eq!(apply_edit("subject", &json!("Out"), &mut k), Edit::Save);
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert!(!plan.patch.contains_key("isEnabled"), "{:?}", plan.patch);
        assert_eq!(stored.lock().unwrap_or_else(|e| e.into_inner())["isEnabled"], true);
    }

    #[test]
    fn a_forward_address_saved_while_off_stays_in_the_field() {
        // Bulwark vacation-settings.tsx: off and nothing stored, a save stores no forwarding but the
        // field keeps the address, so switching forwarding on afterwards needs no retyping
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
        {
            let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
            k.vac_filters = Some(crate::vacation::Filters { forward_available: true, ..Default::default() });
            assert_eq!(apply_edit("forwardTo", &json!("ann@example.test"), &mut k), Edit::Local);
            assert_eq!(apply_edit("forwardSave", &Value::Null, &mut k), Edit::Save);
        }
        let c = fake("A", &Log::default(), server(json!({"isEnabled": false, "subject": "Away", "textBody": "x", "fromDate": null, "toDate": null})));
        assert_eq!(vacation_run(&c, &shared), Ok(()));
        // "Save forwarding" reloads the page
        load("vacation", &c, &shared);
        let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(k.fwd_to, "ann@example.test");
        assert!(!k.fwd_enabled);
        assert_eq!(apply_edit("forwardEnabled", &json!(true), &mut k), Edit::Save);
        assert_eq!(take_run_plan(&mut k).unwrap().unwrap().forward, Some(Some(json!({"enabled": true, "to": "ann@example.test", "keepCopy": false}))));
    }

    #[test]
    fn a_failed_filters_write_keeps_forwarding_waiting() {
        // the server has Sieve without "include": the forwarding cannot be written
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
        {
            let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
            k.vac_filters = Some(crate::vacation::Filters { forward_available: true, ..Default::default() });
            k.fwd_to = "ann@example.test".into();
            assert_eq!(apply_edit("forwardEnabled", &json!(true), &mut k), Edit::Save);
        }
        let log = Log::default();
        let caps = ["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:vacationresponse", "urn:ietf:params:jmap:sieve"];
        let c = fake_with("A", &caps, &log, |m, _| if m == "SieveScript/get" { json!({"list": []}) } else { json!({}) });
        let res = vacation_run(&c, &shared);
        assert!(matches!(&res, Err(e) if e.contains("filters part")), "{res:?}");
        // not reloaded over, and still waiting as set on the page
        assert!(!log.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(m, _)| m == "VacationResponse/get"));
        let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert!(k.vac_forward_dirty && k.vac_sync_dirty && k.fwd_enabled);
        assert_eq!(k.fwd_to, "ann@example.test");
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert!(plan.touches_filters);
        assert_eq!(plan.forward, Some(Some(json!({"enabled": true, "to": "ann@example.test", "keepCopy": false}))));
        // a reload (reopening the page) keeps what waits
        k.vac_forward_dirty = true;
        drop(k);
        load("vacation", &fake("A", &Log::default(), server(json!({"isEnabled": false, "subject": "Away", "textBody": "x"}))), &shared);
        let k = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert!(k.fwd_enabled && k.fwd_to == "ann@example.test");
    }

    #[test]
    fn emptying_the_html_field_leaves_the_plain_text_alone() {
        let mut k = vac_cache(false, "old");
        assert_eq!(apply_edit("textBody", &json!("Back on Monday"), &mut k), Edit::Save);
        assert_eq!(apply_edit("htmlBody", &json!("  "), &mut k), Edit::Save);
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert_eq!(plan.patch["textBody"], "Back on Monday");
        assert_eq!(plan.patch["htmlBody"], Value::Null);
    }

    #[test]
    fn waiting_writes_of_different_pages_do_not_replace_each_other() {
        assert!(redraw_on_text("server.vacation.fromDate") && redraw_on_text("server.vacation.toDate") && !redraw_on_text("server.vacation.subject"));
        let mut p = PendingJobs::default();
        p.put(job_slot("server.vacation.textBody"), 1);
        p.put(job_slot("server.identity.name:i1"), 2);
        p.put(job_slot("server.identity.replyTo:i1"), 3);
        // the out-of-office page is one write: the switch replaces the typing (it sends all of it)
        p.put(job_slot("server.vacation.isEnabled"), 4);
        p.put(job_slot("server.identity.name:i1"), 5);
        let got: Vec<(String, i32)> = p.take_all();
        assert_eq!(got, vec![("server.vacation".into(), 4), ("server.identity.name:i1".into(), 5), ("server.identity.replyTo:i1".into(), 3)]);
        assert!(p.take_all().is_empty());
    }

    const SIEVE_CAPS: [&str; 4] = ["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:vacationresponse", "urn:ietf:params:jmap:sieve"];

    /// A server with a filters script (active) and the vacation script; downloads give `script`,
    /// uploads fail (the fake has no upload URL), so a filters write never goes through.
    fn sieve_server(script: String, vacation: Value) -> impl Fn(&str, &Value) -> Value + Send + Sync + 'static {
        move |m, _| match m {
            "SieveScript/get" => json!({"list": [{"id": "f1", "name": "filters", "blobId": "b1", "isActive": true}, {"id": "v1", "name": "vacation", "blobId": "b2", "isActive": false}]}),
            "blob/download" => json!({"text": script}),
            "VacationResponse/set" => json!({"updated": {"singleton": null}}),
            "VacationResponse/get" => json!({"list": [vacation.clone()]}),
            "Identity/get" => json!({"list": [{"id": "i1", "email": "ann@example.test"}]}),
            _ => json!({}),
        }
    }

    #[test]
    fn switched_off_while_the_filters_script_still_runs_the_reply() {
        let script = crate::sieve::generate_meta(&json!({"version": 1, "rules": [], "includeVacation": true}), "", &[]);
        let shared: Shared = Arc::new(Mutex::new(vac_cache(true, "Away")));
        let log = Log::default();
        let c = fake_with("A", &SIEVE_CAPS, &log, sieve_server(script, json!({"isEnabled": false, "subject": "Away", "textBody": "Away", "fromDate": null, "toDate": null})));
        shared.lock().unwrap().vac_filters = Some(crate::vacation::Filters { includes_vacation: true, ..Default::default() });
        assert_eq!(apply_edit("isEnabled", &json!(false), &mut shared.lock().unwrap_or_else(|e| e.into_inner())), Edit::Save);
        // switched off and not written yet: the script still has the include, which is no failure
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(!rows("vacation", &shared, &prefs).unwrap().iter().any(|r| r.key.as_str() == "server.vacation.retry"));
        let res = vacation_run(&c, &shared);
        assert!(matches!(&res, Err(e) if e.contains("still being sent")), "{res:?}");
        assert_eq!(sets(&log)[0]["update"]["singleton"]["isEnabled"], false);
        {
            let k = shared.lock().unwrap_or_else(|e| e.into_inner());
            assert_eq!(k.vacation.as_ref().unwrap()["isEnabled"], false);
            assert!(k.vac_filters.as_ref().is_some_and(|f| f.includes_vacation));
            assert!(k.vac_reply_dirty && k.vac_sync_dirty, "the off waits to be written again");
        }
        let r = rows("vacation", &shared, &prefs).unwrap();
        assert!(r.iter().any(|r| r.key.as_str() == "server.vacation.retry" && r.label.as_str() == "Still running"));
        // reopening the page keeps "off" (the server's include alone would read as on); the next
        // write sends it again with the filters part
        load("vacation", &c, &shared);
        let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(k.vacation.as_ref().unwrap()["isEnabled"], false);
        let plan = take_run_plan(&mut k).unwrap().unwrap();
        assert_eq!(plan.patch["isEnabled"], false);
        assert!(plan.touches_filters && !plan.after.is_enabled);
        // "Retry" asks for that write
        drop(k);
        assert!(button("server.vacation.retry", &shared).is_some());
        assert!(shared.lock().unwrap_or_else(|e| e.into_inner()).vac_sync_dirty);
    }

    #[test]
    fn a_typed_forward_address_gives_way_to_the_stored_one() {
        let stored = json!({"enabled": false, "to": "old@example.test", "keepCopy": false});
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
        {
            let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
            k.vac_filters = Some(crate::vacation::Filters { forward_available: true, forward: Some(stored.clone()), ..Default::default() });
            k.fwd_to = "old@example.test".into();
            assert_eq!(apply_edit("forwardTo", &json!("new@exam"), &mut k), Edit::Local);
        }
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        let hint = |sh: &Shared| rows("vacation", sh, &prefs).unwrap().iter().find(|r| r.key.as_str() == "server.vacation.forwardTo").map(|r| r.desc.to_string());
        assert_eq!(hint(&shared).as_deref(), Some("Not saved yet: press Save forwarding."));
        // a reload with a forwarding stored on the server shows that one (the half-typed one is gone)
        let script = crate::sieve::generate_meta(&json!({"version": 1, "rules": [], "vacationForward": stored}), "", &[]);
        load("vacation", &fake_with("A", &SIEVE_CAPS, &Log::default(), sieve_server(script, json!({"isEnabled": false, "subject": "Away", "textBody": "x"}))), &shared);
        {
            let mut k = shared.lock().unwrap_or_else(|e| e.into_inner());
            assert_eq!(k.fwd_to, "old@example.test");
            assert!(!k.fwd_typed);
            k.vac_filters.as_mut().unwrap().forward_available = true;
        }
        assert_eq!(hint(&shared).as_deref(), Some("Type the address, then press Save forwarding."));
        // nothing stored, forwarding off: a typed address is kept, and marked
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
        shared.lock().unwrap_or_else(|e| e.into_inner()).vac_filters = Some(crate::vacation::Filters { forward_available: true, ..Default::default() });
        assert_eq!(apply_edit("forwardTo", &json!("ann@example.test"), &mut shared.lock().unwrap_or_else(|e| e.into_inner())), Edit::Local);
        assert_eq!(hint(&shared).as_deref(), Some("Not stored yet: it is saved when you switch forwarding on."));
    }

    #[test]
    fn typing_a_date_and_time_is_never_rewritten_under_the_caret() {
        let berlin: crate::zone::Tz = "Europe/Berlin".parse().unwrap();
        let shared: Shared = Arc::new(Mutex::new(vac_cache(false, "x")));
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        let typed = "2026-10-05 08:30";
        for n in 1..=typed.len() {
            let t = &typed[..n];
            let _ = apply_edit_in("fromDate", &json!(t), &mut shared.lock().unwrap_or_else(|e| e.into_inner()), berlin);
            let r = rows("vacation", &shared, &prefs).unwrap();
            let field = r.iter().find(|r| r.key.as_str() == "server.vacation.fromDate").unwrap();
            assert_eq!(field.text.as_str(), t, "the field was rewritten after {t:?}");
        }
        let k = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(k.vacation.as_ref().unwrap()["fromDate"], "2026-10-05T06:30:00.000Z");
        assert!(!k.vac_from_pending);
    }

    #[test]
    fn typing_never_holds_waiting_writes_back_past_the_cap() {
        use std::time::Duration as D;
        assert_eq!(debounce_delay(D::from_millis(900), D::ZERO), D::from_millis(900));
        assert_eq!(debounce_delay(D::from_millis(900), D::from_millis(4500)), D::from_millis(500));
        assert_eq!(debounce_delay(D::from_millis(900), D::from_secs(7)), D::ZERO);
    }

    fn filter_server(log: &Log, script: &str, standalone: bool, include: bool) -> Client {
        let text = script.to_string();
        let mut c = fake_with("A", &[SIEVE_CAP], log, move |method, args| match method {
            "SieveScript/get" => {
                let mut list = vec![json!({"id":"rules", "name":"rules", "blobId":"old", "isActive":!standalone}),
                    json!({"id":"inactive", "name":"saved backup", "blobId":"other", "isActive":false})];
                if standalone { list.push(json!({"id":"vac", "name":"vacation", "blobId":"vac-blob", "isActive":true})); }
                json!({"state":"1", "list":list})
            }
            "blob/download" => { assert_eq!(args["blobId"], "old"); json!({"text":text}) }
            "blob/upload" => json!({"blobId":"new"}),
            "SieveScript/validate" => json!({}),
            "SieveScript/set" => {
                assert_eq!(args["ifInState"], "1");
                assert_eq!(args["onSuccessActivateScript"], "rules");
                assert_eq!(args["update"], json!({"rules":{"blobId":"new"}}));
                json!({"updated":{"rules":null}, "newState":"2"})
            }
            _ => panic!("unexpected method {method}"),
        });
        if include {
            c.session["capabilities"][SIEVE_CAP]["sieveExtensions"] = json!(["include", "envelope", "copy", "date", "relational", "spamtestplus"]);
        }
        c
    }

    #[test]
    fn renaming_a_rule_preserves_the_rest_of_the_script_and_sends_its_state() {
        let rule = json!({"id":"a", "name":"Old rule name", "enabled":true, "matchType":"all",
            "conditions":[{"field":"header","headerName":"List-Id","comparator":"contains","value":"invoices"}],
            "actions":[{"type":"mark_read"}]});
        let extra = json!({"id":"b", "name":"Another rule", "enabled":false, "conditions":[], "actions":[]});
        let meta = json!({"version":1, "rules":[rule.clone(), extra], "includeVacation":true,
            "vacationForward":{"enabled":true,"to":"forward@example.test","keepCopy":true},
            "vacationAudience":{"only":"external","domains":["example.test"]}});
        let ext = ["include", "envelope", "copy", "date", "relational", "spamtestplus"].map(String::from);
        let handwritten = "require [\"reject\"];\nif header :is \"Subject\" \"Example\" {\nreject text:\nrequire this line in the reply\n.\n;\n}";
        let original = crate::sieve::generate_meta(&meta, handwritten, &ext);
        let log = Log::default();
        let c = filter_server(&log, &original, false, true);
        let cache = Arc::new(Mutex::new(Cache { account: c.state_key(), ..Cache::default() }));
        let state = update_rules(&c, &cache, "1", &rule, |rules| {
            let mut rules = rules.to_vec();
            rules[0]["name"] = json!("New rule name");
            rules
        }).unwrap();
        assert_eq!(state, "2");
        let log = log.lock().unwrap();
        let uploaded = log.iter().find(|(name, _)| name == "blob/upload").unwrap().1["text"].as_str().unwrap();
        assert_eq!(uploaded, original.replace("Old rule name", "New rule name"));
        assert!(uploaded.contains("require this line in the reply\n.\n"));
    }

    #[test]
    fn a_structured_save_includes_an_active_standalone_reply_or_refuses_to_replace_it() {
        for include in [true, false] {
            let log = Log::default();
            let c = filter_server(&log, "keep;", true, include);
            let script = read_filter_script(&c).unwrap();
            let parsed = crate::sieve::parse(&script.text);
            let result = script.save_rules(&c, &parsed, &[]);
            let log = log.lock().unwrap();
            if include {
                assert_eq!(result.as_deref(), Ok("2"));
                let uploaded = log.iter().find(|(name, _)| name == "blob/upload").unwrap().1["text"].as_str().unwrap();
                assert!(uploaded.contains(r#"include :personal :optional :once "vacation";"#));
            } else {
                assert!(result.unwrap_err().contains("cannot combine"));
                assert!(log.iter().all(|(m, _)| m != "SieveScript/set" && m != "blob/upload"));
            }
        }
    }

    #[test]
    fn stale_rule_and_raw_saves_and_raw_save_over_vacation_send_no_writes() {
        let log = Log::default();
        let c = filter_server(&log, "keep;", true, true);
        let cache = Arc::new(Mutex::new(Cache { account: c.state_key(), ..Cache::default() }));
        assert!(update_rules(&c, &cache, "old-state", &Value::Null, |_| panic!("stale rule changed")).unwrap_err().contains("changed"));
        assert!(save_raw_script(&c, "stop;", "discard;").unwrap_err().contains("changed"));
        assert!(save_raw_script(&c, "stop;", "keep;").unwrap_err().contains("automatic replies"));
        assert!(log.lock().unwrap().iter().all(|(m, _)| m != "SieveScript/set" && m != "blob/upload"));
    }

    #[test]
    fn raw_save_of_the_opened_script_uploads_and_updates_with_its_state() {
        let log = Log::default();
        let c = filter_server(&log, "keep;", false, true);
        save_raw_script(&c, "stop;", "keep;").unwrap();
        let log = log.lock().unwrap();
        assert_eq!(log.iter().find(|(name, _)| name == "blob/upload").unwrap().1["text"], "stop;");
        assert_eq!(log.iter().find(|(name, _)| name == "SieveScript/set").unwrap().1["ifInState"], "1");
    }

    #[test]
    fn using_a_vacation_template_is_a_draft_even_when_the_reply_is_running() {
        for on in [false, true] {
            let mut k = vac_cache(on, "Saved reply");
            k.vacation.as_mut().unwrap()["htmlBody"] = json!("<p><b>Saved reply</b></p>");
            let old = k.vacation.clone();
            let cache = Arc::new(Mutex::new(k));
            assert!(button("server.vacation.useTemplate", &cache).is_none());
            let mut k = cache.lock().unwrap();
            assert_eq!(k.vacation, old);
            assert!(take_run_plan(&mut k).unwrap().is_none());
            assert!(k.vac_message.as_ref().unwrap()["textBody"].as_str().unwrap().contains("Thank you"));
            save_vacation_message(&mut k, None).unwrap();
            let plan = take_run_plan(&mut k).unwrap().unwrap();
            assert!(!plan.patch.contains_key("isEnabled"));
            assert!(plan.patch["textBody"].as_str().unwrap().contains("Thank you"));
            assert!(plan.patch["htmlBody"].is_string());
        }
    }

    #[test]
    fn the_archive_without_a_licence_is_told_apart_from_a_missing_permission() {
        assert!(unlicensed(&json!({"type": "forbidden", "description": "This feature is only available in the Enterprise edition. Obtain your trial license at https://license.stalw.art/trial."})));
        assert!(!unlicensed(&json!({"type": "forbidden"})));
        assert!(!unlicensed(&json!({"type": "unknownMethod", "description": "Enterprise edition"})));
    }
}

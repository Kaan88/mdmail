//! Contacts app: JMAP for Contacts (AddressBook / ContactCard, JSContact RFC 9553).
//! List grouped by letter, search, detail, create / edit / delete, groups and categories.
use crate::jmap::Client;
use crate::ui_types::Color;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(crate) mod categories;

pub const CAP: &str = "urn:ietf:params:jmap:contacts";

/// The account and server id behind a Contacts view id.
pub fn server_ref(c: &Client, id: &str) -> (String, String) {
    let (account, raw) = crate::calendar::split_ns(id);
    (account.unwrap_or_else(|| c.account_for(CAP)), raw)
}

pub fn source(value: &Value) -> &str { value["_acc"].as_str().unwrap_or("") }

pub fn raw_id(value: &Value) -> &str {
    value["_rid"].as_str().or_else(|| value["id"].as_str()).unwrap_or("")
}

fn namespace(mut value: Value, primary: &str, account: &str) -> Value {
    let id = raw_id(&value).to_owned();
    value["_acc"] = json!(account);
    value["_rid"] = json!(id);
    value["id"] = json!(crate::calendar::ns(primary, account, &id));
    if let Some(books) = value["addressBookIds"].as_object() {
        value["addressBookIds"] = Value::Object(books.iter().map(|(id, on)| {
            (crate::calendar::ns(primary, account, id), on.clone())
        }).collect());
    }
    value
}

pub fn writable_book(client: Option<&Client>, book: &Value) -> bool {
    !client.is_some_and(|c| c.account_read_only(source(book)) == Some(true))
        && (book["myRights"]["mayWrite"] == true || (client.is_none() && !book["myRights"].is_object()))
}

/// Recheck the exact destination account and book before creating a card.
pub fn create_book(c: &Client, account: &str, selected: Option<&str>) -> Result<String, String> {
    if c.account_read_only(account) == Some(true) { return Err("That account is read-only.".into()); }
    let ids = selected.map_or(Value::Null, |id| json!([id]));
    let r = c.call(json!([["AddressBook/get", {"accountId":account,"ids":ids,"properties":["id","isDefault","myRights"]}, "g"]]))?;
    let list = r.first().filter(|r| r[0] == "AddressBook/get" && r[1]["accountId"] == account)
        .and_then(|r| r[1]["list"].as_array()).ok_or("Could not verify the address book.")?;
    let books: Vec<_> = list.iter().filter(|b| b["myRights"]["mayWrite"] == true
        && selected.is_none_or(|id| b["id"] == id)).cloned().collect();
    default_book_in(&books).ok_or_else(|| "Choose a writable address book.".into())
}

#[derive(Default)]
struct State {
    cards: Vec<Value>,
    photos: HashMap<(String, String), crate::avatars::ContactPhoto>,
    revisions: HashMap<String, u64>,
    next_revision: u64,
    next_refresh: u64,
    card_refresh: HashMap<String, u64>,
    books: Vec<Value>,
    query: String,
    /// Sidebar selection (Bulwark ContactCategory): "" all, "book:ID", "group:ID", "kw:NAME", "uncat".
    filter: String,
}

pub fn begin_refresh() -> u64 {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.next_refresh += 1;
        s.next_refresh
    })
}

pub fn reset_refreshes() { ST.with(|s| s.borrow_mut().card_refresh.clear()); }

pub fn refresh_is_newer(id: &str, generation: u64) -> bool {
    ST.with(|s| s.borrow().card_refresh.get(id).is_none_or(|last| generation > *last))
}

fn accept_refresh(id: &str, generation: u64) -> bool {
    if !refresh_is_newer(id, generation) { return false; }
    ST.with(|s| s.borrow_mut().card_refresh.insert(id.into(), generation));
    true
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State::default());
    /// The client the contacts were loaded with (photos, directory).
    static CLIENT: RefCell<Option<Arc<Client>>> = const { RefCell::new(None) };
}

/// A sidebar row: all contacts, an address book, a group, a tool or a category.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavRow {
    pub kind: String,
    pub id: String,
    pub label: String,
    pub icon: String,
    pub count: String,
    pub color: Color,
    pub depth: i32,
    pub header: String,
}

/// A row of the contact list (a card, a group or a directory entry).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContactRow {
    pub id: String,
    pub initials: String,
    pub color: Color,
    pub email: String,
    pub name: String,
    pub header: String,
}

/// The simple detail of a card: what the plain detail pane and editor show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContactDetail {
    pub initials: String,
    pub name: String,
    pub emails: String,
    pub phones: String,
    pub company: String,
    pub title: String,
    pub address: String,
    pub notes: String,
    pub birthday: String,
}

pub fn cards() -> Vec<Value> { ST.with(|s| s.borrow().cards.clone()) }
pub fn groups() -> Vec<Value> { Vec::new() }

pub fn is_group(card: &Value) -> bool { card["kind"] == "group" || card["members"].is_object() }
pub fn books() -> Vec<Value> { ST.with(|s| s.borrow().books.clone()) }
pub fn display_name(c: &Value) -> String { full_name(c) }
pub fn current_filter() -> String { ST.with(|s| s.borrow().filter.clone()) }
pub fn client() -> Option<Arc<Client>> { CLIENT.with(|c| c.borrow().clone()) }
pub fn set_client(c: Option<Arc<Client>>) { CLIENT.with(|x| *x.borrow_mut() = c); }

pub fn sender_photo(account: &str, email: &str) -> Option<crate::avatars::ContactPhoto> {
    let key = (account.to_owned(), crate::trust::sender_key(email));
    ST.with(|s| s.borrow().photos.get(&key).cloned())
}

pub fn card_revision(id: &str) -> Option<u64> { ST.with(|s| s.borrow().revisions.get(id).copied()) }

/// The app's own "Trusted Senders" book (mdmail `trustbook` and Bulwark
/// `TRUSTED_SENDERS_BOOK_NAME`): exact name match, never a shared book.
fn is_trusted_senders_book(book: &Value) -> bool {
    book["isShared"] != true && book["name"].as_str() == Some(crate::trustbook::BOOK_NAME)
}

fn trusted_book_ids(books: &[Value]) -> HashSet<&str> {
    books.iter().filter(|b| is_trusted_senders_book(b)).filter_map(|b| b["id"].as_str()).collect()
}

/// Whether a card belongs exclusively to Trusted Senders book(s); a card also filed in another
/// book is still a regular contact (Bulwark #2108).
fn is_trusted_only(card: &Value, trusted: &HashSet<&str>) -> bool {
    if trusted.is_empty() { return false; }
    let Some(books) = card["addressBookIds"].as_object() else { return false };
    let mut any = false;
    for (id, on) in books {
        if *on != true { continue; }
        if !trusted.contains(id.as_str()) { return false; }
        any = true;
    }
    any
}

fn in_trusted_book(card: &Value, trusted: &HashSet<&str>) -> bool {
    if trusted.is_empty() { return false; }
    card["addressBookIds"].as_object().is_some_and(|books| {
        books.iter().any(|(id, on)| *on == true && trusted.contains(id.as_str()))
    })
}

/// Regular contacts (excludes cards filed only in "Trusted Senders").
pub(crate) fn regular_cards() -> Vec<Value> {
    ST.with(|s| {
        let s = s.borrow();
        let trusted = trusted_book_ids(&s.books);
        s.cards.iter().filter(|c| !is_trusted_only(c, &trusted)).cloned().collect()
    })
}

/// Cards eligible for duplicate detection and merging (never cards in "Trusted Senders").
pub(crate) fn mergeable_cards() -> Vec<Value> {
    ST.with(|s| {
        let s = s.borrow();
        let trusted = trusted_book_ids(&s.books);
        s.cards.iter().filter(|c| !in_trusted_book(c, &trusted)).cloned().collect()
    })
}

/// Whether `card` belongs to any loaded "Trusted Senders" book.
pub(crate) fn in_trusted_senders_book(card: &Value) -> bool {
    ST.with(|s| {
        let s = s.borrow();
        let trusted = trusted_book_ids(&s.books);
        in_trusted_book(card, &trusted)
    })
}

fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() { return true; }
    if haystack.is_ascii() {
        return needle_lower.is_ascii()
            && haystack.as_bytes().windows(needle_lower.len()).any(|w| w.eq_ignore_ascii_case(needle_lower.as_bytes()));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn is_phone_sep(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | '(' | ')' | '[' | ']' | '.' | '\u{2010}'..='\u{2014}' | '\u{2212}')
}

/// Normalized phone digits (with optional leading `+`) when the query is a phone number.
fn phone_query(q: &str) -> Option<String> {
    let mut out = String::with_capacity(q.len());
    let mut has_digit = false;
    for (i, ch) in q.chars().enumerate() {
        if ch.is_ascii_digit() { has_digit = true; out.push(ch); }
        else if ch == '+' && i == 0 { out.push(ch); }
        else if is_phone_sep(ch) { continue; }
        else { return None; }
    }
    has_digit.then_some(out)
}

fn phone_matches(number: &str, query: &str) -> bool {
    let needle = query.as_bytes();
    let mut chars = number.chars();
    while let Some(first) = chars.next() {
        if is_phone_sep(first) || first as u32 != needle[0] as u32 { continue; }
        let mut rest = chars.clone();
        if needle[1..].iter().all(|&b| rest.find(|&c| !is_phone_sep(c)).is_some_and(|c| c as u32 == b as u32)) {
            return true;
        }
    }
    false
}

fn map_has(card: &Value, map: &str, field: &str, q: &str) -> bool {
    card[map].as_object().is_some_and(|m| m.values().any(|v| v[field].as_str().is_some_and(|s| contains_ci(s, q))))
}

struct SearchQuery {
    lower: String,
    phone: Option<String>,
}

impl SearchQuery {
    fn new(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_lowercase();
        if lower.is_empty() { return None; }
        let phone = phone_query(&lower);
        Some(Self { lower, phone })
    }

    /// Match name, email, nickname, company, department, job title, phone or postal address
    /// (Bulwark #2070), short-circuiting without building a combined string per card.
    fn matches(&self, card: &Value) -> bool {
        let q = self.lower.as_str();
        if card["name"]["full"].as_str().is_some_and(|s| !s.is_empty() && contains_ci(s, q)) { return true; }
        if let Some(comps) = card["name"]["components"].as_array() {
            let mut count = 0usize;
            for part in comps {
                if let Some(v) = part["value"].as_str().filter(|s| !s.is_empty()) {
                    if contains_ci(v, q) { return true; }
                    count += 1;
                }
            }
            if count > 1 && q.contains(char::is_whitespace) {
                let joined: Vec<&str> = comps.iter().filter_map(|p| p["value"].as_str().filter(|s| !s.is_empty())).collect();
                if contains_ci(&joined.join(" "), q) { return true; }
            }
        }
        if map_has(card, "emails", "address", q) { return true; }
        if map_has(card, "nicknames", "name", q) { return true; }
        if let Some(orgs) = card["organizations"].as_object() {
            for org in orgs.values() {
                if org["name"].as_str().is_some_and(|s| contains_ci(s, q)) { return true; }
                if org["units"].as_array().is_some_and(|units| {
                    units.iter().any(|u| u["name"].as_str().is_some_and(|s| contains_ci(s, q)))
                }) { return true; }
            }
        }
        if map_has(card, "titles", "name", q) { return true; }
        if let Some(phones) = card["phones"].as_object() {
            for phone in phones.values() {
                if let Some(num) = phone["number"].as_str() {
                    if contains_ci(num, q) { return true; }
                    if self.phone.as_deref().is_some_and(|pq| phone_matches(num, pq)) { return true; }
                }
            }
        }
        if let Some(addrs) = card["addresses"].as_object() {
            for addr in addrs.values() {
                if ["full", "fullAddress", "street", "locality", "region", "postcode", "country", "postOfficeBox", "extendedAddress"]
                    .iter().any(|k| addr[*k].as_str().is_some_and(|s| contains_ci(s, q))) { return true; }
                if addr["components"].as_array().is_some_and(|parts| {
                    parts.iter().any(|p| p["value"].as_str().is_some_and(|s| contains_ci(s, q)))
                }) { return true; }
            }
        }
        false
    }
}

/// The cards the list shows (filter and search applied).
pub fn shown_cards() -> Vec<Value> {
    let dupes = if current_filter() == "dupes:" { crate::contacts_x::dupe_ids() } else { HashSet::new() };
    ST.with(|s| {
        let s = s.borrow();
        let q = SearchQuery::new(&s.query);
        let trusted = trusted_book_ids(&s.books);
        s.cards.iter()
            .filter(|c| in_filter_x(c, &s.filter, &dupes, &trusted) && q.as_ref().is_none_or(|q| q.matches(c)))
            .cloned().collect()
    })
}

/// The default address book: the loaded list's, else the server's.
/// The default address book: the loaded books' on the UI thread; off it (where nothing is loaded)
/// the server is asked.
pub fn default_book_for(c: &Client) -> Option<String> {
    let acc = c.account_for(CAP);
    default_book_in(&books().into_iter().filter(|b| source(b).is_empty() || source(b) == acc).collect::<Vec<_>>())
        .or_else(|| server_default_book(c))
}

fn server_default_book(c: &Client) -> Option<String> {
    let acc = c.account_for("urn:ietf:params:jmap:contacts");
    c.call(json!([["AddressBook/get", {"accountId": acc, "ids": null, "properties": ["id", "isDefault"]}, "g"]])).ok().and_then(|r| {
        let l = r[0][1]["list"].as_array().cloned().unwrap_or_default();
        l.iter().find(|b| b["isDefault"] == true).or(l.first()).and_then(|b| b["id"].as_str().map(String::from))
    })
}

fn in_filter_x(c: &Value, f: &str, dupes: &HashSet<String>, trusted: &HashSet<&str>) -> bool {
    if f == "dupes:" { return !in_trusted_book(c, trusted) && c["id"].as_str().is_some_and(|i| dupes.contains(i)); }
    in_filter(c, f, trusted)
}

fn full_name(c: &Value) -> String {
    if let Some(f) = c["name"]["full"].as_str().filter(|s| !s.is_empty()) { return f.to_string(); }
    let comps: Vec<&str> = c["name"]["components"].as_array().map(|a| a.iter().filter_map(|x| x["value"].as_str()).collect()).unwrap_or_default();
    if !comps.is_empty() { return comps.join(" "); }
    first(c, "emails", "address").unwrap_or_else(|| "(no name)".into())
}

/// Name the list is ordered and letter-grouped by (Bulwark getContactSortName): with
/// sortContactsByLastName the surname leads ("Smith, Alice").
pub(crate) fn sort_name(c: &Value, by_last: bool) -> String {
    let display = full_name(c);
    if !by_last { return display; }
    if let Some(comps) = c["name"]["components"].as_array().filter(|a| !a.is_empty()) {
        let pick = |kinds: &[&str]| comps.iter()
            .filter(|x| x["kind"].as_str().is_some_and(|k| kinds.contains(&k)))
            .filter_map(|x| x["value"].as_str().filter(|v| !v.is_empty())).collect::<Vec<_>>().join(" ");
        let surname = pick(&["surname", "surname2"]);
        if !surname.is_empty() {
            let rest = pick(&["given", "given2", "middle", "additional"]);
            return if rest.is_empty() { surname } else { format!("{surname}, {rest}") };
        }
    }
    if let Some(full) = c["name"]["full"].as_str().filter(|f| *f == display) {
        let words: Vec<&str> = full.split_whitespace().collect();
        if words.len() > 1 { return format!("{}, {}", words[words.len() - 1], words[..words.len() - 1].join(" ")); }
    }
    display
}

pub(crate) fn sort_letter(name: &str) -> String {
    name.trim().chars().next().map(|ch| if ch.is_alphabetic() { ch.to_uppercase().to_string() } else { "#".into() }).unwrap_or_default()
}

pub(crate) fn first(c: &Value, map: &str, field: &str) -> Option<String> {
    c[map].as_object().and_then(|o| o.values().find_map(|v| v[field].as_str().map(String::from)))
}

fn all(c: &Value, map: &str, field: &str) -> Vec<String> {
    c[map].as_object().map(|o| o.values().filter_map(|v| v[field].as_str().map(String::from)).collect()).unwrap_or_default()
}

fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect::<String>().to_uppercase()
}

/// Hold the books and individual cards, with cards sorted by name.
pub fn install(books: Vec<Value>, mut cards: Vec<Value>) {
    cards.retain(|card| !is_group(card));
    if crate::settings::bool_pref("showBirthdayCalendar", false) { crate::cal_extra::set_people(cards.clone()); }
    cards.sort_by_key(|x| full_name(x).to_lowercase());
    let client = client();
    let mut photos = HashMap::new();
    for card in &cards {
        let Some(media) = crate::contacts_x::photo_entry(card).filter(|p| {
            p["uri"].as_str().and_then(crate::vcard::parse_data_uri).is_some() || p["blobId"].is_string()
        }) else { continue };
        let account = source(card);
        let scope = client.as_ref().map(|c| c.scoped(account).account_scope()).unwrap_or_default();
        let mut media = media.clone();
        if !account.is_empty() { media["_acc"] = json!(account); }
        let photo = crate::avatars::ContactPhoto::new(&scope, &media);
        for email in all(card, "emails", "address") {
            photos.entry((account.to_owned(), crate::trust::sender_key(&email))).or_insert_with(|| photo.clone());
        }
    }
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.next_revision = s.next_revision.wrapping_add(1);
        let previous: HashMap<_, _> = s.cards.iter().filter_map(|c| Some((c["id"].as_str()?, c))).collect();
        let revisions = cards.iter().filter_map(|card| {
            let id = card["id"].as_str()?;
            let revision = if previous.get(id) == Some(&card) {
                s.revisions.get(id).copied().unwrap_or(s.next_revision)
            } else { s.next_revision };
            Some((id.to_owned(), revision))
        }).collect();
        s.revisions = revisions;
        s.books = books;
        s.cards = cards;
        s.photos = photos;
    });
}

/// Install the full snapshot without replacing individual cards read more recently.
pub fn install_bulk(books: Vec<Value>, mut incoming: Vec<Value>, generation: u64) -> HashSet<String> {
    let mut installed = HashSet::new();
    incoming.retain(|c| c["id"].as_str().is_some_and(|id| {
        accept_refresh(id, generation) && installed.insert(id.to_owned())
    }));
    incoming.extend(cards().into_iter().chain(groups()).filter(|c| c["id"].as_str().is_some_and(|id| {
        // Record removals too, so an older targeted response cannot resurrect a card.
        !installed.contains(id) && !accept_refresh(id, generation)
    })));
    install(books, incoming);
    installed
}

/// Apply AddressBook and ContactCard deltas to the books and to every card (groups included).
fn apply_deltas(books: &mut Vec<Value>, all: &mut Vec<Value>, primary: &str, ds: &[crate::livesync::Applied]) {
    for (ty, acc, _, d) in ds {
        let ident = |x: &Value| {
            let a = source(x);
            (if a.is_empty() { primary } else { a }.to_owned(), raw_id(x).to_owned())
        };
        crate::livesync::apply(if ty == "AddressBook" { &mut *books } else { &mut *all }, acc, d, ident, |v| namespace(v, primary, acc));
    }
}

/// Live update (livesync): apply the deltas to the held books and cards.
pub fn apply_live(mut ds: Vec<crate::livesync::Applied>, generation: u64) {
    let (mut books, mut all) = ST.with(|s| { let s = s.borrow(); (s.books.clone(), s.cards.clone()) });
    let primary = account().unwrap_or_default();
    ds.retain(|(_, account, _, _)| account == &primary);
    for (ty, account, _, delta) in &mut ds {
        if ty != "ContactCard" { continue; }
        let accept = |id: &str| accept_refresh(&crate::calendar::ns(&primary, account, id), generation);
        delta.destroyed.retain(|id| accept(id));
        delta.fetched.retain(|card| card["id"].as_str().is_some_and(accept));
    }
    apply_deltas(&mut books, &mut all, &primary, &ds);
    install(books, all);
}

/// Read one card and the state it was read at, in its owning account.
pub fn read_card(c: &Client, account: &str, id: &str) -> Result<(Option<Value>, String), String> {
    let responses = c.call(json!([["ContactCard/get", {"accountId": account, "ids": [id]}, "g"]]))?;
    let response = responses.first().ok_or("No contact response.")?;
    if response[0] == "error" { return Err(crate::jmap::method_error(&response[1])); }
    let data = &response[1];
    let state = data["state"].as_str().ok_or("No contact state returned.")?;
    if response[0] != "ContactCard/get" || data["accountId"] != account { return Err("Unexpected contact response.".into()); }
    if let Some(card) = data["list"].as_array().into_iter().flatten().find(|card| card["id"] == id) {
        return Ok((Some(namespace(card.clone(), &c.account_for(CAP), account)), state.into()));
    }
    if data["notFound"].as_array().is_some_and(|ids| ids.iter().any(|missing| missing == id)) {
        return Ok((None, state.into()));
    }
    Err("The server did not return the contact.".into())
}

pub fn install_read_card(id: &str, card: Option<Value>, generation: u64) {
    if !accept_refresh(id, generation) { return; }
    let mut all = cards();
    all.extend(groups());
    all.retain(|c| c["id"] != id);
    all.extend(card);
    install(books(), all);
}

/// The account the address books were loaded from.
pub fn account() -> Option<String> { client().map(|c| c.account_for("urn:ietf:params:jmap:contacts")) }

/// What one contacts load read: the address books, every card (groups included) and the
/// (type, account, state) the view was read at, for live updates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fetched {
    pub books: Vec<Value>,
    pub cards: Vec<Value>,
    pub states: Vec<(String, String, String)>,
    complete: bool,
}

impl Fetched {
    /// Both states recorded: only then can push keep the view fresh.
    pub fn complete(&self) -> bool { self.complete }
}

/// Read the address books and every card. None when the account has no contacts.
pub fn fetch(c: &Client) -> Option<Result<Fetched, String>> {
    if !c.has(CAP) { return None; }
    let primary = c.personal_account_for(CAP)?;
    Some(fetch_in(c, &primary).map(|(books, cards, states)| Fetched {
        books: books.into_iter().map(|book| namespace(book, &primary, &primary)).collect(),
        cards: cards.into_iter().map(|card| namespace(card, &primary, &primary)).collect(),
        complete: states.len() == 2,
        states,
    }))
}

fn fetch_in(c: &Client, acc: &str) -> Result<(Vec<Value>, Vec<Value>, Vec<crate::livesync::Step>), String> {
    let mut states = vec![];
    // Stalwart leaves shareWith and myRights out by default.
    let r = c.call(json!([["AddressBook/get", {"accountId": acc, "ids": null, "properties": ["id", "name", "description", "sortOrder", "isDefault", "isSubscribed", "shareWith", "myRights"]}, "a"]]))?;
    let response = r.first().filter(|r| r[0] == "AddressBook/get" && r[1]["accountId"] == acc)
        .ok_or("Unexpected address book response.")?;
    let books = response[1]["list"].as_array().cloned().unwrap_or_default();
    // Keep the states from before the cards were read so push can catch up.
    if let (Some(bs), Some(cs)) = (response[1]["state"].as_str(), crate::livesync::state_of(c, "ContactCard", acc)) {
        states = vec![("AddressBook".into(), acc.into(), bs.into()), ("ContactCard".into(), acc.into(), cs)];
    }
    let ids = c.query_all("ContactCard/query", acc, json!({}))?;
    let mut cards = c.get_all("ContactCard/get", acc, &ids, None)?;
    cards.retain(|card| !is_group(card));
    Ok((books, cards, states))
}

/// Whether a dropped load must also take the view's client back: only when the client it set is
/// the dropped load's own **and** that login is no longer the current one. A load overtaken by a
/// newer load of the same login keeps it, so the Directory, the contact panel and the notices keep
/// working.
pub fn drop_client(same_client: bool, login_is_current: bool) -> bool { same_client && !login_is_current }

fn bare(k: &str) -> &str { k.strip_prefix("urn:uuid:").unwrap_or(k) }

/// Whether `card` is a member of `group` (members keyed by uid, bare or urn:uuid:, or by id; Bulwark).
pub fn is_member(group: &Value, card: &Value) -> bool {
    if source(group) != source(card) { return false; }
    let uid = card["uid"].as_str().map(bare).unwrap_or("");
    let id = raw_id(card);
    group["members"].as_object().is_some_and(|m| m.iter().any(|(k, v)| *v == Value::Bool(true) && (bare(k) == id || (!uid.is_empty() && bare(k) == uid))))
}

/// The keyword that marks a favourite card. Bulwark has no favourite contacts, so this app
/// picks `$favorite` (a JMAP-style system keyword, kept out of the categories).
pub const FAVOURITE: &str = "$favorite";

/// Whether the card is a favourite.
pub fn is_favourite(c: &Value) -> bool { c["keywords"][FAVOURITE] == true }

/// The categories of a card: its keywords but the favourite mark.
pub(crate) fn keywords(c: &Value) -> Vec<String> {
    keywords_all(c).into_iter().filter(|k| k != FAVOURITE).collect()
}

fn keywords_all(c: &Value) -> Vec<String> {
    c["keywords"].as_object().map(|o| o.iter().filter(|(_, v)| **v == Value::Bool(true)).map(|(k, _)| k.clone()).collect()).unwrap_or_default()
}

pub(crate) fn category_key(name: &str) -> String { name.to_lowercase() }

/// Keep the first spelling carried into a new or merged card, with priority
/// for the exact favourite marker. Leave disabled keywords alone.
pub(crate) fn deduplicate_category_keys(map: &mut serde_json::Map<String, Value>) {
    let mut seen = std::collections::BTreeSet::new();
    if map.get(FAVOURITE) == Some(&Value::Bool(true)) { seen.insert(category_key(FAVOURITE)); }
    map.retain(|name, on| name == FAVOURITE || *on != true || seen.insert(category_key(name)));
}

/// One display spelling and one membership count per case-insensitive category. A card
/// with historical aliases counts once, and equal spelling frequencies use lexical order.
pub(crate) fn category_catalog<'a>(cards: impl IntoIterator<Item = &'a Value>) -> std::collections::BTreeMap<String, (String, usize)> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut entries: BTreeMap<String, (BTreeMap<String, usize>, usize)> = BTreeMap::new();
    for card in cards {
        let mut seen = BTreeSet::new();
        for spelling in keywords(card) {
            let key = category_key(&spelling);
            let first = seen.insert(key.clone());
            let (spellings, count) = entries.entry(key).or_default();
            if first { *count += 1; }
            *spellings.entry(spelling).or_default() += 1;
        }
    }
    entries.into_iter().filter_map(|(key, (spellings, count))| {
        let (spelling, _) = spellings.into_iter().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))?;
        Some((key, (spelling, count)))
    }).collect()
}

fn in_filter(c: &Value, f: &str, trusted: &HashSet<&str>) -> bool {
    if let Some(b) = f.strip_prefix("book:") { return c["addressBookIds"][b] == true; }
    if is_trusted_only(c, trusted) { return false; }
    if f.is_empty() { return true; }
    if f == "uncat" { return keywords(c).is_empty(); }
    if f == "fav" { return is_favourite(c); }
    if let Some(k) = f.strip_prefix("kw:") {
        let key = category_key(k);
        return keywords(c).iter().any(|x| category_key(x) == key);
    }
    true
}

/// Every category (keyword) in use, with its contact count, by name.
pub fn all_keywords() -> Vec<(String, usize)> {
    ST.with(|s| {
        let s = s.borrow();
        let trusted = trusted_book_ids(&s.books);
        let mut categories: Vec<_> = category_catalog(s.cards.iter().filter(|c| !is_trusted_only(c, &trusted))).into_values().collect();
        categories.sort_by(|a, b| a.0.cmp(&b.0));
        categories
    })
}

/// Pick the sidebar selection ("" all, "book:ID", "group:ID", "kw:NAME", "uncat", "dupes:").
pub fn set_filter(f: &str) {
    ST.with(|s| s.borrow_mut().filter = f.to_string());
}

/// Set the list's search text.
pub fn search(q: &str) {
    ST.with(|s| s.borrow_mut().query = q.to_string());
}

fn nav(kind: &str, id: &str, label: &str, icon: &str, count: usize, header: &str) -> NavRow {
    NavRow { kind: kind.into(), id: id.into(), label: label.into(), icon: icon.into(), count: if count > 0 || kind != "section" { count.to_string() } else { String::new() }, color: Default::default(), depth: 0, header: header.into() }
}

/// The sidebar: all contacts, address books, groups, tools, categories (Bulwark
/// contacts-sidebar), and the number of category rows.
pub fn nav_rows() -> (Vec<NavRow>, i32) {
    ST.with(|s| {
        let s = s.borrow();
        let trusted = trusted_book_ids(&s.books);
        let all_count = s.cards.iter().filter(|c| !is_trusted_only(c, &trusted)).count();
        let fav_count = s.cards.iter().filter(|c| !is_trusted_only(c, &trusted) && is_favourite(c)).count();
        let mut v = vec![nav("all", "", "All contacts", "\u{E77B}", all_count, "")];
        v.push(nav("fav", "", "Starred", "\u{E734}", fav_count, ""));
        // `depth` is the row's index within its section (the sidebar tints groups and lays
        // categories out as a two-column chip grid by it)
        for (i, b) in s.books.iter().enumerate() {
            let id = b["id"].as_str().unwrap_or("");
            let n = s.cards.iter().filter(|c| c["addressBookIds"][id] == true).count();
            let name = b["name"].as_str().unwrap_or("Address book");
            let mut r = nav("book", id, name, "\u{E82D}", n, if i == 0 { "Address books" } else { "" });
            r.depth = i as i32;
            v.push(r);
        }
        let uncat = s.cards.iter().filter(|c| !is_trusted_only(c, &trusted) && keywords(c).is_empty()).count();
        drop(s);
        // duplicates (Bulwark contact-duplicates-view). A server "Directory" row used to follow
        // it, behind a principals capability check nothing ever set, so it never showed. That
        // unfinished code was removed (cut, N-002); docs/ARCHIVE.md, "R. Contacts directory",
        // says how to restore and wire it.
        let dupes = crate::contacts_x::dupe_ids().len();
        if dupes > 0 || current_filter() == "dupes:" { v.push(nav("dupes", "", "Duplicates", "\u{E8C8}", dupes, "Tools")); }
        let kws = all_keywords();
        let ncat = kws.len() + 1;
        for (i, (k, n)) in kws.into_iter().enumerate() {
            let mut r = nav("keyword", &k, &k, "\u{E8EC}", n, if i == 0 { "Categories" } else { "" });
            r.depth = i as i32;
            v.push(r);
        }
        let mut r = nav("uncat", "", "No category", "\u{E8EC}", uncat, if ncat == 1 { "Categories" } else { "" });
        r.depth = ncat as i32 - 1;
        v.push(r);
        (v, ncat as i32)
    })
}

/// The contact list as shown: filtered, searched, ordered (by surname with
/// sortContactsByLastName) and, with groupContactsByLetter, a letter header on each first row.
pub fn contact_rows() -> Vec<ContactRow> {
    let p = crate::settings::Settings::load();
    let by_letter = p.bool("groupContactsByLetter", true);
    let by_last = p.bool("sortContactsByLastName", false);
    let dupes = if current_filter() == "dupes:" { crate::contacts_x::dupe_ids() } else { HashSet::new() };
    ST.with(|s| {
        let s = s.borrow();
        let q = SearchQuery::new(&s.query);
        let trusted = trusted_book_ids(&s.books);
        let mut last = String::new();
        let mut shown: Vec<(String, &Value)> = s.cards.iter()
            .filter(|c| in_filter_x(c, &s.filter, &dupes, &trusted) && q.as_ref().is_none_or(|q| q.matches(c)))
            .map(|c| (sort_name(c, by_last), c)).collect();
        shown.sort_by_key(|(k, _)| k.to_lowercase());
        shown.into_iter().map(|(key, c)| {
            let name = full_name(c);
            let letter = sort_letter(&key);
            let header = if by_letter && letter != last { last = letter.clone(); letter } else { String::new() };
            ContactRow {
                id: c["id"].as_str().unwrap_or("").into(),
                initials: initials(&name),
                color: crate::mail::tint(&name),
                email: first(c, "emails", "address").unwrap_or_default(),
                name,
                header,
            }
        }).collect()
    })
}

/// Members of a group (JSContact `members` keyed by the member cards' `uid`).
fn members(g: &Value) -> Vec<Value> {
    ST.with(|s| s.borrow().cards.iter().filter(|c| is_member(g, c)).cloned().collect())
}

/// The card with this id, if loaded.
pub fn card(id: &str) -> Option<Value> {
    ST.with(|s| s.borrow().cards.iter().find(|c| c["id"] == id).cloned())
}

/// A card's simple detail: name, initials, addresses, phones, company, title, first address,
/// first note and birthday (YYYY-MM-DD).
pub fn detail_of(c: &Value) -> ContactDetail {
    let n = full_name(c);
    ContactDetail {
        initials: n.split_whitespace().filter_map(|w| w.chars().find(|ch| ch.is_alphanumeric())).take(2).collect::<String>().to_uppercase(),
        name: n,
        emails: all(c, "emails", "address").join(", "),
        phones: all(c, "phones", "number").join(", "),
        company: first(c, "organizations", "name").unwrap_or_default(),
        title: first(c, "titles", "name").unwrap_or_default(),
        address: c["addresses"].as_object().and_then(|o| o.values().next()).map(|a| {
            a["full"].as_str().map(String::from).unwrap_or_else(|| a["components"].as_array().map(|x| x.iter().filter_map(|p| p["value"].as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default())
        }).unwrap_or_default(),
        notes: c["notes"].as_object().and_then(|o| o.values().next()).and_then(|n| n["note"].as_str()).unwrap_or("").into(),
        birthday: c["anniversaries"].as_object().and_then(|o| o.values().find(|a| a["kind"] == "birth"))
            .map(|a| birthday_text(&a["date"])).unwrap_or_default(),
    }
}

/// An anniversary's date as text: a Timestamp's or a string's first ten characters (YYYY-MM-DD),
/// or a PartialDate (as a .vcf file's BDAY reads) as YYYY-MM-DD, --MM-DD, YYYY-MM or YYYY.
fn birthday_text(date: &Value) -> String {
    if let Some(d) = date["utc"].as_str().or(date.as_str()) { return d.chars().take(10).collect(); }
    let part = |k: &str| date[k].as_i64();
    match (part("year"), part("month"), part("day")) {
        (Some(y), Some(m), Some(d)) => format!("{y:04}-{m:02}-{d:02}"),
        (None, Some(m), Some(d)) => format!("--{m:02}-{d:02}"),
        (Some(y), Some(m), None) => format!("{y:04}-{m:02}"),
        (Some(y), None, None) => format!("{y:04}"),
        _ => String::new(),
    }
}

fn split(s: &str) -> Vec<String> {
    s.split([',', ';', '\n']).map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect()
}

/// The simple form as a card patch (all fields; null clears one). Err when it has neither a
/// name nor an email.
pub fn card_from_detail(d: &ContactDetail) -> Result<Value, String> {
    if d.name.trim().is_empty() && d.emails.trim().is_empty() { return Err("Add a name or an email.".into()); }
    let map = |vals: Vec<String>, prefix: &str, field: &str| -> Value {
        if vals.is_empty() { return Value::Null; }
        Value::Object(vals.into_iter().enumerate().map(|(i, v)| (format!("{prefix}{}", i + 1), json!({ field: v }))).collect())
    };
    let opt = |v: &str, prefix: &str, field: &str| -> Value { if v.trim().is_empty() { Value::Null } else { json!({ format!("{prefix}1"): { field: v.trim() } }) } };
    let mut card = json!({
        "name": {"full": d.name.trim()},
        "emails": map(split(&d.emails), "e", "address"),
        "phones": map(split(&d.phones), "p", "number"),
        "organizations": opt(&d.company, "o", "name"),
        "titles": opt(&d.title, "t", "name"),
        "addresses": opt(&d.address, "a", "full"),
        "notes": opt(&d.notes, "n", "note"),
    });
    let bday = d.birthday.trim();
    card["anniversaries"] = if bday.is_empty() { Value::Null } else {
        let date = if bday.len() == 10 {
            json!({"@type":"Timestamp", "utc":format!("{bday}T00:00:00Z")})
        } else { crate::contacts_x::parse_date_text(bday)? };
        json!({"b1":{"@type":"Anniversary","kind":"birth","date":date}})
    };
    Ok(card)
}

/// Save a card from `card_from_detail`: update `id`, or create it (empty `id`) in `chosen_book`,
/// else the default book, else a new "Contacts" book (a fresh account has none).
pub fn save_card(c: &Client, id: &str, mut card: Value, chosen_book: Option<String>) -> Result<(), String> {
    if !id.is_empty() {
        let (acc, id) = server_ref(c, id);
        return c.update("ContactCard/set", &acc, vec![(id, card)]).and_then(|(_, bad)| if bad.is_empty() { Ok(()) } else { Err(bad.join("; ")) });
    }
    // the local list may not be loaded yet: ask the server before creating a book
    let chosen = chosen_book.or_else(|| default_book_for(c));
    let (acc, book) = match chosen {
        Some(b) => server_ref(c, &b),
        None => {
            let acc = c.account_for(CAP);
            let book = c.call(json!([["AddressBook/set", {"accountId": acc, "create": {"b": {"name": "Contacts"}}, "onSuccessSetIsDefault": "#b"}, "a"]]))
            .and_then(|r| r[0][1]["created"]["b"]["id"].as_str().map(String::from).ok_or_else(|| crate::jmap::set_error(&r[0][1]["notCreated"]["b"])))
            .map_err(|e| format!("No address book: {e}"))?;
            (acc, book)
        }
    };
    let obj = card.as_object_mut().ok_or("Not a card")?;
    obj.retain(|_, v| !v.is_null());
    obj.insert("@type".into(), json!("Card"));
    obj.insert("version".into(), json!("1.0"));
    obj.insert("addressBookIds".into(), json!({ book: true }));
    c.call(json!([["ContactCard/set", {"accountId": acc, "create": {"c": card}}, "s"]]))
        .and_then(|r| if r[0][1]["created"]["c"].is_object() { Ok(()) } else { Err(crate::jmap::set_error(&r[0][1]["notCreated"]["c"])) })
}

pub fn delete_card(c: &Client, id: &str) -> Result<(), String> {
    if id.is_empty() { return Ok(()); }
    let (acc, id) = server_ref(c, id);
    card_set_in(c, &acc, json!({"destroy": [id]}))
}

// ---------------- groups & categories (context menus, sidebar) ----------------

/// The groups (id, name) and whether the contact is a member of each.
pub fn groups_for(_: &str) -> Vec<(String, String, bool)> { Vec::new() }

pub fn keywords_of(contact: &str) -> Vec<String> {
    ST.with(|s| s.borrow().cards.iter().find(|c| c["id"] == contact).map(keywords).unwrap_or_default())
}

/// The key a group lists this contact under: its uid, else its id (Bulwark `contact.uid || id`).
pub fn uid_of(contact: &str) -> Option<String> {
    ST.with(|s| s.borrow().cards.iter().find(|c| c["id"] == contact).map(|c| c["uid"].as_str().filter(|u| !u.is_empty()).unwrap_or(contact).to_string()))
}

pub fn group_name(_: &str) -> String { String::new() }

/// (name, is default) of an address book.
pub fn book(id: &str) -> Option<Value> { ST.with(|s| s.borrow().books.iter().find(|b| b["id"] == id).cloned()) }

pub fn book_info(id: &str) -> Option<(String, bool)> {
    ST.with(|s| s.borrow().books.iter().find(|b| b["id"] == id).map(|b| (b["name"].as_str().unwrap_or("Address book").to_string(), b["isDefault"] == true)))
}

/// The loaded books' default (the one marked default, else the first). UI thread.
pub fn default_book() -> Option<String> {
    let account = account();
    ST.with(|s| default_book_in(&s.borrow().books.iter().filter(|b| {
        account.as_ref().is_none_or(|a| source(b) == a)
    }).cloned().collect::<Vec<_>>()))
}

/// The default of `books`: the one marked default, else the first.
pub fn default_book_in(books: &[Value]) -> Option<String> {
    books.iter().find(|b| b["isDefault"] == true).or(books.first()).and_then(|b| b["id"].as_str().map(String::from))
}

/// The cards of `cards` carrying a category.
fn with_keyword<'a>(cards: &'a [Value], k: &str) -> Vec<&'a Value> {
    cards.iter().filter(|c| keywords(c).iter().any(|x| x == k)).collect()
}

fn ptr(k: &str) -> String { k.replace('~', "~0").replace('/', "~1") }

/// A ContactCard/set call; the first refused create, update or destroy is the error.
fn card_set_in(c: &Client, acc: &str, args: Value) -> Result<(), String> {
    let mut a = args;
    a["accountId"] = json!(acc);
    let r = c.call(json!([["ContactCard/set", a, "s"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    for k in ["notCreated", "notUpdated", "notDestroyed"] {
        if let Some(e) = r[0][1][k].as_object().and_then(|m| m.values().next()) { return Err(crate::jmap::set_error(e)); }
    }
    Ok(())
}

pub fn patch_card(c: &Client, id: &str, patch: Value) -> Result<(), String> {
    let (acc, id) = server_ref(c, id);
    card_set_in(c, &acc, json!({"update": {id: patch}}))
}

/// The patch adding `uid` to `group` or taking it out (removing drops the key the group actually
/// uses: bare uid, urn:uuid: or id). `None`: nothing to change.
pub fn member_patch(group: &Value, uid: &str, on: bool) -> Option<Value> {
    let keys: Vec<String> = if on { vec![uid.to_string()] } else {
        group["members"].as_object().map(|m| m.keys().filter(|k| bare(k) == bare(uid)).cloned().collect()).unwrap_or_default()
    };
    if keys.is_empty() { return None; }
    let mut patch = serde_json::Map::new();
    for k in keys { patch.insert(format!("members/{}", ptr(&k)), if on { json!(true) } else { Value::Null }); }
    Some(Value::Object(patch))
}

/// The card's whole keywords map with `set` added and `clear` taken off; Stalwart refuses a
/// `keywords/x` patch when the card has no keywords yet, so Bulwark sends the whole map too.
pub fn keywords_with(card: &Value, set: &[&str], clear: &[&str]) -> Value {
    let mut m: serde_json::Map<String, Value> = card["keywords"].as_object().cloned().unwrap_or_default();
    for k in clear { m.remove(*k); }
    for &name in set {
        if name != FAVOURITE {
            let key = category_key(name);
            m.retain(|existing, on| *on != true || existing == name || existing == FAVOURITE || category_key(existing) != key);
        }
        m.insert(name.to_owned(), json!(true));
    }
    if m.is_empty() { Value::Null } else { Value::Object(m) }
}

/// Set or clear category `k` on `card` (the loaded copy: [`card`] on the UI thread), keeping its
/// other categories.
pub fn set_keyword(c: &Client, card: &Value, k: &str, on: bool) -> Result<(), String> {
    let id = card["id"].as_str().ok_or("No such contact")?;
    let kw = if on { keywords_with(card, &[k], &[]) } else { keywords_with(card, &[], &[k]) };
    patch_card(c, id, json!({"keywords": kw}))
}

/// The update renaming category `old` to `new` on every card of `cards` that has it; `None`
/// when none has it.
pub fn rename_keyword_update(cards: &[Value], old: &str, new: &str) -> Option<Value> {
    let mut upd = serde_json::Map::new();
    for card in with_keyword(cards, old) {
        if let Some(id) = card["id"].as_str() { upd.insert(id.into(), json!({"keywords": keywords_with(card, &[new], &[old])})); }
    }
    (!upd.is_empty()).then_some(Value::Object(upd))
}

/// The update taking category `k` off every card of `cards` that has it.
pub fn delete_keyword_update(cards: &[Value], k: &str) -> Option<Value> {
    let mut upd = serde_json::Map::new();
    for card in with_keyword(cards, k) {
        if let Some(id) = card["id"].as_str() { upd.insert(id.into(), json!({"keywords": keywords_with(card, &[], &[k])})); }
    }
    (!upd.is_empty()).then_some(Value::Object(upd))
}

/// Rename a category on every contact of `cards` (the loaded ones: [`cards`] on the UI thread)
/// that has it (Bulwark renameKeyword). The list's filter follows with [`keyword_renamed`].
pub fn rename_keyword(c: &Client, cards: &[Value], old: &str, new: &str) -> Result<(), String> {
    if let Some(u) = rename_keyword_update(cards, old, new) { patch_cards(c, u)?; }
    Ok(())
}

/// Take a category off every contact of `cards` that has it (Bulwark deleteCategory). The list's
/// filter follows with [`keyword_deleted`].
pub fn delete_keyword(c: &Client, cards: &[Value], k: &str) -> Result<(), String> {
    if let Some(u) = delete_keyword_update(cards, k) { patch_cards(c, u)?; }
    Ok(())
}

fn patch_cards(c: &Client, update: Value) -> Result<(), String> {
    let mut batches: HashMap<String, serde_json::Map<String, Value>> = HashMap::new();
    for (id, patch) in update.as_object().into_iter().flatten() {
        let (account, id) = server_ref(c, id);
        batches.entry(account).or_default().insert(id, patch.clone());
    }
    for (account, batch) in batches {
        for chunk in batch.into_iter().collect::<Vec<_>>().chunks(c.max_set()) {
            card_set_in(c, &account, json!({"update": chunk.iter().cloned().collect::<serde_json::Map<_, _>>()}))?;
        }
    }
    Ok(())
}

/// A category was renamed: a list filtered by it follows (UI thread).
pub fn keyword_renamed(old: &str, new: &str) {
    ST.with(|s| { let mut s = s.borrow_mut(); if s.filter == format!("kw:{old}") { s.filter = format!("kw:{new}"); } });
}

/// A category was deleted: a list filtered by it shows everyone again (UI thread).
pub fn keyword_deleted(k: &str) {
    if ST.with(|s| s.borrow().filter == format!("kw:{k}")) { set_filter(""); }
}

/// Whether a card is loaded.
pub fn has_card(id: &str) -> bool {
    ST.with(|s| s.borrow().cards.iter().any(|c| c["id"] == id))
}

/// (name, first address) of every loaded card with an address, for search suggestions.
pub fn people() -> Vec<(String, String)> {
    ST.with(|s| s.borrow().cards.iter().filter_map(|c| first(c, "emails", "address").map(|e| (full_name(c), e))).collect())
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use crate::livesync::Delta;

    #[test]
    fn editing_the_name_retains_a_yearless_birthday() {
        let form = ContactDetail { name: "Edited".into(), birthday: "--02-29".into(), ..Default::default() };
        let card = card_from_detail(&form).unwrap();
        let date = &card["anniversaries"]["b1"]["date"];
        assert_eq!(birthday_text(date), "--02-29");
        assert!(date.get("year").is_none());
    }

    #[test]
    fn contacts_loads_only_the_primary_address_book_account() {
        let mut c = Client::fake("https://mail.example.test", "A", &[CAP], |calls| {
            Ok(calls.as_array().unwrap().iter().map(|call| {
                let account = call[1]["accountId"].as_str().unwrap();
                assert_eq!(account, "B");
                let mut body = json!({"accountId":account,"state":"s"});
                match call[0].as_str().unwrap() {
                    "ContactCard/query" => { body["ids"] = json!(["same"]); body["total"] = json!(1); }
                    "ContactCard/get" => {
                        body["list"] = if call[1]["ids"] == json!([]) { json!([]) } else {
                            json!([{"id":"same","name":{"full":account},"addressBookIds":{"book":true}}])
                        };
                    }
                    "AddressBook/get" => { body["list"] = json!([{"id":"book","myRights":{"mayWrite":true}}]); }
                    _ => panic!("unexpected method"),
                }
                json!([call[0],body,call[2]])
            }).collect())
        });
        c.session["primaryAccounts"][CAP] = json!("B");
        c.session["accounts"] = json!({"A":{"accountCapabilities":{}},"B":{"accountCapabilities":{CAP:{}}},"C":{"accountCapabilities":{CAP:{}}}});
        c.set_live_session(c.session.clone());
        let loaded = fetch(&c).unwrap().unwrap();
        assert!(loaded.complete());
        assert_eq!(loaded.states.len(), 2);
        assert_eq!(loaded.cards.len(), 1);
        assert_eq!(loaded.cards[0]["id"], "same");
        assert_eq!(loaded.books.len(), 1);
        assert_eq!(loaded.books[0]["id"], "book");
        assert_eq!(source(&loaded.cards[0]), "B");
    }

    #[test]
    fn a_book_that_lost_write_access_is_rejected_before_contact_set() {
        let c = Client::fake("https://mail.example.test", "A", &[CAP], |calls| {
            let call = &calls[0];
            assert_eq!(call[0], "AddressBook/get");
            assert_eq!(call[1]["accountId"], "B");
            assert_eq!(call[1]["ids"], json!(["book"]));
            Ok(vec![json!(["AddressBook/get", {"accountId":"B","list":[{"id":"book","myRights":{"mayWrite":false}}]}, "g"])])
        });
        let form = crate::contacts_x::Form { given: "Contact".into(), ..Default::default() };
        let error = crate::contacts_x::save_contact(&c, None, &form, &[], &crate::contacts_x::PhotoEdit::Unchanged, Some("B~book".into())).unwrap_err();
        assert!(error.contains("writable address book"));
    }

    #[test]
    fn live_deltas_update_books_cards_and_groups() {
        let mut books = vec![json!({"id": "b1", "name": "Personal"}), json!({"id": "b2", "name": "Old"})];
        let mut all = vec![json!({"id": "k1", "name": {"full": "Ann"}, "emails": {"e": {"address": "a@example.test"}}}), json!({"id": "g1", "kind": "group", "name": {"full": "Team"}})];
        let ds = vec![
            ("AddressBook".to_string(), "A".to_string(), "s".to_string(), Delta { destroyed: vec!["b2".into()], fetched: vec![json!({"id": "b3", "name": "Work"})], state: "t".into() }),
            ("ContactCard".to_string(), "A".to_string(), "s".to_string(), Delta { destroyed: vec!["g1".into()], fetched: vec![json!({"id": "k1", "name": {"full": "Ann B"}}), json!({"id": "k2", "name": {"full": "Cy"}})], state: "t".into() }),
        ];
        apply_deltas(&mut books, &mut all, "A", &ds);
        assert_eq!(books.iter().map(|b| b["id"].as_str().unwrap()).collect::<Vec<_>>(), ["b1", "b3"]);
        assert_eq!(all.iter().map(|c| full_name(c)).collect::<Vec<_>>(), ["Ann B", "Cy"]);
        assert!(all[0].get("emails").is_none(), "an updated card is replaced whole");
    }

    #[test]
    fn a_dropped_load_takes_the_client_back_only_when_its_login_left() {
        // a newer load of the same login overtook this one: the view keeps its client, so the
        // Directory, the contact panel and the notices keep working
        assert!(!drop_client(true, true));
        // the login it was for is gone: the view must not keep pointing at it
        assert!(drop_client(true, false));
        // the client is already the newer load's: nothing of this load's to take back
        assert!(!drop_client(false, true));
        assert!(!drop_client(false, false));
    }
}

#[cfg(test)]
mod write_tests {
    use super::*;

    #[test]
    fn keyword_changes_keep_the_other_categories() {
        let card = json!({"id": "c1", "keywords": {"work": true, "golf": true}});
        assert_eq!(keywords_with(&card, &["vip"], &[]), json!({"work": true, "golf": true, "vip": true}));
        assert_eq!(keywords_with(&card, &[], &["golf"]), json!({"work": true}));
        assert_eq!(keywords_with(&json!({"id": "c2"}), &[], &["x"]), Value::Null);
        let cards = vec![card, json!({"id": "c2", "keywords": {"golf": true}}), json!({"id": "c3"})];
        assert_eq!(rename_keyword_update(&cards, "golf", "tennis").unwrap(), json!({
            "c1": {"keywords": {"work": true, "tennis": true}}, "c2": {"keywords": {"tennis": true}}}));
        assert_eq!(delete_keyword_update(&cards, "work").unwrap(), json!({"c1": {"keywords": {"golf": true}}}));
        assert!(delete_keyword_update(&cards, "none").is_none());
    }

    #[test]
    fn removing_a_member_uses_the_groups_own_key() {
        let g = json!({"id": "g1", "members": {"urn:uuid:abc": true, "def": true}});
        assert_eq!(member_patch(&g, "abc", false).unwrap(), json!({"members/urn:uuid:abc": null}));
        assert_eq!(member_patch(&g, "xyz", true).unwrap(), json!({"members/xyz": true}));
        assert!(member_patch(&g, "xyz", false).is_none(), "not a member: nothing to send");
    }

    #[test]
    fn the_default_book_is_the_marked_one_else_the_first() {
        assert_eq!(default_book_in(&[json!({"id": "a"}), json!({"id": "b", "isDefault": true})]).as_deref(), Some("b"));
        assert_eq!(default_book_in(&[json!({"id": "a"})]).as_deref(), Some("a"));
        assert_eq!(default_book_in(&[]), None);
    }

    #[test]
    fn search_matches_extended_fields_and_phone_formatting() {
        let books = vec![json!({"id": "b1", "name": "Personal", "isDefault": true})];
        let cards = vec![
            json!({
                "id": "c-carol", "addressBookIds": {"b1": true},
                "name": {"full": "Carol Vance"},
                "nicknames": {"k0": {"name": "Rocket"}},
                "emails": {"e0": {"address": "carol@example.org"}},
                "organizations": {"o0": {"name": "Acme Corp", "units": [{"name": "Purchasing"}, {"name": "Logistics"}]}},
                "titles": {"t0": {"name": "Buyer", "kind": "title"}, "t1": {"name": "Auditor", "kind": "role"}},
                "phones": {
                    "p0": {"number": "+1 (555) 014-7000"},
                    "p1": {"number": "+1 555 0100 ext. 12"}
                },
                "addresses": {"a0": {"components": [
                    {"kind": "name", "value": "12 Example Street"},
                    {"kind": "locality", "value": "Springfield"},
                    {"kind": "postcode", "value": "97477"}
                ]}},
                "notes": {"n0": {"note": "Secret note only"}}
            }),
            json!({
                "id": "c-grace", "addressBookIds": {"b1": true},
                "name": {"components": [{"kind": "given", "value": "Grace"}, {"kind": "surname", "value": "Hopper"}]},
                "phones": {"p0": {"number": "030.123.4567"}, "p1": {"number": "+44 [20] 7946-0000"}},
                "addresses": {"a0": {"locality": "München", "region": "Bavaria", "country": "Germany"}}
            }),
        ];
        install(books, cards);
        set_filter("");
        let ids = |q: &str| -> Vec<String> {
            search(q);
            let shown: Vec<String> = shown_cards().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
            let rows: Vec<String> = contact_rows().iter().map(|r| r.id.clone()).collect();
            let mut s_sorted = shown.clone(); s_sorted.sort();
            let mut r_sorted = rows; r_sorted.sort();
            assert_eq!(s_sorted, r_sorted, "shown_cards and contact_rows must match for {q:?}");
            s_sorted
        };

        assert_eq!(ids(""), ["c-carol", "c-grace"]);
        assert_eq!(ids("   "), ["c-carol", "c-grace"]);
        // Name (full and components-only) and email
        assert_eq!(ids("carol"), ["c-carol"]);
        assert_eq!(ids("grace hopper"), ["c-grace"]);
        assert_eq!(ids("carol@example"), ["c-carol"]);
        // Nickname, company, departments, job title and role
        assert_eq!(ids("rocket"), ["c-carol"]);
        assert_eq!(ids("acme"), ["c-carol"]);
        assert_eq!(ids("purchasing"), ["c-carol"]);
        assert_eq!(ids("logistics"), ["c-carol"]);
        assert_eq!(ids("buyer"), ["c-carol"]);
        assert_eq!(ids("auditor"), ["c-carol"]);
        // Phone numbers ignoring spaces, dashes, brackets and dots when query is a number
        for q in ["5550147000", "555-014-7000", "(555) 014.7000", "+15550147", "1 555 0147", "ext. 12"] {
            assert_eq!(ids(q), ["c-carol"], "phone query {q:?}");
        }
        for q in ["030 123 4567", "030-123-4567", "44 20 7946", "[20] 7946.0000"] {
            assert_eq!(ids(q), ["c-grace"], "phone query {q:?}");
        }
        // Non-numeric or punctuation-only queries do not trigger separator-stripped phone matching
        assert_eq!(phone_query("room 555"), None);
        assert_eq!(phone_query("---"), None);
        assert_eq!(phone_query("()"), None);
        assert_eq!(phone_query("+"), None);
        assert!(ids("room 555").is_empty());
        assert!(ids("---").is_empty());
        assert!(ids("()").is_empty());
        // Postal address (structured components and flat fields)
        for q in ["example street", "springfield", "97477"] {
            assert_eq!(ids(q), ["c-carol"], "address query {q:?}");
        }
        for q in ["münchen", "MÜNCHEN", "bavaria", "germany"] {
            assert_eq!(ids(q), ["c-grace"], "address query {q:?}");
        }
        // Accent-insensitive search is intentionally not done here
        assert!(ids("munchen").is_empty());
        // Notes are not part of Bulwark 1.23 contact search
        assert!(ids("secret note").is_empty());
        search("");
    }

    #[test]
    fn trusted_senders_book_stays_out_of_all_uncat_dupes_and_search_but_opens_directly() {
        let books = vec![
            json!({"id": "b-main", "name": "Personal", "isDefault": true}),
            json!({"id": "b-trusted", "name": "Trusted Senders"}),
            json!({"id": "b-loose-case", "name": "trusted senders"}),
            json!({"id": "b-loose-sub", "name": "My Trusted Senders"}),
            json!({"id": "b-shared", "name": "Trusted Senders", "isShared": true}),
        ];
        let cards = vec![
            json!({"id": "c-alice", "addressBookIds": {"b-main": true}, "name": {"full": "Alice Smith"}, "emails": {"e0": {"address": "alice@example.com"}}}),
            json!({"id": "c-trusted-alice", "addressBookIds": {"b-trusted": true}, "name": {"full": "Alice Smith"}, "emails": {"e0": {"address": "alice@example.com"}}}),
            json!({"id": "c-trusted-news", "addressBookIds": {"b-trusted": true}, "name": {"full": "Newsletter"}, "emails": {"e0": {"address": "news@example.org"}}}),
            json!({"id": "c-in-both", "addressBookIds": {"b-main": true, "b-trusted": true}, "name": {"full": "Bob Jones"}, "emails": {"e0": {"address": "bob@example.com"}}, "keywords": {"vip": true}}),
            json!({"id": "c-loose-case", "addressBookIds": {"b-loose-case": true}, "name": {"full": "Cara"}, "emails": {"e0": {"address": "cara@example.org"}}}),
            json!({"id": "c-loose-sub", "addressBookIds": {"b-loose-sub": true}, "name": {"full": "Dan"}, "emails": {"e0": {"address": "dan@example.org"}}}),
            json!({"id": "c-shared", "addressBookIds": {"b-shared": true}, "name": {"full": "Eve"}, "emails": {"e0": {"address": "eve@example.org"}}}),
        ];
        install(books, cards);
        set_filter("");
        search("");

        // Sidebar counts: All contacts, No category and Duplicates exclude trusted-only cards;
        // loose book names and shared books are untouched; Trusted Senders book keeps its own row/count.
        let (rows, _) = nav_rows();
        let count_of = |kind: &str, id: &str| rows.iter().find(|r| r.kind == kind && r.id == id).map(|r| r.count.as_str());
        assert_eq!(count_of("all", ""), Some("5"));
        assert_eq!(count_of("uncat", ""), Some("4"));
        assert_eq!(count_of("book", "b-trusted"), Some("3"));
        assert_eq!(count_of("dupes", ""), None, "trusted sender matching Alice is not a duplicate");

        let ids = || -> Vec<String> {
            let mut shown: Vec<String> = shown_cards().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
            let mut list: Vec<String> = contact_rows().iter().map(|r| r.id.clone()).collect();
            shown.sort();
            list.sort();
            assert_eq!(shown, list);
            shown
        };

        // All contacts shows real contacts (including a real contact sharing an email with a trusted sender,
        // a card filed in both books, and cards in loosely-named or shared books)
        assert_eq!(ids(), ["c-alice", "c-in-both", "c-loose-case", "c-loose-sub", "c-shared"]);

        // Search inside All contacts follows the same rule
        search("news@example.org");
        assert!(ids().is_empty());
        search("alice@example.com");
        assert_eq!(ids(), ["c-alice"]);
        search("");

        // No category excludes trusted-only cards and categorized cards
        set_filter("uncat");
        assert_eq!(ids(), ["c-alice", "c-loose-case", "c-loose-sub", "c-shared"]);

        // Opening the Trusted Senders book itself shows its cards and searches them
        set_filter("book:b-trusted");
        assert_eq!(ids(), ["c-in-both", "c-trusted-alice", "c-trusted-news"]);
        search("news@example.org");
        assert_eq!(ids(), ["c-trusted-news"]);

        set_filter("");
        search("");
    }
}

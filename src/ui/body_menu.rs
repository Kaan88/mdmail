//! The message body's own right-click menu (v29-bodymenu). WebView2's default menu is off in the
//! reader's page (`webview::lock_down`: it offered Save page as, Print and the like on untrusted
//! mail), so the app draws its own: the window's menu (`Shell.menu`, its shadow and fade), opened
//! at the pointer with what was clicked.
//!
//! The page side is [`JS`], added to the page shell after `mailview::SHELL_JS`. The shell calls
//! `__bb.menuAttach(doc)` for every message document it shows (`fix`); a trusted `contextmenu`
//! event in it is cancelled and reported as `ctx:{json}` through the shell's own IPC channel
//! (`window.ipc`, which only the shell realm has: a message's own scripts never run, the frame's
//! CSP admits only our hashed scripts). Everything in that report comes from the message, so it
//! is untrusted: [`parse`] caps every length, keeps web links to http/https, mail links to
//! `mailto:` that `crate::mailto` reads, pictures to `data:image/...;base64` of a raster type or
//! an http/https address, refuses bidi and invisible format characters in addresses and strips
//! them from text, and drops anything else. A report that cannot be read whole (too long, broken
//! text) still opens the menu without what could not be read. Nothing in it is ever run: links go
//! through the click path (`WebEvent::Link`, `webview::link_action`, links off in a reported
//! message), text goes to the clipboard, a search or a quote.
//!
//! The pieces that are not the window's: the hit ([`Hit`]), the menu's rows ([`entries`]), the
//! commands ([`BodyCmd`]), which page asked ([`BodyPage`]), and the picture bytes (inline ones
//! decoded, remote ones fetched through `feed_guard`: no local or private address, the system's
//! proxy, the page's own user agent).
use serde_json::Value;

/// The longest selection taken (characters): more is cut there.
pub const MAX_SEL: usize = 1_000_000;
/// The longest link or picture address kept.
pub const MAX_URL: usize = 4096;
/// The longest link text kept.
pub const MAX_LINK_TEXT: usize = 1000;
/// The longest inline picture (`data:` URL, characters).
pub const MAX_DATA_IMG: usize = 8 * 1024 * 1024;
/// The longest report read whole (bytes); a longer one is read without its selection and picture.
pub const MAX_REPORT: usize = MAX_SEL * 4 + MAX_DATA_IMG + 64 * 1024;
/// The largest picture fetched or decoded (bytes).
pub const MAX_IMG_BYTES: usize = 20 * 1024 * 1024;
/// The most pixels a picture may have to be copied (its RGBA copy is 4 bytes a pixel).
pub const MAX_PIXELS: u64 = 16_000_000;

/// The page side: attached to each message document by the shell (`fix` calls `menuAttach`).
/// Reads go through prototype members saved before any message exists (as in the shell: a
/// message can name its elements to shadow members). `menuKey` (Shift+F10, from the app),
/// `ctxAt` and `selectText` (the automation channel) and `selectAll` are called by the app only.
/// The report's keys come in a fixed order (point first, picture last), so the app can still read
/// its head when the rest cannot be read; a report over the budget drops its picture, then its
/// selection; a cut never leaves half a surrogate pair.
pub const JS: &str = r#"(function(){
var B=window.__bb;if(!B)return;
var DP=Document.prototype,EP=Element.prototype,NP=Node.prototype,EvP=Event.prototype,MP=MouseEvent.prototype,SP=Selection.prototype,RP=Range.prototype;
function g(o,n){var d=Object.getOwnPropertyDescriptor(o,n);return d&&d.get}
var closest=EP.closest,gSel=DP.getSelection,selStr=SP.toString,rangeAt=SP.getRangeAt,gCount=g(SP,'rangeCount'),gColl=g(SP,'isCollapsed'),
selAll=SP.selectAllChildren,addRange=SP.addRange,remAll=SP.removeAllRanges,rBCR=RP.getBoundingClientRect,gCAC=g(RP,'commonAncestorContainer'),setStart=RP.setStart,setEnd=RP.setEnd,
mkRange=DP.createRange,eBCR=EP.getBoundingClientRect,gBody=g(DP,'body'),gActive=g(DP,'activeElement'),efp=DP.elementFromPoint,
mkWalk=DP.createTreeWalker,wNext=TreeWalker.prototype.nextNode,gData=g(CharacterData.prototype,'data'),
gType=g(NP,'nodeType'),gPar=g(NP,'parentElement'),gOwner=g(NP,'ownerDocument'),gTag=g(EP,'tagName'),
gAHref=g(HTMLAnchorElement.prototype,'href'),gArHref=g(HTMLAreaElement.prototype,'href'),
gISrc=g(HTMLImageElement.prototype,'currentSrc'),gINW=g(HTMLImageElement.prototype,'naturalWidth'),gIDone=g(HTMLImageElement.prototype,'complete'),
gText=g(HTMLElement.prototype,'innerText'),gTC=g(NP,'textContent'),gCD=g(HTMLIFrameElement.prototype,'contentDocument'),
gopd=Object.getOwnPropertyDescriptor,gTarget=g(EvP,'target'),prevent=EvP.preventDefault,gX=g(MP,'clientX'),gY=g(MP,'clientY'),gBtn=g(MP,'button'),
addL=EventTarget.prototype.addEventListener,stringify=JSON.stringify,
MAXSEL=1000000,MAXURL=4096,MAXTXT=1000,MAXIMG=8388608,MAXREP=9500000;
function post(m){try{window.ipc.postMessage(m)}catch(e){}}
// whether an event came from the user: `isTrusted` is [LegacyUnforgeable], an own non-configurable
// accessor of each event (Event.prototype has none: a getter saved from there is undefined and
// throws), read off the event through the saved descriptor reader
function tr(e){try{var d=gopd(e,'isTrusted'),gt=d&&d.get;return !!gt&&gt.call(e)===true}catch(x){return false}}
// a cut that ends in the first half of a surrogate pair drops that half (a lone one is no text)
function cut(s,n){s=typeof s==='string'?s:'';if(s.length<=n)return s;s=s.slice(0,n);var c=s.charCodeAt(s.length-1);return c>=0xD800&&c<=0xDBFF?s.slice(0,-1):s}
function el(n){try{return !n?null:gType.call(n)===1?n:gPar.call(n)}catch(e){return null}}
// the frame on screen and its document (a report from another frame is not sent)
function doc(){var c=B.cur&&B.cur();if(!c)return null;try{return [c,gCD.call(c)]}catch(e){return null}}
function selText(d){try{var s=gSel.call(d);return !s||gColl.call(s)?'':selStr.call(s)}catch(e){return ''}}
// where a menu asked for from the keyboard opens: under the selection, else under the focused element
function anchor(d){try{var s=gSel.call(d);if(s&&!gColl.call(s)&&gCount.call(s)>0){var r=rBCR.call(rangeAt.call(s,0));return [r.left,r.bottom]}
var a=gActive.call(d);if(a&&a!==gBody.call(d)){var q=eBCR.call(a);return [q.left+4,q.bottom]}}catch(e){}return [16,16]}
function hit(d,t,x,y,k){var cd=doc();if(!cd||cd[1]!==d)return;
var o={s:cd[0]._s||0,x:x,y:y,k:k?1:0,href:'',lt:'',q:0,ok:0,tr:0,sel:'',img:''},e0=el(t),v=selText(d);
if(e0){try{var a=closest.call(e0,'a[href],area[href]');if(a){var h=gTag.call(a)==='AREA'?gArHref.call(a):gAHref.call(a);
if(typeof h==='string'&&h.length<=MAXURL)o.href=h;var lt='';try{lt=gText.call(a)}catch(e){lt=gTC.call(a)}o.lt=cut(lt,MAXTXT)}}catch(e){}
try{o.q=closest.call(e0,'blockquote,details,.gmail_quote')?1:0}catch(e){}
try{var im=closest.call(e0,'img');if(im){var src=gISrc.call(im);if(typeof src==='string'&&src.length<=MAXIMG)o.img=src;o.ok=gIDone.call(im)&&gINW.call(im)>0?1:0}}catch(e){}}
if(v.length>MAXSEL){v=cut(v,MAXSEL);o.tr=1}o.sel=v;
var j=stringify(o);if(j.length>MAXREP){o.img='';j=stringify(o);if(j.length>MAXREP){o.sel='';o.tr=1;j=stringify(o)}}
post('ctx:'+j)}
// the right button's menu has `button` 2; the keyboard's (the Menu key, Shift+F10) has -1 and
// opens under the selection, or under the focused element
function cm(e){try{if(!tr(e))return;prevent.call(e);var t=gTarget.call(e),d=gOwner.call(t)||t,kb=gBtn.call(e)!==2,
p=kb?anchor(d):[gX.call(e),gY.call(e)];hit(d,t,p[0],p[1],kb)}catch(x){}}
B.menuAttach=function(d){try{addL.call(d,'contextmenu',cm,true)}catch(e){}};
// the shell's own document: the keyboard is there after F6 into the page (the Menu key, Shift+F10)
// and a right-click lands there over a Copy code button. A trusted keyboard one opens the open
// message's menu as from its page; the right button's opens nothing (a button has no menu)
function shellCm(e){try{if(!tr(e))return;prevent.call(e);if(gBtn.call(e)!==2)B.menuKey()}catch(x){}}
addL.call(document,'contextmenu',shellCm,true);
// from the keyboard the target is the selection's (a link or quote it is in), else the focused element
B.menuKey=function(){var cd=doc();if(!cd)return;var d=cd[1];try{var a=gActive.call(d)||gBody.call(d),s=gSel.call(d);
if(s&&!gColl.call(s)&&gCount.call(s)>0)a=gCAC.call(rangeAt.call(s,0));var p=anchor(d);hit(d,a,p[0],p[1],true)}catch(e){}};
B.ctxAt=function(x,y){var cd=doc();if(!cd)return;try{var t=efp.call(cd[1],x,y);if(t)hit(cd[1],t,x,y,false)}catch(e){}};
B.selectAll=function(){var cd=doc();if(!cd)return;try{selAll.call(gSel.call(cd[1]),gBody.call(cd[1]))}catch(e){}};
B.selectText=function(s){var cd=doc();if(!cd)return false;var d=cd[1];try{var w=mkWalk.call(d,gBody.call(d),4),n;
while((n=wNext.call(w))){var i=gData.call(n).indexOf(s);if(i>=0){var r=mkRange.call(d);setStart.call(r,n,i);setEnd.call(r,n,i+s.length);
var sl=gSel.call(d);remAll.call(sl);addRange.call(sl,r);return true}}}catch(e){}return false};
})();"#;

/// Which page a report came from: the reader's page, or (the conversation view's per-message
/// pages, v29-thread) the card of message `id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyPage {
    Reader,
    Card(String),
}

/// A web link or a mail link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// http or https.
    Web(String),
    /// `mailto:`, with the first address it writes to, how many other recipients it has, and
    /// whether it fills in a subject or a text.
    Mail { url: String, address: String, more: usize, subject: bool, body: bool },
}

/// Where a picture's bytes are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImgSrc {
    /// Inline (`data:image/png;base64,...`, the reader's `cid:` pictures): its type and base64.
    Data { mime: String, b64: String },
    /// An http or https address (loaded only when the message's remote content is).
    Remote(String),
}

/// A picture under the pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Img {
    pub src: ImgSrc,
    /// The page has it (loaded with a size): a blocked remote picture has not.
    pub loaded: bool,
}

/// What was right-clicked, as validated from the page's report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hit {
    /// The page's show number (a report of a page no longer on screen is dropped).
    pub seq: u64,
    /// The point in the page (CSS px from its top left).
    pub x: f32,
    pub y: f32,
    /// Asked for from the keyboard (Shift+F10, the Menu key): at the selection, not the pointer.
    pub keyboard: bool,
    pub selection: String,
    /// The selection exactly as selected (joiners and direction marks kept, capped at
    /// [`MAX_SEL`]): what Copy puts on the clipboard. `selection` is for labels and previews.
    pub raw: String,
    /// The selection was cut at [`MAX_SEL`].
    pub cut: bool,
    pub link: Option<Link>,
    pub link_text: String,
    pub image: Option<Img>,
    /// In a quoted block (the history of a reply).
    pub quoted: bool,
    /// The report could not be read whole: what it holds is its head only.
    pub partial: bool,
}

impl Hit {
    /// A hit in the native text body (a plain-text message the reader draws itself).
    pub fn text(selection: &str, keyboard: bool) -> Hit {
        Hit { selection: take_chars(selection, MAX_SEL), raw: take_chars(selection, MAX_SEL), cut: selection.chars().count() > MAX_SEL, keyboard, ..Hit::default() }
    }

    /// Whether anything is selected (not only white space).
    pub fn has_selection(&self) -> bool { !self.selection.trim().is_empty() }
}

fn take_chars(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) { Some((i, _)) => s[..i].to_string(), None => s.to_string() }
}

/// Bidi controls and invisible format characters: they can make an address or a label read as
/// something else (U+202E turns text around), so addresses with them are refused and text loses them.
pub fn is_format_char(c: char) -> bool {
    matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}')
}

/// Text from the page with the control and format characters (but tabs and line breaks) taken out.
fn clean_text(s: &str, max: usize) -> String {
    take_chars(s, max).chars().filter(|c| !is_format_char(*c) && (!c.is_control() || matches!(c, '\n' | '\t' | '\r'))).collect()
}

fn ci_prefix<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    (s.len() >= p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p)).then(|| &s[p.len()..])
}

/// A web link the menu may offer: http or https with a host, no white space, control or format
/// characters, at most [`MAX_URL`] long. Anything else (javascript:, data:, file:, ms-...) is None.
pub fn web_link(u: &str) -> Option<String> {
    let u = u.trim();
    if u.is_empty() || u.len() > MAX_URL || u.chars().any(|c| c.is_control() || c.is_whitespace() || is_format_char(c)) { return None; }
    let rest = ci_prefix(u, "https://").or_else(|| ci_prefix(u, "http://"))?;
    if rest.is_empty() || rest.starts_with(['/', '?', '#', '@']) { return None; }
    Some(u.to_string())
}

/// The host of a web link, for the Open link row, as the URL has it: an international name in
/// its ASCII (`xn--`) form, so a look-alike of another script shows as what it is.
pub fn link_host(u: &str) -> Option<String> {
    reqwest::Url::parse(u).ok()?.host_str().map(|h| h.trim_matches(['[', ']']).to_string())
}

/// Keep the full registered name, including tenants of private suffixes.
pub fn registrable_labels(labels: &[&str]) -> usize {
    let host = labels.join(".").to_ascii_lowercase();
    let n = labels.len();
    let registered = psl::domain_str(&host).map_or(n, |d| d.split('.').count());
    // Keep the original warnings below country namespaces such as co.fr
    // even where the PSL treats the second label as a registrant.
    const SECOND_LEVEL: [&str; 12] = ["co", "com", "net", "org", "gov", "ac", "edu", "or", "ne", "go", "gob", "nic"];
    if n >= 3 && labels[n - 1].len() == 2 && SECOND_LEVEL.contains(&labels[n - 2]) {
        registered.max(3)
    } else { registered }
}

/// A host for a row's hint: its right end, where the name that was registered is (the left end
/// can say anything: `www.paypal.com.secure-login.example.ru` belongs to `example.ru`). The
/// registrable name always shows whole, then as many labels to its left as fit in `max`
/// characters, an ellipsis on the left for the rest.
pub fn host_hint(host: &str, max: usize) -> String {
    let host = host.trim_end_matches('.');
    if host.chars().count() <= max || host.parse::<std::net::IpAddr>().is_ok() { return host.to_string(); }
    let labels: Vec<&str> = host.split('.').collect();
    let keep = registrable_labels(&labels);
    let mut shown = labels[labels.len() - keep..].join(".");
    for l in labels[..labels.len() - keep].iter().rev() {
        let next = format!("{l}.{shown}");
        if next.chars().count() + 1 > max { break; }
        shown = next;
    }
    format!("\u{2026}{shown}")
}

/// A plain address: no white space, control, format or special characters.
fn plain_address(a: &str) -> bool {
    a.len() <= 320 && a.contains('@') && !a.chars().any(|c| c.is_whitespace() || c.is_control() || is_format_char(c) || "<>\"'()[],;:\\".contains(c))
}

/// A mail link: `mailto:` that `crate::mailto` reads, with a plain first address and no format
/// characters in any address (also once percent-decoded).
pub fn mail_link(u: &str) -> Option<Link> {
    let u = u.trim();
    if u.len() > MAX_URL || u.chars().any(|c| c.is_control() || is_format_char(c)) { return None; }
    ci_prefix(u, "mailto:")?;
    let m = crate::mailto::parse(u)?;
    let address = m.to.first()?.trim().to_string();
    let all: Vec<&String> = m.to.iter().chain(&m.cc).chain(&m.bcc).collect();
    if !plain_address(&address) || all.iter().any(|a| a.chars().any(is_format_char)) { return None; }
    Some(Link::Mail { url: u.to_string(), address, more: all.len() - 1, subject: !m.subject.trim().is_empty(), body: !m.body.trim().is_empty() })
}

/// The raster types a picture may be copied or saved as (no SVG: it can carry script), and the
/// file extension for each.
pub fn image_ext(mime: &str) -> Option<&'static str> {
    match mime.to_ascii_lowercase().as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" | "image/pjpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        _ => None,
    }
}

/// A picture's address as the menu may use it: an inline raster `data:` picture in base64, or an
/// http/https address.
pub fn image_src(s: &str) -> Option<ImgSrc> {
    let s = s.trim();
    if let Some(rest) = ci_prefix(s, "data:") {
        if s.len() > MAX_DATA_IMG { return None; }
        let (meta, data) = rest.split_once(',')?;
        let meta = meta.to_ascii_lowercase();
        let mime = meta.strip_suffix(";base64")?;
        image_ext(mime)?;
        if data.is_empty() || !data.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')) { return None; }
        return Some(ImgSrc::Data { mime: mime.to_string(), b64: data.to_string() });
    }
    web_link(s).map(ImgSrc::Remote)
}

/// Reads a report object (all of it, or its head).
fn read(v: &Value, partial: bool) -> Option<Hit> {
    let o = v.as_object()?;
    let seq = o.get("s")?.as_u64()?;
    let num = |k: &str| o.get(k).and_then(Value::as_f64).filter(|f| f.is_finite()).unwrap_or(0.0).clamp(0.0, 100_000.0) as f32;
    let flag = |k: &str| o.get(k).is_some_and(|f| f.as_i64() == Some(1) || f.as_bool() == Some(true));
    let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("");
    let sel = text("sel");
    let href = text("href");
    let link = web_link(href).map(Link::Web).or_else(|| mail_link(href));
    let link_text = if link.is_some() { clean_text(text("lt"), MAX_LINK_TEXT).split_whitespace().collect::<Vec<_>>().join(" ") } else { String::new() };
    let image = image_src(text("img")).map(|src| Img { src, loaded: flag("ok") });
    Some(Hit {
        seq,
        x: num("x"),
        y: num("y"),
        keyboard: flag("k"),
        selection: clean_text(sel, MAX_SEL),
        raw: take_chars(sel, MAX_SEL),
        cut: flag("tr") || sel.chars().count() > MAX_SEL,
        link,
        link_text,
        image,
        quoted: flag("q"),
        partial,
    })
}

/// Reads the page's report (`ctx:` + JSON). Every value is checked: what fails its check is left
/// out, never passed on. A report that cannot be read whole (over [`MAX_REPORT`], or broken text
/// such as half a surrogate pair) is read by its head: the point and the link without the
/// selection and picture, else the point alone, so the menu still opens. None: not a report.
pub fn parse(json: &str) -> Option<Hit> {
    if json.len() <= MAX_REPORT {
        if let Some(h) = serde_json::from_str::<Value>(json).ok().and_then(|v| read(&v, false)) { return Some(h); }
    }
    // the keys come in a fixed order: `,"q":` follows the link, `,"href":` the point. A quote
    // inside a string is escaped, so these never match inside a value.
    for key in [",\"q\":", ",\"href\":"] {
        let Some(at) = json.find(key).filter(|at| *at <= 64 * 1024) else { continue };
        if let Some(h) = serde_json::from_str::<Value>(&format!("{}}}", &json[..at])).ok().and_then(|v| read(&v, true)) { return Some(h); }
    }
    None
}

/// A short form for a label: white space collapsed, format characters out, at most `n`
/// characters, an ellipsis when cut.
pub fn short(s: &str, n: usize) -> String {
    let t = s.chars().filter(|c| !is_format_char(*c)).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= n { t } else { format!("{}\u{2026}", t.chars().take(n.saturating_sub(1)).collect::<String>().trim_end()) }
}

/// The search for a selection: one quoted phrase (the search's own quoting), its quotes taken
/// out, at most 100 characters. None for an empty selection.
pub fn search_query(sel: &str) -> Option<String> {
    let t: String = short(sel, usize::MAX).chars().filter(|c| *c != '"').take(100).collect();
    let t = t.trim();
    (!t.is_empty()).then(|| format!("\"{t}\""))
}

/// What a row of the menu does (the message's own actions are the message menu's, `Pick::Do`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyCmd {
    Copy,
    ReplyQuote,
    Assistant(crate::assistant::prompts::PassageAsk),
    Search,
    SelectAll,
    OpenLink,
    CopyLink,
    CopyLinkText,
    ComposeTo,
    CopyAddress,
    AddContact,
    /// Add to contacts over a contact being edited (the question's answer).
    AddContactDiscard,
    CopyImage,
    SaveImage,
    CopyImageAddress,
    /// A question's Cancel: nothing.
    Dismiss,
}

impl BodyCmd {
    /// After this the keyboard goes back to the body (it stays where the user was); the others
    /// lead somewhere else (the browser, the composer, the search, Contacts).
    pub fn stays(&self) -> bool {
        matches!(self, BodyCmd::Copy | BodyCmd::SelectAll | BodyCmd::CopyLink | BodyCmd::CopyLinkText | BodyCmd::CopyAddress
            | BodyCmd::CopyImage | BodyCmd::SaveImage | BodyCmd::CopyImageAddress)
    }
}

/// What the rows depend on beyond the hit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ctx {
    /// The message's remote content loads (a remote picture's bytes may be fetched).
    pub remote_allowed: bool,
    /// There is a message to answer.
    pub can_answer: bool,
    /// The message's links are off (reported as phishing): its links neither open nor copy.
    pub links_off: bool,
}

/// The hint of a row a message's links being off turns off.
pub const LINKS_OFF_HINT: &str = "Links are off";

/// One row of the menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub cmd: BodyCmd,
    /// With its access key (`&`); text from the message is escaped (`&&`).
    pub label: String,
    pub icon: &'static str,
    pub hint: String,
    pub sep: bool,
    pub enabled: bool,
}

fn row(cmd: BodyCmd, label: impl Into<String>, icon: &'static str, hint: &str) -> Entry {
    Entry { cmd, label: label.into(), icon, hint: hint.into(), sep: false, enabled: true }
}

/// Whether a picture's bytes can be had: inline always; a remote one only when the message's
/// remote content loads and the page has it (a blocked picture is never fetched).
pub fn image_ready(img: &Img, remote_allowed: bool) -> bool {
    match img.src { ImgSrc::Data { .. } => true, ImgSrc::Remote(_) => remote_allowed && img.loaded }
}

/// The menu for a hit: the link's rows, the picture's, the selection's; with none of them,
/// Select all (the window adds the message's own actions under it).
pub fn entries(hit: &Hit, ctx: Ctx) -> Vec<Entry> {
    use crate::ui::icons;
    use mdshared_ui::glyph;
    let esc = mdshared_ui::menu::escape_access;
    let off = |e: Entry| if ctx.links_off { Entry { enabled: false, hint: LINKS_OFF_HINT.into(), ..e } } else { e };
    let mut groups: Vec<Vec<Entry>> = Vec::new();
    match &hit.link {
        Some(Link::Web(u)) => {
            // where it goes, before it is chosen
            let host = link_host(u).map(|h| host_hint(&h, 32)).unwrap_or_default();
            let mut g = vec![off(row(BodyCmd::OpenLink, "&Open link", glyph::OPEN_WITH, &host)), off(row(BodyCmd::CopyLink, "Copy link a&ddress", glyph::LINK, ""))];
            if !hit.link_text.trim().is_empty() { g.push(row(BodyCmd::CopyLinkText, "Copy link te&xt", glyph::COPY, "")); }
            groups.push(g);
        }
        Some(Link::Mail { address, more, subject, body, .. }) => {
            let label = match more { 0 => format!("&Compose to {}", esc(&short(address, 40))), n => format!("&Compose to {} +{n} more", esc(&short(address, 32))) };
            let hint = match (subject, body) { (true, true) => "with subject and text", (true, false) => "with subject", (false, true) => "with text", _ => "" };
            groups.push(vec![
                off(row(BodyCmd::ComposeTo, label, icons::EDIT, hint)),
                row(BodyCmd::CopyAddress, "Copy a&ddress", glyph::COPY, ""),
                row(BodyCmd::AddContact, "Add to co&ntacts", icons::USER, ""),
            ]);
        }
        None => {}
    }
    if let Some(img) = &hit.image {
        let ready = image_ready(img, ctx.remote_allowed);
        let mut g = vec![
            Entry { enabled: ready, ..row(BodyCmd::CopyImage, "Cop&y image", glyph::IMAGE, "") },
            Entry { enabled: ready, ..row(BodyCmd::SaveImage, "Sa&ve image as\u{2026}", glyph::SAVE_AS, "") },
        ];
        if matches!(img.src, ImgSrc::Remote(_)) { g.push(row(BodyCmd::CopyImageAddress, "Copy image addr&ess", glyph::LINK, "")); }
        groups.push(g);
    }
    if hit.has_selection() {
        let mut g = vec![row(BodyCmd::Copy, "&Copy", glyph::COPY, "Ctrl+C")];
        if ctx.can_answer { g.push(row(BodyCmd::ReplyQuote, "Reply &quoting selection", icons::REPLY, "")); }
        if search_query(&hit.selection).is_some() {
            g.push(row(BodyCmd::Search, format!("&Search mail for \u{201c}{}\u{201d}", esc(&short(&hit.selection, 24))), icons::SEARCH, ""));
        }
        g.push(row(BodyCmd::SelectAll, "Select a&ll", glyph::SELECT_ALL, "Ctrl+A"));
        groups.push(g);
    }
    if groups.is_empty() { groups.push(vec![row(BodyCmd::SelectAll, "Select a&ll", glyph::SELECT_ALL, "Ctrl+A")]); }
    let mut out = Vec::new();
    for (i, mut g) in groups.into_iter().enumerate() {
        if i > 0 { if let Some(first) = g.first_mut() { first.sep = true; } }
        out.append(&mut g);
    }
    // a selection over a link: the access keys of the two groups must not meet (Copy / Compose)
    if out.iter().filter(|e| e.label.contains("&C")).count() > 1 {
        for e in out.iter_mut().filter(|e| e.cmd == BodyCmd::Copy) { e.label = "C&opy".into(); }
    }
    out
}

/// Whether the menu has nothing special under the pointer (then the message's actions follow).
pub fn plain(hit: &Hit) -> bool { hit.link.is_none() && hit.image.is_none() && !hit.has_selection() }

/// A save name for a picture: the address's last part when it is a plain file name with the
/// picture's real extension, else `image.EXT`.
pub fn image_name(src: &ImgSrc, ext: &str) -> String {
    if let ImgSrc::Remote(u) = src {
        let path = u.split(['?', '#']).next().unwrap_or("");
        let last = path.rsplit('/').next().unwrap_or("");
        let ok = !last.is_empty() && last.len() <= 80 && last.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && !last.starts_with('.') && last.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext) || (ext == "jpg" && e.eq_ignore_ascii_case("jpeg")));
        if ok { return last.to_string(); }
    }
    format!("image.{ext}")
}

/// An inline picture's bytes and its real type (from the bytes, not the address's claim);
/// base64 with or without its padding.
pub fn data_bytes(b64: &str) -> Result<(Vec<u8>, &'static str), String> {
    use base64::engine::{general_purpose::GeneralPurpose, general_purpose::GeneralPurposeConfig, DecodePaddingMode};
    use base64::Engine;
    const LAX: GeneralPurpose = GeneralPurpose::new(&base64::alphabet::STANDARD, GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent));
    let bytes = LAX.decode(b64.trim_end_matches('=')).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_IMG_BYTES { return Err("the picture is too large".into()); }
    let ext = sniff_ext(&bytes).ok_or("not a picture")?;
    Ok((bytes, ext))
}

/// The page's own user agent (the reader's WebView2 sets it once made), for a picture fetched
/// again: the server sees what it saw when the page loaded it.
static WEB_UA: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The view's user agent, once known.
pub fn set_user_agent(ua: &str) {
    let ua: String = ua.chars().filter(|c| !c.is_control()).take(512).collect();
    if !ua.trim().is_empty() { let _ = WEB_UA.set(ua); }
}

fn user_agent() -> String { WEB_UA.get().cloned().unwrap_or_else(|| "mdmail".into()) }

/// A remote picture's bytes (the message's remote content loads: the page already has it), on a
/// worker: every address, the first and each redirect, is checked by `feed_guard` (no loopback,
/// private, link-local or unique-local address, for a name every address it resolves to); with no
/// proxy the connection goes to exactly the checked addresses, through the system's proxy (its
/// script too) when it has one. At most [`MAX_IMG_BYTES`]; the type from the bytes.
pub fn fetch_image(url: &str) -> Result<(Vec<u8>, &'static str), String> {
    use crate::feed_guard::{plan_hop, system_resolve, MAX_REDIRECTS};
    use std::io::Read;
    let start = web_link(url).ok_or("not a web address")?;
    let ua = user_agent();
    let mut url = reqwest::Url::parse(&start).map_err(|_| "not a web address".to_string())?;
    // one proxy decision per scheme, host and port (a proxy script can be slow to ask)
    let mut proxies: std::collections::HashMap<String, Option<String>> = std::collections::HashMap::new();
    for hop_no in 0..=MAX_REDIRECTS {
        let key = format!("{}://{}:{}", url.scheme(), url.host_str().unwrap_or(""), url.port_or_known_default().unwrap_or(0));
        let proxy = proxies.entry(key).or_insert_with(|| crate::platform::proxy_for(url.as_str())).clone();
        // through a proxy the name is the proxy's to resolve (a proxy-only network resolves
        // nothing here): only what the address itself says is checked, an IP address or a local
        // name; with no proxy every address the name resolves to is checked and the connection
        // pinned to them
        let hop = match &proxy {
            Some(_) => plan_hop(&url, &any_public),
            None => plan_hop(&url, &system_resolve),
        }.map_err(|r| picture_refusal(&r, hop_no > 0))?;
        let mut b = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(20)).user_agent(ua.as_str())
            .redirect(reqwest::redirect::Policy::none()).no_proxy();
        match &proxy {
            Some(p) => b = b.proxy(reqwest::Proxy::all(p).map_err(|e| e.to_string())?),
            None => if let Some(pin) = &hop.pin { b = b.resolve_to_addrs(&hop.host, pin); },
        }
        // a picture's address never sends a name and password
        let resp = b.build().map_err(|e| e.to_string())?.get(hop.url.clone()).send().map_err(|e| e.to_string())?;
        if crate::redirect::is_redirect(resp.status().as_u16()) {
            let loc = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).map(str::trim).filter(|l| !l.is_empty())
                .ok_or_else(|| picture_refusal(&crate::feed_guard::Refusal::BadRedirect, true))?;
            let next = hop.url.join(loc).map_err(|_| picture_refusal(&crate::feed_guard::Refusal::BadRedirect, true))?;
            if !next.username().is_empty() || next.password().is_some() { return Err(picture_refusal(&crate::feed_guard::Refusal::BadRedirect, true)); }
            if hop_no == MAX_REDIRECTS { return Err(picture_refusal(&crate::feed_guard::Refusal::TooManyRedirects, true)); }
            url = next;
            continue;
        }
        if !resp.status().is_success() { return Err(format!("the server answered {}", resp.status())); }
        if resp.content_length().is_some_and(|n| n as usize > MAX_IMG_BYTES) { return Err("the picture is too large".into()); }
        let mut body = Vec::new();
        resp.take(MAX_IMG_BYTES as u64 + 1).read_to_end(&mut body).map_err(|e| e.to_string())?;
        if body.len() > MAX_IMG_BYTES { return Err("the picture is too large".into()); }
        let ext = sniff_ext(&body).ok_or("not a picture")?;
        return Ok((body, ext));
    }
    Err(picture_refusal(&crate::feed_guard::Refusal::TooManyRedirects, true))
}

/// The resolver used behind a proxy: a name is not looked up here (the proxy does that), so it
/// counts as public; IP addresses and local names are still refused by what they say.
fn any_public(_: &str, _: u16) -> std::io::Result<Vec<std::net::IpAddr>> {
    Ok(vec![std::net::IpAddr::V4(std::net::Ipv4Addr::new(8, 8, 8, 8))])
}

/// A refusal of the address guard in the picture's words (the guard's own are a calendar's).
pub fn picture_refusal(r: &crate::feed_guard::Refusal, redirected: bool) -> String {
    use crate::feed_guard::{Refusal, MAX_REDIRECTS};
    let what = if redirected { "the picture's address redirected to" } else { "the picture's address is" };
    match r {
        Refusal::BadUrl | Refusal::NotHttp if redirected => "the picture's address redirected to an address mdmail cannot use".into(),
        Refusal::BadUrl | Refusal::NotHttp => "the picture's address is not a web address".into(),
        Refusal::Local(h) => format!("{what} {h}, this computer or a local network: mdmail does not fetch it"),
        Refusal::ResolvesLocal(h) => format!("{what} {h}, which points to this computer or a local network: mdmail does not fetch it"),
        Refusal::Unresolved(h) => format!("could not find the picture's server ({h})"),
        Refusal::BadRedirect => "the picture's address redirected to an address mdmail cannot use".into(),
        Refusal::TooManyRedirects => format!("the picture's address redirected more than {MAX_REDIRECTS} times"),
    }
}

/// The raster type of some bytes by their signature.
pub fn sniff_ext(b: &[u8]) -> Option<&'static str> {
    match image::guess_format(b).ok()? {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::WebP => Some("webp"),
        image::ImageFormat::Bmp => Some("bmp"),
        _ => None,
    }
}

/// Whether a picture of `w` x `h` may be copied: at most [`MAX_PIXELS`] (its RGBA copy is
/// 4 bytes a pixel, the decoder's own buffer up to as much again).
pub fn pixels_ok(w: u32, h: u32) -> bool { w > 0 && h > 0 && (w as u64) * (h as u64) <= MAX_PIXELS }

/// Decodes picture bytes to RGBA for the clipboard: the size is read from the header first and a
/// picture over [`MAX_PIXELS`] is refused before anything is allocated; the decoder's allocations
/// are capped at the decoded picture plus its RGBA copy.
pub fn decode_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let reader = || image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string());
    let (w, h) = reader()?.into_dimensions().map_err(|e| e.to_string())?;
    if !pixels_ok(w, h) { return Err(format!("the picture is too large to copy ({w} x {h})")); }
    let mut lim = image::Limits::default();
    lim.max_image_width = Some(w);
    lim.max_image_height = Some(h);
    // the decoded picture (up to 16 bytes a pixel) and slack; the RGBA copy is made after
    lim.max_alloc = Some((w as u64) * (h as u64) * 16 + 16 * 1024 * 1024);
    let img = crate::picture::decode(bytes, lim).map_err(|e| e.to_string())?;
    let img = img.into_rgba8();
    Ok((img.width(), img.height(), img.into_raw()))
}

/// Text to the clipboard (Unicode, any length).
pub fn copy_text(text: &str) -> bool {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_string())).is_ok()
}

/// A picture to the clipboard.
pub fn copy_image(w: u32, h: u32, rgba: Vec<u8>) -> Result<(), String> {
    let mut c = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    c.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: std::borrow::Cow::Owned(rgba) }).map_err(|e| e.to_string())
}

/// The menu's state in the window.
#[derive(Default)]
pub struct BodyUi {
    /// The menu on screen is the body's, for this page and hit.
    pub open: Option<(BodyPage, Hit)>,
    /// The show and the message the menu was opened on: a command acts only while they are
    /// still on screen.
    pub at: Option<(u64, String)>,
    /// The page had the keyboard when the menu opened: it gets it back when the menu goes.
    pub refocus: bool,
    /// The menu is the native text body's (a plain-text message the reader draws).
    pub native: bool,
    /// The conversation card whose page sent the key being handled (Shift+F10 opens that page's menu).
    pub key_card: Option<String>,
    /// A remote picture being fetched: its number and the message it is of (a result for an
    /// older fetch, or after the user moved to another message, is dropped).
    pub fetch: Option<(u64, String)>,
    pub fetches: u64,
    /// What the last command did (the automation probe).
    pub last: String,
    /// The last hit reported (the probe), and the rows it got.
    pub seen: Option<Hit>,
    pub rows: Vec<(String, bool)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rep(extra: &str) -> String { format!("{{\"s\":3,\"x\":40,\"y\":50,\"k\":0,\"lt\":\"\",\"q\":0,\"ok\":0,\"tr\":0,\"sel\":\"\"{extra}}}") }
    fn cmds(h: &Hit, ctx: Ctx) -> Vec<BodyCmd> { entries(h, ctx).into_iter().map(|e| e.cmd).collect() }
    const ALL: Ctx = Ctx { remote_allowed: false, can_answer: true, links_off: false };

    #[test]
    fn a_report_is_validated_value_by_value() {
        let h = parse(&rep(",\"href\":\"https://example.com/a?b=1\",\"lt\":\"Read  it\\nonline\"")).unwrap();
        assert_eq!(h.seq, 3);
        assert_eq!((h.x, h.y), (40.0, 50.0));
        assert_eq!(h.link, Some(Link::Web("https://example.com/a?b=1".into())));
        assert_eq!(h.link_text, "Read it online");
        assert!(!h.partial);
        // schemes outside the allowlist are no link at all
        for bad in ["javascript:alert(1)", "JAVASCRIPT:x", "data:text/html,hi", "file:///C:/x", "ms-settings:", "vbscript:x", "http://", "https:///x", "about:blank", "blob:https://x/1", " java\tscript:x"] {
            let h = parse(&rep(&format!(",\"href\":{}", serde_json::Value::from(bad)))).unwrap();
            assert_eq!(h.link, None, "{bad}");
            assert!(h.link_text.is_empty());
        }
        // white space, control or format characters inside an address: refused
        assert_eq!(web_link("https://exa mple.com"), None);
        assert_eq!(web_link("https://example.com/\u{0}x"), None);
        assert_eq!(web_link("https://example.com/\u{202E}gpj.exe"), None);
        assert_eq!(web_link(&format!("https://example.com/{}", "a".repeat(MAX_URL))), None);
        // not a report
        for bad in ["", "[]", "{}", "{\"s\":-1}", "{\"s\":\"3\"}", "nonsense"] { assert!(parse(bad).is_none(), "{bad}"); }
        // numbers are clamped, never NaN or huge
        let h = parse("{\"s\":1,\"x\":-5,\"y\":1e300}").unwrap();
        assert_eq!((h.x, h.y), (0.0, 100_000.0));
    }

    #[test]
    fn a_report_that_cannot_be_read_whole_still_opens_a_menu() {
        // half a surrogate pair in the selection (JSON.stringify writes it escaped): the head is read
        let broken = "{\"s\":3,\"x\":40,\"y\":50,\"k\":0,\"href\":\"https://example.com/\",\"lt\":\"Go\",\"q\":1,\"ok\":0,\"tr\":1,\"sel\":\"ab\\ud83d\",\"img\":\"\"}";
        assert!(serde_json::from_str::<Value>(broken).is_err());
        let h = parse(broken).unwrap();
        assert!(h.partial && h.selection.is_empty());
        assert_eq!((h.seq, h.x, h.y), (3, 40.0, 50.0));
        assert_eq!(h.link, Some(Link::Web("https://example.com/".into())));
        // broken in the link text: the point alone
        let broken = "{\"s\":3,\"x\":40,\"y\":50,\"k\":1,\"href\":\"https://example.com/\",\"lt\":\"\\ud83d\",\"q\":0}";
        let h = parse(broken).unwrap();
        assert!(h.partial && h.link.is_none() && h.keyboard);
        // over the size read whole: the head, without the selection and picture
        let big = format!("{{\"s\":4,\"x\":1,\"y\":2,\"k\":0,\"href\":\"\",\"lt\":\"\",\"q\":0,\"ok\":1,\"tr\":0,\"sel\":\"{}\",\"img\":\"\"}}", "a".repeat(MAX_REPORT));
        let h = parse(&big).unwrap();
        assert!(h.partial && h.seq == 4 && h.selection.is_empty());
        assert_eq!(cmds(&h, ALL), [BodyCmd::SelectAll]);
        // the script's cut never leaves half a pair, and keeps the key order the head reading needs
        assert!(JS.contains("return c>=0xD800&&c<=0xDBFF?s.slice(0,-1):s"));
        assert!(JS.contains("var o={s:cd[0]._s||0,x:x,y:y,k:k?1:0,href:'',lt:'',q:0,ok:0,tr:0,sel:'',img:''}"));
        assert!(JS.contains("if(j.length>MAXREP){o.img=''"));
    }

    #[test]
    fn mail_links_need_a_plain_address() {
        let h = parse(&rep(",\"href\":\"mailto:editor@news.example.net?subject=Feedback\"")).unwrap();
        assert_eq!(h.link, Some(Link::Mail { url: "mailto:editor@news.example.net?subject=Feedback".into(), address: "editor@news.example.net".into(), more: 0, subject: true, body: false }));
        assert_eq!(mail_link("mailto:"), None);
        assert_eq!(mail_link("mailto:?subject=x"), None);
        assert_eq!(mail_link("mailto:not-an-address"), None);
        assert_eq!(mail_link("mailto:a<b>@x.y"), None);
        // bidi and invisible characters, raw or percent-encoded, in any address
        assert_eq!(mail_link("mailto:moc.elpmaxe@\u{202E}ada"), None);
        assert_eq!(mail_link("mailto:ada%E2%80%AE@example.com"), None);
        assert_eq!(mail_link("mailto:ada@example.com?cc=b%E2%80%8B@example.com"), None);
        assert_eq!(mail_link("mailto:a@x.example,b@x.example?cc=c@x.example&body=hi"),
            Some(Link::Mail { url: "mailto:a@x.example,b@x.example?cc=c@x.example&body=hi".into(), address: "a@x.example".into(), more: 2, subject: false, body: true }));
        // the labels show the others and what it fills in
        let h = Hit { link: mail_link("mailto:a@x.example,b@x.example?subject=s&body=hi"), ..Hit::default() };
        let e = entries(&h, ALL);
        assert_eq!((e[0].label.as_str(), e[0].hint.as_str()), ("&Compose to a@x.example +1 more", "with subject and text"));
    }

    #[test]
    fn format_characters_leave_text_and_labels() {
        let h = parse(&rep(",\"sel\":\"a\\u202eb\\u200bc\\u2066d\"")).unwrap();
        assert_eq!(h.selection, "abcd");
        assert_eq!(short("x\u{202E}yz\u{FEFF}", 9), "xyz");
        let h = parse(&rep(",\"href\":\"https://e.example/\",\"lt\":\"Pay\\u202e here\"")).unwrap();
        assert_eq!(h.link_text, "Pay here");
    }

    #[test]
    fn pictures_are_raster_data_or_web_addresses() {
        assert_eq!(image_src("data:image/png;base64,iVBORw0KGgo="), Some(ImgSrc::Data { mime: "image/png".into(), b64: "iVBORw0KGgo=".into() }));
        assert_eq!(image_src("https://x.example/a.png"), Some(ImgSrc::Remote("https://x.example/a.png".into())));
        for bad in ["data:image/svg+xml;base64,PHN2Zz4=", "data:image/png,rawbytes", "data:text/html;base64,PGI+", "data:image/png;base64,<script>", "cid:x@y", "file:///C:/a.png", "javascript:1", "blob:https://x/1"] {
            assert_eq!(image_src(bad), None, "{bad}");
        }
        let big = format!("data:image/png;base64,{}", "A".repeat(MAX_DATA_IMG));
        assert_eq!(image_src(&big), None);
        assert_eq!(image_name(&ImgSrc::Remote("https://x.example/p/hero.png?w=1".into()), "png"), "hero.png");
        assert_eq!(image_name(&ImgSrc::Remote("https://x.example/p/hero.png".into()), "gif"), "image.gif", "the name follows the real type");
        assert_eq!(image_name(&ImgSrc::Remote("https://x.example/p/..\\evil.png".into()), "png"), "image.png");
        assert_eq!(image_name(&ImgSrc::Remote("https://x.example/p/a.exe".into()), "png"), "image.png");
        assert_eq!(image_name(&ImgSrc::Data { mime: "image/jpeg".into(), b64: String::new() }, "jpg"), "image.jpg");
    }

    /// A small PNG (1x1), its base64 with and without padding; the type comes from the bytes.
    #[test]
    fn inline_pictures_are_typed_by_their_bytes() {
        let mut png = Vec::new();
        image::RgbaImage::new(3, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        assert_eq!(data_bytes(&b64).unwrap().1, "png");
        assert_eq!(data_bytes(b64.trim_end_matches('=')).unwrap().0, png, "padding is not needed");
        // claimed as a JPEG, sniffed as a PNG; not a picture at all is refused
        let h = parse(&rep(&format!(",\"img\":\"data:image/jpeg;base64,{b64}\",\"ok\":1"))).unwrap();
        let Some(Img { src: ImgSrc::Data { b64: got, .. }, .. }) = h.image else { panic!() };
        assert_eq!(data_bytes(&got).unwrap().1, "png");
        assert!(data_bytes("PGh0bWw+").is_err());
        assert_eq!(decode_rgba(&png).unwrap().0, 3);
    }

    /// A huge picture is refused by its header, before anything is decoded.
    #[test]
    fn phone_jpegs_are_upright() {
        // Red on the left, blue on the right. Compare the first pixel as well
        // as the dimensions to tell opposite rotations apart.
        let image = image::RgbImage::from_fn(32, 16, |x, _| {
            image::Rgb(if x < 16 { [u8::MAX, 0, 0] } else { [0, 0, u8::MAX] })
        });
        let mut jpeg = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&image).unwrap();
        for (tag, size, red) in [(1, (32, 16), true), (3, (32, 16), false),
                                 (6, (16, 32), true), (8, (16, 32), false)] {
            // APP1, little-endian TIFF with a single orientation SHORT.
            let mut bytes = jpeg[..2].to_vec();
            bytes.extend_from_slice(b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0");
            bytes.extend([tag, 0, 0, 0, 0, 0, 0, 0]);
            bytes.extend_from_slice(&jpeg[2..]);
            let (w, h, rgba) = decode_rgba(&bytes).unwrap();
            assert_eq!((w, h), size, "orientation {tag}");
            assert_eq!(rgba[0] > rgba[2], red, "orientation {tag}");
        }
    }

    #[test]
    fn a_picture_too_large_to_copy_is_refused_before_decoding() {
        assert!(pixels_ok(4000, 4000) && !pixels_ok(4001, 4000) && !pixels_ok(12_000, 12_000) && !pixels_ok(0, 10));
        // a PNG header claiming 12000 x 12000 grey (a few bytes of file)
        let mut png = Vec::new();
        image::GrayImage::new(1, 1).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png[16..20].copy_from_slice(&12_000u32.to_be_bytes());
        png[20..24].copy_from_slice(&12_000u32.to_be_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(&png[12..29]);
        png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
        let err = decode_rgba(&png).unwrap_err();
        assert!(err.contains("too large"), "{err}");
    }

    #[test]
    fn the_selection_is_capped_and_cleaned() {
        let long = "é".repeat(MAX_SEL + 10);
        let h = parse(&rep(&format!(",\"sel\":{}", serde_json::Value::from(long.as_str())))).unwrap();
        assert_eq!(h.selection.chars().count(), MAX_SEL);
        assert!(h.cut);
        let h = parse(&rep(",\"sel\":\"a\\u0000b\\u001bc\\nd\"")).unwrap();
        assert_eq!(h.selection, "abc\nd");
        // Copy takes the selection as selected: joiners and direction marks stay
        let h = parse(&rep(",\"sel\":\"A\\ud83d\\udc69\\u200d\\ud83d\\udd2cB \\u200fx\\u200c\\u0301\\t\\n\"")).unwrap();
        assert_eq!(h.raw, "A\u{1F469}\u{200D}\u{1F52C}B \u{200F}x\u{200C}\u{301}\t\n");
        assert_eq!(h.selection, "A\u{1F469}\u{1F52C}B x\u{301}\t\n");
        let long = "\u{200D}".repeat(MAX_SEL + 5);
        assert_eq!(Hit::text(&long, false).raw.chars().count(), MAX_SEL);
        assert_eq!(search_query("  say \"hi\"\n there "), Some("\"say hi there\"".into()));
        assert_eq!(search_query(" \n "), None);
        assert_eq!(short("one two three four", 9), "one two\u{2026}");
        assert_eq!(short("a  b", 9), "a b");
    }

    #[test]
    fn the_menu_follows_what_was_clicked() {
        // nothing special: select all (the window adds the message's actions)
        let none = parse(&rep("")).unwrap();
        assert_eq!(cmds(&none, ALL), [BodyCmd::SelectAll]);
        assert!(plain(&none));
        // a selection
        let sel = parse(&rep(",\"sel\":\"the lake house\"")).unwrap();
        let e = entries(&sel, ALL);
        assert_eq!(e.iter().map(|e| e.cmd.clone()).collect::<Vec<_>>(), [BodyCmd::Copy, BodyCmd::ReplyQuote, BodyCmd::Search, BodyCmd::SelectAll]);
        assert_eq!(e[2].label, "&Search mail for \u{201c}the lake house\u{201d}");
        assert!(!plain(&sel));
        // a web link shows where it goes; a mail link
        let web = parse(&rep(",\"href\":\"https://news.example.net/read?x=1\",\"lt\":\"Example\"")).unwrap();
        let e = entries(&web, ALL);
        assert_eq!(e.iter().map(|e| e.cmd.clone()).collect::<Vec<_>>(), [BodyCmd::OpenLink, BodyCmd::CopyLink, BodyCmd::CopyLinkText]);
        assert_eq!(e[0].hint, "news.example.net");
        let mail = parse(&rep(",\"href\":\"mailto:a@b.example\"")).unwrap();
        assert_eq!(cmds(&mail, ALL), [BodyCmd::ComposeTo, BodyCmd::CopyAddress, BodyCmd::AddContact]);
        // a picture: inline ones can be copied and saved; a blocked remote one cannot be had
        let inline = parse(&rep(",\"img\":\"data:image/png;base64,iVBORw0KGgo=\",\"ok\":1")).unwrap();
        assert_eq!(cmds(&inline, ALL), [BodyCmd::CopyImage, BodyCmd::SaveImage]);
        assert!(entries(&inline, ALL).iter().all(|e| e.enabled));
        let remote = parse(&rep(",\"img\":\"https://x.example/a.png\",\"ok\":0")).unwrap();
        let e = entries(&remote, ALL);
        assert_eq!(e.iter().map(|e| (e.cmd.clone(), e.enabled)).collect::<Vec<_>>(),
            [(BodyCmd::CopyImage, false), (BodyCmd::SaveImage, false), (BodyCmd::CopyImageAddress, true)]);
        // loaded but the message's remote content is off (it cannot be: still not fetched)
        let loaded = parse(&rep(",\"img\":\"https://x.example/a.png\",\"ok\":1")).unwrap();
        assert!(!entries(&loaded, ALL)[0].enabled);
        assert!(entries(&loaded, Ctx { remote_allowed: true, ..ALL })[0].enabled);
        // a linked picture with a selection: link, picture, selection, each group after a rule
        let all = parse(&rep(",\"href\":\"https://example.com\",\"img\":\"https://x.example/a.png\",\"sel\":\"word\"")).unwrap();
        let e = entries(&all, ALL);
        assert_eq!(e.iter().filter(|e| e.sep).map(|e| e.cmd.clone()).collect::<Vec<_>>(), [BodyCmd::CopyImage, BodyCmd::Copy]);
        // text from the message cannot make an access key
        let amp = parse(&rep(",\"sel\":\"R&D\"")).unwrap();
        assert!(entries(&amp, ALL)[2].label.contains("R&&D"));
    }

    /// The host hint keeps the registered name at the right end; an international name shows in
    /// its ASCII form.
    #[test]
    fn hint_keeps_the_tenant_of_a_shared_host() {
        assert_eq!(host_hint("mail.me.duckdns.org", 10), "…me.duckdns.org");
        assert_eq!(host_hint("www.x.bel.tr", 6), "…x.bel.tr");
    }

    #[test]
    fn the_host_hint_shows_the_registered_name() {
        let h = host_hint("www.paypal.com.secure-login-verify.example.ru", 32);
        assert_eq!(h, "\u{2026}secure-login-verify.example.ru");
        assert!(h.ends_with("example.ru") && h.chars().count() <= 32);
        // the registered name alone is longer than the room: it still shows whole
        assert_eq!(host_hint("a.b.this-registered-name-is-quite-long-really.ru", 20).trim_start_matches('\u{2026}'), "this-registered-name-is-quite-long-really.ru");
        assert_eq!(host_hint("login.secure.accounts.example.co.uk", 24), "\u{2026}accounts.example.co.uk");
        assert_eq!(host_hint("news.example.net", 32), "news.example.net");
        let idn = link_host("https://www.p\u{0430}ypal.com.b\u{00fc}cher-login.example.ru/x").unwrap();
        assert!(idn.starts_with("www.xn--") && idn.ends_with(".example.ru"), "{idn}");
        let hint = host_hint(&idn, 32);
        assert!(hint.starts_with('\u{2026}') && hint.ends_with(".example.ru") && hint.contains("xn--bcher-login"), "{hint}");
        // on the Open link row
        let web = parse(&rep(",\"href\":\"https://www.paypal.com.secure-login-verify.example.ru/a\",\"lt\":\"PayPal\"")).unwrap();
        assert_eq!(entries(&web, ALL)[0].hint, "\u{2026}secure-login-verify.example.ru");
    }

    /// The guard's refusals read as the picture's, never the calendar's.
    #[test]
    fn fetch_refusals_speak_of_the_picture() {
        use crate::feed_guard::Refusal;
        for r in [Refusal::BadUrl, Refusal::NotHttp, Refusal::Local("10.0.0.1".into()), Refusal::ResolvesLocal("x.example".into()),
            Refusal::Unresolved("x.example".into()), Refusal::BadRedirect, Refusal::TooManyRedirects] {
            for redirected in [false, true] {
                let m = picture_refusal(&r, redirected);
                assert!(m.contains("picture") && !m.to_lowercase().contains("calendar"), "{m}");
            }
        }
        // behind a proxy a name is not looked up, but addresses and local names still are refused
        let u = |s: &str| reqwest::Url::parse(s).unwrap();
        assert!(crate::feed_guard::plan_hop(&u("https://img.example.com/a.png"), &any_public).is_ok());
        for local in ["http://127.0.0.1/a.png", "http://10.1.2.3/a.png", "http://[::1]/a.png", "http://localhost/a.png", "http://printer.local/a.png", "http://169.254.169.254/x"] {
            assert!(crate::feed_guard::plan_hop(&u(local), &any_public).is_err(), "{local}");
        }
        // with no proxy a name resolving to a local address is refused
        let local_dns = |_: &str, _: u16| -> std::io::Result<Vec<std::net::IpAddr>> { Ok(vec!["192.168.1.5".parse().unwrap()]) };
        assert!(crate::feed_guard::plan_hop(&u("https://img.example.com/a.png"), &local_dns).is_err());
    }

    /// Links off (a message reported as phishing): Open, Copy address and Compose are off and say why.
    #[test]
    fn links_off_turn_the_link_rows_off() {
        let off = Ctx { links_off: true, ..ALL };
        let web = parse(&rep(",\"href\":\"https://example.com\",\"lt\":\"Example\"")).unwrap();
        let e = entries(&web, off);
        assert_eq!(e.iter().map(|e| (e.cmd.clone(), e.enabled, e.hint.as_str())).collect::<Vec<_>>(),
            [(BodyCmd::OpenLink, false, LINKS_OFF_HINT), (BodyCmd::CopyLink, false, LINKS_OFF_HINT), (BodyCmd::CopyLinkText, true, "")]);
        let mail = parse(&rep(",\"href\":\"mailto:a@b.example\"")).unwrap();
        assert!(!entries(&mail, off)[0].enabled);
    }

    #[test]
    fn only_the_copies_keep_the_keyboard_in_the_body() {
        assert!(BodyCmd::Copy.stays() && BodyCmd::SelectAll.stays() && BodyCmd::CopyLink.stays());
        assert!(!BodyCmd::OpenLink.stays() && !BodyCmd::ReplyQuote.stays() && !BodyCmd::Search.stays() && !BodyCmd::ComposeTo.stays() && !BodyCmd::AddContact.stays());
        // a card's report asks first, then leaves the keyboard where its answer takes it
    }

    /// Every saved prototype the script calls (`name.call(`) is defined in it (as the shell's own
    /// test): a missing one would be a ReferenceError its try/catch swallows.
    #[test]
    fn the_script_defines_every_prototype_it_calls() {
        let js = JS;
        let b = js.as_bytes();
        let mut missing = Vec::new();
        let mut i = 0;
        while let Some(p) = js[i..].find(".call(") {
            let end = i + p;
            let mut start = end;
            while start > 0 && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_') { start -= 1; }
            let name = &js[start..end];
            let member = start > 0 && b[start - 1] == b'.';
            if !name.is_empty() && !member {
                let defined = [format!("var {name}="), format!(",{name}="), format!("\n{name}="), format!("\r\n{name}="), format!("function {name}(")].iter().any(|d| js.contains(d.as_str()));
                if !defined { missing.push(name.to_string()); }
            }
            i = end + 6;
        }
        assert!(missing.is_empty(), "{missing:?}");
        // only trusted events, reported through the shell's channel; nothing read off a message object directly
        assert!(js.contains("if(!tr(e))return;prevent.call(e)"));
        // `isTrusted` is each event's own property (unforgeable): never a getter saved off
        // Event.prototype (it has none there; calling it threw and no real right-click ever opened the menu)
        assert!(js.contains("function tr(e){try{var d=gopd(e,'isTrusted'),gt=d&&d.get;return !!gt&&gt.call(e)===true}catch(x){return false}}"));
        // v31-xacct: the shell's own document takes the keyboard's menu too (after F6), trusted only
        assert!(js.contains("function shellCm(e){try{if(!tr(e))return;prevent.call(e);if(gBtn.call(e)!==2)B.menuKey()}catch(x){}}"));
        assert!(js.contains("addL.call(document,'contextmenu',shellCm,true);"));
        assert!(!js.contains("g(EvP,'isTrusted')") && !js.contains("gTrusted"));
        // pointer or keyboard by the event itself (Chromium: the right button's has button 2, the
        // Menu key's and Shift+F10's -1), never by a recent right button (a right-click, Escape and
        // the Menu key within a moment opened at the page's corner)
        assert!(js.contains("kb=gBtn.call(e)!==2"));
        assert!(!js.contains("lastR") && !js.contains("function md("));
        for bad in ["d.body", "d.getSelection", "a.href", "im.src", "e.target", "eval(", "Function(", "innerHTML"] { assert!(!js.contains(bad), "{bad}"); }
    }
}

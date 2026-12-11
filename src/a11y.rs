//! Bulwark's Settings > Accessibility (lib/accessibility-settings.ts, lib/mail-reading.ts)
//! applied natively: the message
//! body through CSS (and a hash-allowed script for text sizing) in the reader's HTML.

/// The accessibility settings mdmail has, with the values prefs.json stores for them (Bulwark's
/// ACCESSIBILITY_DEFAULTS names). The ones that did nothing here (`settings::removed_key`) are gone.
pub const DEFAULTS: &[(&str, &str)] = &[
    ("underlineLinks", "false"), ("readingWidth", "full"), ("reduceMotion", "system"),
    ("singleKeyShortcuts", "true"), ("showRowActionButton", "false"), ("mailViewMode", "html"), ("mailTextScale", "0"),
    ("mailMinFontSize", "0"), ("mailOverrideStyles", "never"), ("mailFitWidth", "false"), ("toastDuration", "5"),
    ("confirmDelete", "false"), ("confirmArchive", "false"), ("unreadCountStyle", "count"), ("doNotDisturb", "false"),
];

/// Accessibility rows whose keys are not in [`DEFAULTS`] (they are not device-local
/// accessibility values, see `device_sync::local`): Text size, Plain text mail font and Confirm
/// before sending, which Bulwark puts on this page too (settings-plan.md lane 10).
const PAGE_EXTRA: &[&str] = &["fontSize", "plainTextFont", "sendConfirmation"];

/// Keys "Reset accessibility settings" puts back: exactly the rows the Accessibility page shows
/// (the reset is page-scoped since 0.7.0). Do not disturb is in [`DEFAULTS`] but lives on
/// Notifications, so it stays as it is.
pub fn reset_keys() -> Vec<&'static str> {
    DEFAULTS.iter().map(|d| d.0).chain(PAGE_EXTRA.iter().copied())
        .filter(|k| *k != "doNotDisturb" && !crate::settings::HOME.iter().any(|(key, home)| key == k && *home != crate::settings::page::ACCESSIBILITY))
        .collect()
}

/// What the reset's confirmation says (Settings > Accessibility > Reset).
pub const RESET_TEXT: &str = "Every setting on the Accessibility page returns to its default, including Text size and the confirmations before sending, deleting and archiving. Settings that sync go back to their defaults on your other devices too. Do not disturb is not changed.";

/// Bulwark FONT_SIZE_SCALE.
pub fn font_scale(size: &str) -> f32 {
    match size {
        "small" => 0.875, "large" => 1.125, "x-large" | "extra-large" => 1.25, "xx-large" => 1.5,
        "xxx-large" => 1.75, "huge" => 2.0, _ => 1.0,
    }
}

/// What Windows reports for the settings left on "System".
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct System { pub high_contrast: bool, pub reduce_motion: bool }

#[cfg(windows)]
mod win {
    #[repr(C)]
    struct HighContrast { size: u32, flags: u32, scheme: *mut u16 }
    #[link(name = "user32")]
    extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, pv: *mut core::ffi::c_void, ini: u32) -> i32;
    }
    pub fn high_contrast() -> bool {
        let mut hc = HighContrast { size: std::mem::size_of::<HighContrast>() as u32, flags: 0, scheme: std::ptr::null_mut() };
        // SPI_GETHIGHCONTRAST, HCF_HIGHCONTRASTON
        unsafe { SystemParametersInfoW(0x0042, hc.size, &mut hc as *mut _ as *mut _, 0) != 0 && hc.flags & 1 != 0 }
    }
    pub fn animations_off() -> bool {
        let mut on: i32 = 1;
        // SPI_GETCLIENTAREAANIMATION ("Animation effects" in Windows settings)
        unsafe { SystemParametersInfoW(0x1042, 0, &mut on as *mut _ as *mut _, 0) != 0 && on == 0 }
    }
}

/// How long a reading of the Windows settings is used before they are asked again; the window
/// coming to the front asks at once ([`System::refresh`]), as that is when the user is back from
/// changing them.
const SYSTEM_TTL: std::time::Duration = std::time::Duration::from_secs(2);

static SYSTEM: std::sync::Mutex<Option<(std::time::Instant, System)>> = std::sync::Mutex::new(None);

impl System {
    /// What Windows reports, read at most every [`SYSTEM_TTL`] (it is asked on every key press).
    pub fn detect() -> System {
        if let Some((at, s)) = *SYSTEM.lock().unwrap_or_else(|e| e.into_inner()) {
            if at.elapsed() < SYSTEM_TTL { return s; }
        }
        Self::refresh()
    }

    /// Ask Windows again now and keep the answer.
    pub fn refresh() -> System {
        let s = Self::read();
        *SYSTEM.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), s));
        s
    }

    #[cfg(windows)]
    fn read() -> System { System { high_contrast: win::high_contrast(), reduce_motion: win::animations_off() } }
    #[cfg(not(windows))]
    fn read() -> System { System::default() }
}

/// The last [`A11y::load`]: the prefs it was made from (the cached snapshot, a new one per save)
/// and the Windows settings, so a key press does not copy the prefs to read two values.
static LAST: std::sync::Mutex<Option<(crate::settings::Snapshot, System, A11y)>> = std::sync::Mutex::new(None);

#[derive(Clone, Debug, PartialEq)]
pub struct A11y {
    pub more_contrast: bool,
    pub reduce_motion: bool,
    pub underline_links: bool,
    pub single_keys: bool,
    /// seconds a toast stays; 0 = until closed
    pub toast_secs: u64,
    pub confirm_delete: bool,
    pub confirm_archive: bool,
    /// count | dot | hidden
    pub unread_style: String,
    pub plain_view: bool,
    pub show_row_action: bool,
    pub font_scale: f32,
    // message body
    pub comfortable_width: bool,
    pub text_scale: f32,
    pub min_font_px: f32,
    pub override_styles: String,
    pub fit_width: bool,
}

/// The prefs `A11y::from` reads, borrowed (no copy of the map).
struct P<'a>(&'a serde_json::Map<String, serde_json::Value>);

impl P<'_> {
    fn str(&self, key: &str, default: &str) -> String { crate::settings::get_str(self.0, key, default) }
    fn bool(&self, key: &str, default: bool) -> bool { crate::settings::get_bool(self.0, key, default) }
}

fn num(p: &P, key: &str, default: f32) -> f32 {
    match p.0.get(key) {
        Some(serde_json::Value::Number(n)) => n.as_f64().map(|f| f as f32).unwrap_or(default),
        Some(serde_json::Value::String(s)) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}

/// Bulwark SystemToggle: "on" | "off" | "system" (follows Windows).
fn toggle(p: &P, key: &str, system: bool) -> bool {
    match p.str(key, "system").as_str() { "on" => true, "off" => false, _ => system }
}

/// Settings > Accessibility > Notification duration in seconds (0: until closed).
pub fn toast_secs(p: &serde_json::Map<String, serde_json::Value>) -> u64 {
    match num(&P(p), "toastDuration", 5.0) as u64 { n @ (0 | 5 | 10 | 20 | 60) => n, _ => 5 }
}

impl A11y {
    pub fn load() -> A11y {
        let (prefs, sys) = (crate::settings::snapshot(), System::detect());
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((p, s, a)) = last.as_ref() {
            if std::sync::Arc::ptr_eq(p, &prefs) && *s == sys { return a.clone(); }
        }
        let a = Self::from(&prefs, sys);
        *last = Some((prefs, sys, a.clone()));
        a
    }

    pub fn from(prefs: &serde_json::Map<String, serde_json::Value>, sys: System) -> A11y {
        let p = &P(prefs);
        A11y {
            more_contrast: sys.high_contrast,
            reduce_motion: toggle(p, "reduceMotion", sys.reduce_motion),
            underline_links: p.bool("underlineLinks", false),
            single_keys: p.bool("singleKeyShortcuts", true),
            toast_secs: toast_secs(prefs),
            confirm_delete: p.bool("confirmDelete", false),
            confirm_archive: p.bool("confirmArchive", false),
            unread_style: match p.str("unreadCountStyle", "count").as_str() { s @ ("dot" | "hidden") => s.into(), _ => "count".into() },
            plain_view: p.str("mailViewMode", "html") == "plain",
            show_row_action: p.bool("showRowActionButton", false),
            font_scale: font_scale(&p.str("fontSize", "medium")),
            comfortable_width: p.str("readingWidth", "full") == "comfortable",
            text_scale: num(p, "mailTextScale", 0.0),
            min_font_px: num(p, "mailMinFontSize", 0.0),
            override_styles: p.str("mailOverrideStyles", "never"),
            fit_width: p.bool("mailFitWidth", false),
        }
    }

    /// Bulwark mailOverrideActive: always, or with "more contrast" when contrast is raised.
    pub fn override_active(&self) -> bool {
        self.override_styles == "always" || (self.override_styles == "high-contrast" && self.more_contrast)
    }

    /// Bulwark mailTextFactor: the message text size, or the app's when it follows it.
    pub fn text_factor(&self) -> f32 { if self.text_scale > 0.0 { self.text_scale } else { self.font_scale } }

    /// Extra CSS for the reader's HTML (Bulwark mailFrameCss + mailOverrideCss).
    pub fn mail_css(&self, dark: bool) -> String {
        let mut parts: Vec<String> = vec![];
        if self.reduce_motion {
            parts.push("*,*::before,*::after{animation-duration:0.01ms!important;animation-iteration-count:1!important;animation-delay:0s!important;transition-duration:0.01ms!important;transition-delay:0s!important;scroll-behavior:auto!important}".into());
        }
        if self.underline_links || self.more_contrast { parts.push("a[href]{text-decoration-line:underline!important}".into()); }
        if self.comfortable_width { parts.push("body{max-width:80ch!important;margin-inline:auto!important}".into()); }
        if self.override_active() {
            let (fg, bg, link) = match (dark, self.more_contrast) {
                (true, true) => ("#ffffff", "#0a0a0a", "#93c5fd"),
                (true, false) => ("#fafafa", "#0a0a0a", "#f0577a"),
                (false, true) => ("#000000", "#ffffff", "#1d4ed8"),
                (false, false) => ("#0a0a0a", "#ffffff", "#c8234a"),
            };
            let size = format!("calc(0.875rem * {})", self.text_factor());
            let body_size = if self.min_font_px > 0.0 { format!("max({size}, {}px)", self.min_font_px) } else { size };
            let text = "body *:not(svg,svg *,img,picture,video,canvas)";
            parts.push(format!("html{{background:{bg}!important}}body{{background:transparent!important}}html,body{{color:{fg}!important}}"));
            parts.push(format!("body{{font-family:'Segoe UI',system-ui,sans-serif!important;font-size:{body_size}!important;line-height:1.6!important}}"));
            parts.push(format!("{text}{{font-family:inherit!important;font-size:1em!important;line-height:inherit!important;color:{fg}!important;background-color:transparent!important;background-image:none!important;text-shadow:none!important}}"));
            parts.push("h1{font-size:1.6em!important}h2{font-size:1.4em!important}h3{font-size:1.2em!important}h4,h5,h6{font-size:1.05em!important}".into());
            parts.push(if self.min_font_px > 0.0 { format!("small,sub,sup{{font-size:max(0.85em,{}px)!important}}", self.min_font_px) } else { "small,sub,sup{font-size:0.85em!important}".into() });
            parts.push(format!("a[href],a[href] *{{color:{link}!important}}a[href]{{text-decoration-line:underline!important}}"));
            parts.push("[align=\"justify\"],[style*=\"justify\"]{text-align:start!important}".into());
        }
        parts.join("\n")
    }

    /// Script that scales message text (Bulwark applyMailTextSize) and shrinks wide messages
    /// to the pane (mailFitWidth). None when nothing needs it. With the override styles the
    /// sizes come from CSS, so only fitting remains.
    pub fn mail_script(&self) -> Option<String> {
        let (factor, min) = if self.override_active() { (1.0, 0.0) } else { (self.text_factor(), self.min_font_px) };
        let sizing = (factor - 1.0).abs() > 0.001 || min > 0.0;
        if !sizing && !self.fit_width { return None; }
        Some(format!(
            "addEventListener('DOMContentLoaded',function(){{var f={factor},m={min},fit={fit};var b=document.body,v=window;if(!b)return;\
if(f!=1||m>0){{var skip={{IMG:1,BR:1,HR:1,WBR:1,PICTURE:1,SOURCE:1,VIDEO:1,AUDIO:1,CANVAS:1,IFRAME:1,OBJECT:1,EMBED:1,STYLE:1,SCRIPT:1,TEMPLATE:1}};\
var els=[b];b.querySelectorAll('*').forEach(function(e){{if(skip[e.tagName]||e.closest('svg'))return;els.push(e)}});var any=false,sz=[];\
els.forEach(function(e){{var s=v.getComputedStyle(e);var p=parseFloat(s.fontSize);if(!(p>0))return;var lh=s.lineHeight.slice(-2)=='px'?parseFloat(s.lineHeight):null;\
var n=Math.max(p*f,m||0);if(Math.abs(n-p)>0.01)any=true;sz.push([e,n,lh===null?null:lh*n/p])}});\
if(any)sz.forEach(function(x){{x[0].style.setProperty('font-size',Math.round(x[1]*100)/100+'px','important');if(x[2]!==null)x[0].style.setProperty('line-height',Math.round(x[2]*100)/100+'px','important')}})}}\
if(fit){{var d=document.documentElement;var w=d.scrollWidth,c=d.clientWidth;if(w>c+2)b.style.zoom=(c/w).toFixed(4)}}}});",
            fit = self.fit_width
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> { v.as_object().unwrap().clone() }

    #[test]
    fn defaults_follow_bulwark() {
        let a = A11y::from(&settings(json!({})), System::default());
        assert!(!a.more_contrast && !a.reduce_motion && !a.underline_links);
        assert!(a.single_keys);
        assert_eq!(a.toast_secs, 5);
        assert_eq!(a.unread_style, "count");
        assert!(a.mail_script().is_none());
        assert_eq!(a.mail_css(true), "");
        // "system" follows Windows
        let s = A11y::from(&settings(json!({})), System { high_contrast: true, reduce_motion: true });
        assert!(s.more_contrast && s.reduce_motion);
        let off = A11y::from(&settings(json!({"contrast": "normal", "reduceMotion": "off"})), System { high_contrast: true, reduce_motion: true });
        assert!(off.more_contrast && !off.reduce_motion);
        // the keys that did nothing are no longer defaults, and a file that still holds them is not read for them
        for key in ["focusRing", "largeTargets", "visualAlerts", "reduceTransparency", "showAccessibilityButton"] {
            assert!(!DEFAULTS.iter().any(|d| d.0 == key), "{key}");
            assert!(crate::settings::removed_key(key), "{key}");
        }
        let stale = A11y::from(&settings(json!({"focusRing": "thick", "largeTargets": "on", "visualAlerts": true})), System::default());
        assert_eq!(stale, A11y::from(&settings(json!({})), System::default()));
        assert!(reset_keys().contains(&"fontSize") && reset_keys().contains(&"underlineLinks") && !reset_keys().contains(&"doNotDisturb"));
    }

    #[test]
    fn mail_css_and_override() {
        let a = A11y::from(&settings(json!({"underlineLinks": true, "readingWidth": "comfortable"})), System::default());
        let css = a.mail_css(false);
        assert!(css.contains("text-decoration-line:underline"));
        assert!(css.contains("max-width:80ch"));
        let o = A11y::from(&settings(json!({"mailOverrideStyles": "high-contrast", "mailMinFontSize": 16})), System { high_contrast: true, ..Default::default() });
        assert!(o.override_active());
        let css = o.mail_css(true);
        assert!(css.contains("color:#ffffff") && css.contains("max(calc(0.875rem * 1), 16px)"));
        // override sizes come from CSS, so no sizing script
        assert!(o.mail_script().is_none());
        let n = A11y::from(&settings(json!({"mailOverrideStyles": "high-contrast", "contrast": "more"})), System::default());
        assert!(!n.override_active());
        let s = A11y::from(&settings(json!({"mailTextScale": 1.25})), System::default());
        assert!(s.mail_script().unwrap().contains("f=1.25"));
        let f = A11y::from(&settings(json!({"fontSize": "large"})), System::default());
        assert!((f.text_factor() - 1.125).abs() < 1e-6);
    }

}

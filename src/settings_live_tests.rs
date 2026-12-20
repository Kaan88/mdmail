//! Run explicitly against the disposable Stalwart instance made for the settings review.
//! The port is deliberately separate from the shared test service. No profiles or keystore.
use crate::{filters_x, jmap, security, server_settings as srv, sieve};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ALICE: &str = "alice@barbican.test";
const BOB: &str = "bob@barbican.test";
const SIEVE: &str = "urn:ietf:params:jmap:sieve";

fn connect(user: &str, password: &str) -> jmap::Client {
    crate::live_stalwart::connect_at(crate::live_stalwart::settings_port(), user, password)
}

fn call(c: &jmap::Client, method: &str, args: Value) -> Value {
    let response = c.call(json!([[method, args, "review"]])).expect("fixture JMAP transport");
    assert_eq!(response[0][0], method, "{}", response[0][1]["type"]);
    response[0][1].clone()
}

fn put_script(c: &jmap::Client, name: &str, text: &str, activate: bool) -> String {
    let account = c.account_for(SIEVE);
    let (blob, _) = c.upload_to(&account, text.as_bytes().to_vec(), "application/sieve").unwrap();
    let mut args = json!({"accountId":account, "create":{"test":{"name":name,"blobId":blob}}});
    if activate { args["onSuccessActivateScript"] = json!("#test"); }
    let r = call(c, "SieveScript/set", args);
    r["created"]["test"]["id"].as_str().expect("fixture script created").into()
}

fn cache(c: &jmap::Client) -> srv::Shared {
    let s = Arc::new(Mutex::new(srv::Cache::default()));
    srv::set_account(&s, &c.state_key());
    srv::load("filters", c, &s);
    assert!(s.lock().unwrap().filters_loaded);
    s
}

fn rule(id: &str, name: &str, condition: Value, actions: Value) -> Value {
    json!({"id":id,"name":name,"enabled":true,"matchType":"all","conditions":[condition],"actions":actions})
}

fn subject(value: &str) -> Value { json!({"field":"subject","comparator":"contains","value":value}) }

fn run(c: &jmap::Client, shared: &srv::Shared, key: &str) -> Result<(), String> {
    srv::button(key, shared).expect("expected one server job")(c, shared)
}

fn vacation(c: &jmap::Client) -> Value {
    call(c, "VacationResponse/get", json!({"accountId":c.account_for("urn:ietf:params:jmap:vacationresponse"),"ids":["singleton"]}))["list"][0].clone()
}

fn set_vacation(c: &jmap::Client, patch: Value) {
    let r = call(c, "VacationResponse/set", json!({"accountId":c.account_for("urn:ietf:params:jmap:vacationresponse"),"update":{"singleton":patch}}));
    assert!(r["updated"].get("singleton").is_some());
}

fn matching(c: &jmap::Client, folder: &str, text: &str) -> Vec<Value> {
    let roles = c.role_ids().unwrap();
    let ids = c.query_all("Email/query", &c.account, json!({"filter":{"inMailbox":roles[folder],"subject":text}})).unwrap();
    c.get_all("Email/get", &c.account, &ids, Some(&json!(["id","subject","keywords","from","blobId"]))).unwrap()
        .into_iter().filter(|v| v["subject"].as_str().is_some_and(|s| s.contains(text))).collect()
}

fn wait_mail(c: &jmap::Client, folder: &str, text: &str) -> Value {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(r) = matching(c, folder, text).into_iter().next() { return r; }
        assert!(Instant::now() < until, "mail with the review subject did not reach {folder}");
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn import(c: &jmap::Client, subject: &str) -> String {
    let inbox = c.role_ids().unwrap()["inbox"].clone();
    let mime = format!("From: {BOB}\r\nTo: {ALICE}\r\nSubject: {subject}\r\n\r\nReview fixture\r\n");
    let (blob, _) = c.upload(mime.into_bytes(), "message/rfc822").unwrap();
    let r = call(c, "Email/import", json!({"accountId":c.account,"emails":{"test":{"blobId":blob,"mailboxIds":{inbox:true},"keywords":{}}}}));
    r["created"]["test"]["id"].as_str().expect("imported test mail").into()
}

fn email_state(c: &jmap::Client) -> Value {
    call(c, "Email/get", json!({"accountId":c.account,"ids":[]}))["state"].clone()
}

fn flagged(c: &jmap::Client, ids: &[&str]) -> Vec<bool> {
    let r = call(c, "Email/get", json!({"accountId":c.account,"ids":ids,"properties":["id","keywords"]}));
    let messages = r["list"].as_array().expect("test messages");
    ids.iter().map(|id| messages.iter().find(|m| m["id"] == *id).expect("imported test message")["keywords"]["$flagged"] == true).collect()
}

#[test]
#[ignore = "uses the disposable loopback Alice/Bob accounts"]
fn settings_live_vacation_recheck() {
    assert_eq!(std::env::var("MDMAIL_SETTINGS_DISPOSABLE").ok().and_then(|value| value.parse().ok()),
        Some(crate::live_stalwart::settings_port()));
    let _scope = crate::settings::CacheScope::new();
    let alice = connect(ALICE, &std::env::var("MDMAIL_TEST_ALICE_PASSWORD").expect("fixture password"));
    let bob = connect(BOB, &std::env::var("MDMAIL_TEST_BOB_PASSWORD").expect("fixture password"));
    let shared = cache(&alice);
    set_vacation(&alice, json!({"isEnabled":false,"subject":"Old fixture reply","textBody":"This message must not be sent"}));
    srv::load("vacation", &alice, &shared);
    let before = vacation(&alice);
    assert!(srv::edit("server.vacation.subject", &json!("Confirmed fixture reply"), &shared).is_none());
    assert!(srv::edit("server.vacation.textBody", &json!("New message approved together with the switch"), &shared).is_none());
    let switch = srv::edit("server.vacation.isEnabled", &json!(true), &shared).expect("refusal");
    assert!(switch(&alice).unwrap_err().contains("Save or discard your message edits first"));
    assert_eq!(vacation(&alice), before);
    run(&alice, &shared, "server.vacation.saveAndSwitch").unwrap();
    bob.send(ALICE, "test combined switch", "Loopback review", None).unwrap();
    let mail = wait_mail(&bob, "inbox", "Confirmed fixture reply");
    let parts = call(&bob, "Email/get", json!({"accountId":bob.account,"ids":[mail["id"]],"properties":["bodyValues"],"fetchTextBodyValues":true}));
    assert!(parts["list"][0]["bodyValues"].as_object().unwrap().values().any(|part| {
        part["value"].as_str().is_some_and(|text| text.contains("New message approved together with the switch"))
    }));
    assert!(matching(&bob, "inbox", "Old fixture reply").is_empty());
    eprintln!("PASS draft switch refused; explicit confirmation saved and delivered the new reply");

    set_vacation(&alice, json!({"isEnabled":true,"subject":"Rule plus managed reply"}));
    let active = srv::read_filter_script(&alice).unwrap();
    assert_eq!(crate::vacation::active_vacation_script(&active.scripts), Some("managed"));
    srv::update_rules(&alice, &shared, &active.state, &Value::Null, |_| {
        vec![rule("recheck", "Mark the review mail", subject("One managed rule"), json!([{"type":"mark_read"}]))]
    }).unwrap();
    let include = r#"include :personal :optional :once "managed";"#;
    let filters = srv::read_filter_script(&alice).unwrap();
    assert_eq!(filters.text.matches(include).count(), 1);
    assert_eq!(vacation(&alice)["isEnabled"], true);
    bob.send(ALICE, "One managed rule, reply on", "Loopback review", None).unwrap();
    assert_eq!(wait_mail(&alice, "inbox", "One managed rule, reply on")["keywords"]["$seen"], true);
    wait_mail(&bob, "inbox", "Rule plus managed reply");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(matching(&bob, "inbox", "Rule plus managed reply").len(), 1);
    eprintln!("PASS active rule ran and Bob received exactly one reply; VacationResponse reported on");

    set_vacation(&alice, json!({"isEnabled":false,"subject":"Disabled from another client"}));
    assert_eq!(vacation(&alice)["isEnabled"], false);
    assert_eq!(srv::read_filter_script(&alice).unwrap().text, filters.text);
    srv::load("vacation", &alice, &shared);
    assert_eq!(shared.lock().unwrap().vacation.as_ref().unwrap()["isEnabled"], false);
    bob.send(ALICE, "One managed rule, reply off", "Loopback review", None).unwrap();
    assert_eq!(wait_mail(&alice, "inbox", "One managed rule, reply off")["keywords"]["$seen"], true);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(matching(&bob, "inbox", "Rule plus managed reply").len(), 1);
    assert!(matching(&bob, "inbox", "Disabled from another client").is_empty());
    eprintln!("PASS another client's switch-off prevented a reply with the include still present and the rule running");
}

#[test]
#[ignore = "uses the disposable loopback Alice/Bob accounts"]
fn settings_live_review() {
    assert_eq!(std::env::var("MDMAIL_SETTINGS_DISPOSABLE").ok().and_then(|value| value.parse().ok()),
        Some(crate::live_stalwart::settings_port()));
    let _scope = crate::settings::CacheScope::new();
    let alice = connect(ALICE, &std::env::var("MDMAIL_TEST_ALICE_PASSWORD").expect("fixture password"));
    let bob = connect(BOB, &std::env::var("MDMAIL_TEST_BOB_PASSWORD").expect("fixture password"));
    let mark = json!([{"type":"mark_read"}]);
    let ext = srv::read_filter_script(&alice).unwrap().extensions;
    let original = std::fs::read_to_string(std::env::var_os("MDMAIL_TEST_BULWARK_SCRIPT").expect("Bulwark-generated fixture path")).unwrap();
    let first = put_script(&alice, "bulk-review", &original, true);
    let stale = srv::read_filter_script(&alice).unwrap().state;
    let extra = put_script(&alice, "inactive-review", "keep;", false);
    let shared = cache(&alice);
    srv::button("server.rule.edit:r1", &shared);
    srv::edit("server.rule.name", &json!("Renamed review rule"), &shared);
    run(&alice, &shared, "server.rule.save").unwrap();
    let script = srv::read_filter_script(&alice).unwrap();
    assert_eq!(script.text.replace("\r\n", "\n"), original.replace("Original review rule", "Renamed review rule"));
    eprintln!("PASS 1 rename changed only the name in generated metadata and its comment");

    // Stale ifInState, then a change after the form was opened. Each action keeps the new script.
    let response = alice.request(json!([["SieveScript/set",{"accountId":alice.account_for(SIEVE), "ifInState":stale, "update":{first.clone():{"name":"must not persist"}}},"stale"]])).unwrap();
    assert_eq!(response[0][0], "error");
    assert_eq!(response[0][1]["type"], "stateMismatch");
    let shared = cache(&alice);
    srv::button("server.rule.edit:r2", &shared);
    let expected = srv::rule_delete_state("server.rule.delete:r2", &shared.lock().unwrap()).unwrap();
    let current = srv::read_filter_script(&alice).unwrap().text;
    let changed = format!("{current}\n# Added by the other client\nkeep;\n");
    put_script(&alice, "new-active-review", &changed, true);
    assert!(run(&alice, &shared, "server.rule.save").unwrap_err().contains("changed"));
    assert!(run(&alice, &shared, "server.rule.up").unwrap_err().contains("changed"));
    let delete = srv::confirmed_rule_delete("server.rule.delete:r2", &shared, expected).unwrap();
    assert!(delete(&alice, &shared).unwrap_err().contains("changed"));
    assert!(srv::save_raw_script(&alice, "stop;", &current).unwrap_err().contains("changed"));
    assert_eq!(srv::read_filter_script(&alice).unwrap().text, changed);
    eprintln!("PASS 4 Stalwart refused stale ifInState and mdmail refused stale save, reorder and delete");

    let shared = cache(&alice);
    srv::button("server.rule.edit:r2", &shared);
    run(&alice, &shared, "server.rule.up").unwrap();
    srv::load("filters", &alice, &shared);
    let expected = srv::rule_delete_state("server.rule.delete:r2", &shared.lock().unwrap()).unwrap();
    srv::confirmed_rule_delete("server.rule.delete:r2", &shared, expected).unwrap()(&alice, &shared).unwrap();
    let saved = srv::read_filter_script(&alice).unwrap();
    let snapshot = saved.scripts.iter().find(|s| s["id"] == extra).unwrap();
    assert_eq!(snapshot["isActive"], false);
    assert_eq!(alice.download_from(&alice.account_for(SIEVE), snapshot["blobId"].as_str().unwrap(), "review", "application/sieve").unwrap(), b"keep;");
    assert_eq!(sieve::parse(&saved.text).metadata["rules"][0]["id"], "r1");
    eprintln!("PASS 5 structured edit, reorder and delete left the inactive script unchanged");

    let handwritten = "if header :contains \"Subject\" \"preserved A\" { keep; }\nif header :contains \"Subject\" \"preserved B\" { stop; }";
    let handmade = put_script(&alice, "handmade-review", handwritten, true);
    let st = srv::read_filter_script(&alice).unwrap();
    let shared = cache(&alice);
    srv::update_rules(&alice, &shared, &st.state, &Value::Null, |_| vec![rule("new", "After handwritten blocks", subject("fixture-special"), mark.clone())]).unwrap();
    let saved = srv::read_filter_script(&alice).unwrap();
    assert_eq!(crate::vacation::target_script(&saved.scripts).unwrap()["id"], handmade);
    assert!(saved.text.contains("\"preserved A\" { keep; }") && saved.text.contains("\"preserved B\" { stop; }"));
    eprintln!("PASS 2 both handwritten blocks survived and the same script remained active");

    let unused: Vec<_> = saved.scripts.iter().filter(|s| s["isActive"] == false && !crate::vacation::is_vacation_script(s))
        .filter_map(|s| s["id"].as_str()).collect();
    let r = call(&alice, "SieveScript/set", json!({"accountId":alice.account_for(SIEVE), "destroy":unused}));
    assert!(r["notDestroyed"].as_object().is_none_or(|o| o.is_empty()));
    set_vacation(&alice, json!({"isEnabled":true,"subject":"Review vacation reply","textBody":"Saved before selecting a template", "htmlBody":"<p>Saved before selecting a template</p>"}));
    let active_vacation = srv::read_filter_script(&alice).unwrap();
    let vacation_script = crate::vacation::active_vacation_script(&active_vacation.scripts).expect("standalone vacation script");
    let include = format!(r#"include :personal :optional :once "{vacation_script}";"#);
    assert!(srv::save_raw_script(&alice, "keep;", &active_vacation.text).unwrap_err().contains("automatic replies"));
    eprintln!("PASS 8 raw save refused for stale text and an active standalone vacation script");
    let shared = cache(&alice);
    srv::update_rules(&alice, &shared, &active_vacation.state, &Value::Null, |_| vec![rule("new", "Live rule plus reply", subject("fixture-special"), mark.clone())]).unwrap();
    assert!(srv::read_filter_script(&alice).unwrap().text.contains(&include));
    bob.send(ALICE, "fixture-special plus vacation", "Loopback review", None).unwrap();
    assert_eq!(wait_mail(&alice, "inbox", "fixture-special plus vacation")["keywords"]["$seen"], true);
    wait_mail(&bob, "inbox", "Review vacation reply");
    srv::load("vacation", &alice, &shared);
    srv::edit("server.vacation.isEnabled", &json!(false), &shared).unwrap()(&alice).unwrap();
    // "managed" also runs the server's own rules and sender lists and answers nobody while the reply is
    // off, so its include stays (Bulwark filter-store H3, b57c9602); a standalone vacation script's goes
    let after_off = srv::read_filter_script(&alice).unwrap().text;
    if vacation_script == "managed" { assert_eq!(after_off.matches(&include).count(), 1, "{after_off}"); }
    else { assert!(!after_off.contains(&include), "{after_off}"); }
    eprintln!("PASS 3 Bob received the auto-reply, Alice's rule ran, and disabling vacation left the {vacation_script} include as the server's script needs it");

    for enabled in [false, true] {
        set_vacation(&alice, json!({"isEnabled":enabled,"subject":"Original reply", "textBody":"Kept until Save", "htmlBody":"<p>Original rich reply</p>"}));
        srv::load("vacation", &alice, &shared);
        let before = vacation(&alice);
        assert!(srv::button("server.vacation.useTemplate", &shared).is_none());
        assert_eq!(vacation(&alice), before);
        run(&alice, &shared, "server.vacation.saveMessage").unwrap();
        let after = vacation(&alice);
        assert_eq!(after["subject"], "Out of office");
        assert!(after["textBody"].as_str().unwrap().contains("Thank you for your message"));
        assert_eq!(after["isEnabled"], enabled);
    }
    bob.send(ALICE, "fixture template delivery", "Loopback review", None).unwrap();
    let r = wait_mail(&bob, "inbox", "Out of office");
    let reply = call(&bob, "Email/get", json!({"accountId":bob.account,"ids":[r["id"]],"properties":["bodyValues"],
        "fetchTextBodyValues":true,"fetchHTMLBodyValues":true,"maxBodyValueBytes":4096}));
    let parts = reply["list"][0]["bodyValues"].as_object().expect("automatic reply body parts");
    assert!(parts.values().any(|part| part["value"].as_str().is_some_and(|body| body.contains("Thank you for your message"))));
    set_vacation(&alice, json!({"isEnabled":false}));
    eprintln!("PASS 9 choosing a template with vacation off and on changed nothing until Save, and Bob received the saved text");

    let tag = format!("fixture-retroactive-{}", chrono::Utc::now().timestamp_millis());
    let one = import(&alice, &format!("{tag} 1"));
    let two = import(&alice, &format!("{tag} 2"));
    let other = import(&alice, "unmatched message for the Inbox test");
    let r = rule("retro", "Retroactive", subject(&tag), json!([{"type":"star"}]));
    let before = email_state(&alice);
    let (steps, state) = filters_x::scan_inbox(&alice, &r).unwrap();
    assert_eq!(email_state(&alice), before);
    assert_eq!(filters_x::plan_count(&steps), 2);
    assert!(matches!(filters_x::apply_plan(&alice, state, &steps), filters_x::Applied::Done(2)));
    assert_eq!(flagged(&alice, &[&one, &two, &other]), [true, true, false]);
    let three = import(&alice, &format!("{tag} 3"));
    let (steps, state) = filters_x::scan_inbox(&alice, &r).unwrap();
    import(&alice, "change inbox during review");
    let after_change = email_state(&alice);
    let applied = filters_x::apply_plan(&alice, state, &steps);
    assert!(matches!(applied, filters_x::Applied::Stale(0)));
    assert!(filters_x::applied_text(&applied, filters_x::plan_count(&steps)).starts_with("Your mail changed"));
    assert_eq!(email_state(&alice), after_change);
    assert_eq!(flagged(&alice, &[&three]), [false]);
    eprintln!("PASS 7 preview was read-only, exactly two matches changed, and a stale plan applied nothing");

    verify_conditions_and_actions(&alice, &bob, &ext);
    let tagged = "alice+tag@barbican.test";
    let outgoing = jmap::Outgoing { to: BOB.into(), subject: "fixture sub-address delivery".into(), text: "Loopback review".into(), sub_address: Some(tagged.into()), ..Default::default() };
    alice.send_message(&outgoing).unwrap();
    let delivered = wait_mail(&bob, "inbox", "fixture sub-address delivery");
    assert_eq!(delivered["from"][0]["email"], tagged);
    bob.send(tagged, "fixture sub-address reply", "Loopback review", None).unwrap();
    wait_mail(&alice, "inbox", "fixture sub-address reply");
    eprintln!("PASS 13 Bob saw Alice's tagged From, and Alice received the reply to that address");
    verify_security(&alice, &bob);
}

fn verify_conditions_and_actions(alice: &jmap::Client, bob: &jmap::Client, ext: &[String]) {
    let mut actions = vec![json!({"type":"move","value":"Archive"}), json!({"type":"copy","value":"INBOX"}),
        json!({"type":"forward","value":BOB,"keepCopy":true}), json!({"type":"mark_read"}), json!({"type":"star"}),
        json!({"type":"add_label","value":"review-tag"}), json!({"type":"discard"}), json!({"type":"keep"}), json!({"type":"stop"})];
    if sieve::action_offered("reject", ext) { actions.push(json!({"type":"reject","value":"Quoted \"reply\" with \\ and */"})); }
    assert!(!sieve::action_offered("reject", &[]));
    let conditions = [json!({"field":"from","comparator":"domain_is","value":"barbican.test"}),
        json!({"field":"to","comparator":"address_is","value":ALICE}), json!({"field":"cc","comparator":"contains","value":"review"}),
        json!({"field":"subject","comparator":"regex","value":"^review[0-9]+$"}),
        json!({"field":"header","headerName":"X-Review","comparator":"contains","value":"quoted \"value\" \\ */\nwith line break"}),
        json!({"field":"size","comparator":"greater_than","value":"100K"}),
        json!({"field":"body","comparator":"contains","value":"review"}),
        json!({"field":"attachment","comparator":"has_any","value":""}), json!({"field":"all","comparator":"any","value":""})];
    let mut rules: Vec<_> = conditions.into_iter().enumerate().map(|(i, cond)| rule(&format!("c{i}"), "Condition \"quote\" \\ */\nline", cond, json!([{"type":"stop"}]))).collect();
    rules.extend(actions.into_iter().enumerate().map(|(i, action)| rule(&format!("a{i}"), "Action coverage", subject("unmatched fixture marker"), json!([action]))));
    let script = sieve::generate_meta(&json!({"version":1,"rules":rules}), "", ext);
    let account = alice.account_for(SIEVE);
    let (blob, _) = alice.upload_to(&account, script.into_bytes(), "application/sieve").unwrap();
    let r = call(alice, "SieveScript/validate", json!({"accountId":account,"blobId":blob}));
    assert!(r["error"].is_null(), "condition/action validation: {}", r["error"]);
    let fwd = rule("forward", "Forward with a copy", subject("fixture forward and keep"), json!([{"type":"forward","value":BOB,"keepCopy":true}]));
    put_script(alice, "forward-review", &sieve::generate_meta(&json!({"version":1,"rules":[fwd]}), "", ext), true);
    alice.send(ALICE, "fixture forward and keep", "Loopback review", None).unwrap();
    wait_mail(alice, "inbox", "fixture forward and keep");
    wait_mail(bob, "inbox", "fixture forward and keep");
    eprintln!("PASS 6 validated all condition and advertised action types and quoting, and delivered a forwarded copy with Inbox kept (reject advertised: {})", sieve::action_offered("reject", ext));
}

/// Press `action` as the window does: a create runs at the press; a delete and switching encryption
/// ask first (`delete_prompt`, `confirm_prompt`), and the answer runs it.
fn press_security(c: &jmap::Client, shared: &srv::Shared, action: &str) {
    let job = {
        let st = &mut shared.lock().unwrap().sec;
        let asks = ["revoke.", "pk.remove:", "enc."].iter().any(|p| action.starts_with(p));
        assert_eq!(security::delete_prompt(st, action).is_some() || security::confirm_prompt(st, action).is_some(), asks, "{action}");
        if action == "enc.enable" {
            let warning = security::confirm_prompt(st, action).unwrap().1;
            assert!(warning.contains("private key") && warning.contains("cannot decrypt message content"));
        }
        let job = if asks { security::confirmed_button(st, action) } else { security::button(st, action) }.expect("the press's job");
        assert!(st.busy, "the press did not start the requested action: {}", st.status);
        job
    };
    job(c, shared).unwrap_or_else(|e| panic!("{}: {e}", action.split(':').next().unwrap_or(action)));
}

fn verify_security(alice: &jmap::Client, bob: &jmap::Client) {
    let alice_cache = Arc::new(Mutex::new(srv::Cache::default()));
    for (kind, label) in [("app", "Settings review app password"), ("key", "Settings review API key")] {
        security::load(alice, &alice_cache).unwrap();
        security::edit(&mut alice_cache.lock().unwrap().sec, &format!("{kind}.desc"), &json!(label));
        press_security(alice, &alice_cache, &format!("{kind}.create"));
        let secret = alice_cache.lock().unwrap().sec.shown.as_ref().expect("secret shown once").secret.clone();
        alice_cache.lock().unwrap().sec.forget_secrets();
        assert!(alice_cache.lock().unwrap().sec.shown.is_none());
        let authenticates = || {
            if kind == "app" { return jmap::Client::connect(&alice.base, ALICE, &secret).is_ok(); }
            let request = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
            request.get(format!("{}/jmap/session", alice.base)).bearer_auth(&secret).send().unwrap().status().is_success()
        };
        assert!(authenticates(), "the issued {kind} should authenticate");
        security::load(alice, &alice_cache).unwrap();
        let id = {
            let k = alice_cache.lock().unwrap();
            let list = if kind == "app" { &k.sec.app_passwords } else { &k.sec.api_keys };
            list.iter().find(|c| c.description == label).expect("created credential was listed").id.clone()
        };
        press_security(alice, &alice_cache, &format!("revoke.{kind}:{id}"));
        assert!(!authenticates(), "the revoked {kind} should be rejected");
        if let Some(trace) = std::env::var_os("MDMAIL_JMAP_TRACE") {
            let trace = std::fs::read_to_string(trace).expect("read the disposable client trace");
            assert!(trace.contains("/set") && !trace.contains(&secret), "credential leaked into the JMAP trace");
        }
        eprintln!("PASS 10 {kind} was created, its secret cleared on exit, authentication worked, then revocation took effect");
    }

    let bob_cache = Arc::new(Mutex::new(srv::Cache::default()));
    security::load(bob, &bob_cache).unwrap();
    {
        let path = std::path::PathBuf::from(std::env::var_os("MDMAIL_TEST_PUBLIC_CERT").expect("fixture certificate path"));
        let private_key = std::fs::read_to_string(path.with_file_name("fixture-key.pem")).unwrap();
        let cert = std::fs::read_to_string(path).unwrap();
        let mut k = bob_cache.lock().unwrap();
        security::edit(&mut k.sec, "pk.desc", &json!("Review certificate"));
        security::edit(&mut k.sec, "pk.key", &json!(private_key));
        assert!(security::button(&mut k.sec, "pk.add").is_some());
        assert!(k.sec.status.contains("Paste only your public key") && !k.sec.busy);
        security::edit(&mut k.sec, "pk.key", &json!(cert));
    }
    press_security(bob, &bob_cache, "pk.add");
    security::load(bob, &bob_cache).unwrap();
    let id = bob_cache.lock().unwrap().sec.public_keys.iter().find(|k| k.description == "Review certificate").unwrap().id.clone();
    security::button(&mut bob_cache.lock().unwrap().sec, &format!("enc.pick:{id}"));
    assert_eq!(bob_cache.lock().unwrap().sec.enc_pick.as_deref(), Some(id.as_str()));
    press_security(bob, &bob_cache, "enc.enable");
    security::load(bob, &bob_cache).unwrap();
    assert!(bob_cache.lock().unwrap().sec.encryption.enabled());
    alice.send(BOB, "fixture encryption delivery", "Bob-only encryption review", None).unwrap();
    let message = wait_mail(bob, "inbox", "fixture encryption delivery");
    let download = |message: &Value| bob.download(message["blobId"].as_str().unwrap(), "review.eml", "message/rfc822").unwrap();
    let mime = download(&message);
    let raw = String::from_utf8_lossy(&mime);
    assert_eq!(message["from"][0]["email"], ALICE);
    assert!(raw.to_ascii_lowercase().contains("pkcs7-mime") && !raw.contains("Bob-only encryption review"));
    press_security(bob, &bob_cache, "enc.disable");
    security::load(bob, &bob_cache).unwrap();
    assert!(!bob_cache.lock().unwrap().sec.encryption.enabled());
    alice.send(BOB, "fixture post-encryption delivery", "Bob plaintext after disabling", None).unwrap();
    let next = wait_mail(bob, "inbox", "fixture post-encryption delivery");
    assert!(String::from_utf8_lossy(&download(&next)).contains("Bob plaintext after disabling"));
    assert_eq!(download(&message), mime);
    press_security(bob, &bob_cache, &format!("pk.remove:{id}"));
    eprintln!("PASS 10/11 private key refused, public key added and removed with confirmation, Bob kept headers while the message body was encrypted, and encryption was switched off");
}

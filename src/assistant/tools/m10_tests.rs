use super::{fake, run_tool, Approve, Ctx, Host, Navigation, NavigationTarget};
use crate::assistant::{config::{Actions, Settings}, Cancel, ToolCall};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

fn call(ctx: &Ctx, name: &str, args: Value) -> String {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx).unwrap().content
}

fn context(s: &fake::Store, actions: Actions, host: Arc<dyn Host>) -> Ctx {
    let mut settings = Settings::default();
    settings.actions = actions;
    Ctx::new(&settings, host, Arc::new(fake::mail(s, vec![])), Cancel::new())
}

#[test]
fn raw_requests_preserve_call_ids_references_and_method_responses() {
    let s = fake::store();
    let host = Arc::new(fake::TestHost::new(true));
    let ctx = context(&s, Actions::Ask, host.clone());
    let account: Value = serde_json::from_str(&call(&ctx, "jmap_accounts", json!({}))).unwrap();
    assert_eq!(account[0]["server"], "l1");
    assert_eq!(account[0]["jmapAccounts"][0]["id"], "a");
    assert_eq!(account[0]["emails"], json!(["ann@example.test"]));
    let reads = call(&ctx, "jmap_request", json!({"account": "l1", "calls": [
        {"name": "Core/echo", "callId": "q", "args": {"x": "test"}},
        {"name": "Mailbox/get", "args": {"accountId": "a", "#ids": {"resultOf": "q", "name": "Core/echo", "path": "/x"}}}
    ]}));
    let r: Value = serde_json::from_str(&reads).unwrap();
    assert_eq!(r["responses"][0], json!(["Core/echo", {"x": "test"}, "q"]));
    assert_eq!(s.calls("Mailbox/get").last().unwrap()["#ids"]["resultOf"], "q");
    assert!(host.asked().is_empty());
}

#[test]
fn download_keeps_truncated_json_valid() {
    let small = "Subject: Test\r\n\r\ntest\r\n";
    let large = format!("Subject: Test\r\n\r\n{}", "\"".repeat(75_000));
    let store = fake::store().blob("large", &large).blob("small", small);
    let ctx = context(&store, Actions::Off, Arc::new(fake::TestHost::new(false)));
    let small_reply: Value = serde_json::from_str(&call(&ctx, "jmap_download", json!({"blobId": "small"}))).unwrap();
    assert_eq!(small_reply, json!({"text": small, "size": small.len(), "truncated": false, "contentType": "message/rfc822"}));
    let big: Value = serde_json::from_str(&call(&ctx, "jmap_download", json!({"blobId":"large"}))).unwrap();
    assert_eq!(big["size"], large.len());
    assert_eq!(big["truncated"], true);
}

#[derive(Default)]
struct Window(Mutex<Vec<String>>, bool);

impl Host for Window {
    fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { panic!("a navigation tool never asks") }
    fn navigate(&self, target: &NavigationTarget) -> Result<Navigation, String> {
        if self.1 { return Ok(Navigation::Deferred); }
        let path = match target {
            NavigationTarget::Message(m) => format!("{}/{}/{}", m.login, m.account, m.id),
            NavigationTarget::Folder { login, account, id } => format!("{login}/{account}/{id}"),
            NavigationTarget::Contacts => "contacts".into(),
        };
        self.0.lock().unwrap().push(path);
        Ok(Navigation::Opened)
    }
}

#[test]
fn window_tools_call_only_the_host() {
    let s = fake::store();
    let h = Arc::new(Window::default());
    let c = context(&s, Actions::Off, h.clone());
    call(&c, "open_message", json!({"id": fake::message("M1"), "where": "window"}));
    call(&c, "show_folder", json!({"folder": "/Inbox/Clients"}));
    call(&c, "open_address_book", json!({}));
    assert_eq!(*h.0.lock().unwrap(), ["l1/a/M1", "l1/a/work", "contacts"]);
    assert!(s.calls("Email/set").is_empty());
}

#[test]
fn superseded_window_tools_return_links_without_performing_navigation() {
    let s = fake::store();
    let host = Arc::new(Window(Mutex::default(), true));
    let ctx = context(&s, Actions::Off, host.clone());
    let cases = [
        ("open_message", json!({"id": fake::message("M1")}), NavigationTarget::Message(super::mail::MessageId {
            login: "l1".into(), account: "a".into(), id: "M1".into(),
        }), "Open Lunch on Thursday"),
        ("show_folder", json!({"folder": "/Inbox/Clients"}), NavigationTarget::Folder {
            login: "l1".into(), account: "a".into(), id: "work".into(),
        }, "Open /Inbox/Clients"),
        ("open_address_book", json!({}), NavigationTarget::Contacts, "Open Contacts"),
    ];
    for (name, args, target, label) in cases {
        let call = ToolCall { id: "test".into(), name: name.into(), args, invalid: false };
        let result = run_tool(&call, &ctx).unwrap();
        assert!(!result.is_error);
        assert!(result.content.contains("Navigation was deferred"));
        assert_eq!(result.navigation, Some((target, label.into())));
    }
    assert!(host.0.lock().unwrap().is_empty());
    assert!(s.calls("Email/set").is_empty());
}

#[test]
fn raw_jmap_refuses_security_methods_before_dispatch_in_every_mode() {
    for actions in [Actions::Off, Actions::Ask, Actions::Auto] {
        let store = fake::store();
        let host = Arc::new(fake::TestHost::new(true));
        let ctx = context(&store, actions, host.clone());
        for name in ["x:AppPassword/query", "X:ApiKey/set", "x:AccountPassword/get", "x:TOTP/set",
            "x:OTP/get", "x:PublicKey/get", "x:AccountSettings/set", "x:FutureAccountMethod/get",
            "Credential/set", "Account/changePassword"] {
            let result = call(&ctx, "jmap_request", json!({"account":"must-not-look-up@example.test", "calls":[
                {"name":"Core/echo", "args":{"ok":true}}, {"name":name}
            ]}));
            assert!(result.contains("unavailable to the assistant"), "{name}: {result}");
        }
        assert!(host.asked().is_empty() && store.requests().is_empty());
    }
}

#[test]
fn raw_results_drop_secret_fields_and_scrub_configured_keys() {
    let store = fake::store();
    let mut ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(true)));
    let settings = Arc::make_mut(&mut ctx.settings);
    settings.test_key(crate::assistant::config::Kind::OpenAi, "synthetic-key-90244");
    settings.test_key(crate::assistant::config::Kind::Anthropic, "az9");
    let result = call(&ctx, "jmap_request", json!({"calls":[{"name":"Core/echo", "args":{
        "password":"fake-password-01", "credentials":[{"value":"fake-secret-02"}],
        "nested":[{"refreshToken":"fake-token-03","private_key":"fake-private-04","otpAuth":"fake-otp-05",
            "sshKey":"fake-key-06", "keys":["fake-key-07"], "ssh_key":"fake-key-08", "SSH-KEY":"fake-key-09", "SSHK eYS":"fake-key-10", "ordinary":"from synthetic-key-90244"}],
        "account-az9":"retained", "verificationCode":"fake-code-11", "accountId":"a"
    }}]}));
    assert!(!result.contains("fake-") && !result.contains("synthetic-key-90244") && !result.contains("az9"));
    let r: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(r["responses"][0][1], json!({"nested":[{"ordinary":"from [redacted key]"}], "account-[redacted key]":"retained", "accountId":"a"}));
}

#[test]
fn raw_jmap_rejects_write_methods_and_arguments_before_any_dispatch() {
    for mode in [Actions::Auto, Actions::Ask, Actions::Off] {
        let store = fake::store();
        let host = Arc::new(fake::TestHost::new(true));
        let ctx = context(&store, mode, host.clone());
        for (name, args) in [
            ("Email/set", json!({})), ("Email/CoPy", json!({})), ("Email/import", json!({})),
            ("EmailSubmission/get", json!({})), ("Future/write", json!({})),
            ("x:MaskedEmail/set", json!({"create": {"new": {"enable":true}}})),
            ("Email/get", json!({"onSuccessDestroyEmail":false})),
            ("Email/get", json!({"#onSuccessUpdateEmail":{"path":"/ids"}})),
            ("Email/query", json!({"filter":{"on-success-update-email":null}})),
            ("Core/echo", json!({"dummy/Destroy":[]})),
        ] {
            let result = call(&ctx, "jmap_request", json!({"account":"must-not-be-resolved", "calls":[
                {"name":"Core/echo","args":{"value":"first"}}, {"name":name,"args":args}
            ]}));
            assert!(result.contains("read-only") && result.contains("named assistant tools"), "{name}: {result}");
        }
        assert!(super::find("jmap_upload").is_none());
        assert!(host.asked().is_empty() && store.requests().is_empty());
    }
}

#[test]
fn named_masked_address_creation_asks_even_in_automatic_mode() {
    let store = fake::store().object("a", "x:MaskedEmail", json!({"id":"existing"}));
    for approved in [false, true] {
        let host = Arc::new(fake::TestHost::new(approved));
        let ctx = context(&store, Actions::Auto, host.clone());
        let output = call(&ctx, "create_masked_address", json!({"website":" shop.example ", "description":" Shopping "}));
        let card = &host.asked()[0];
        assert!(card.always && card.description.starts_with("Create an enabled masked address on "));
        assert_eq!(card.details.as_deref(), Some("Website: shop.example\nDescription: Shopping"));
        assert_eq!(store.calls("x:MaskedEmail/set").len(), usize::from(approved));
        if approved { assert!(output.contains("Created masked address")); }
        else { assert!(output.contains("skipped")); }
    }
    assert_eq!(store.calls("x:MaskedEmail/set")[0]["create"]["new"],
        json!({"enable":true, "description":"Shopping", "forDomain":"shop.example"}));
}

#[test]
fn message_downloads_hide_the_same_attachment_that_the_named_reader_scrubs() {
    use base64::Engine;
    let key = "synthetic-mime-credential-J95";
    let attachment = json!({"private_key_pem":"hidden-private-material", "ordinary":format!("fixture {key}")}).to_string();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&attachment);
    let source = format!(concat!(
        "From: A <a@example.test>\r\nSubject: Test\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n",
        "--outer\r\nContent-Type: multipart/alternative; boundary=inner\r\n\r\n",
        "--inner\r\nContent-Type: text/plain\r\n\r\nVisible plain text {}\r\n",
        "--inner\r\nContent-Type: text/html\r\n\r\n<p>Visible HTML</p>\r\n--inner--\r\n",
        "--outer\r\nContent-Type: application/json\r\nContent-Disposition: attachment; filename=fixture.json\r\n",
        "Content-Transfer-Encoding: base64\r\n\r\n{}\r\n",
        "--outer\r\nContent-Type: text/plain; name=inline.txt\r\nContent-Disposition: inline\r\n\r\nHidden inline attachment\r\n--outer--\r\n"
    ), key, encoded);
    let store = fake::store().blob("blobmime-fixture", &source).blob("json-fixture", &attachment)
        .email("a", fake::email("mime-fixture", "inbox", "a@example.test", "b@example.test", "Test",
            "2026-11-30T00:00:00Z", "", &[json!({"name":"fixture.json","partId":"2","blobId":"json-fixture","type":"application/json"})]));
    let mut ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    Arc::make_mut(&mut ctx.settings).test_key(crate::assistant::config::Kind::OpenAi, key);
    let raw = call(&ctx, "read_message", json!({"id":fake::message("mime-fixture"),"raw":true}));
    let download = call(&ctx, "jmap_download", json!({"blobId":"blobmime-fixture","type":"text/plain"}));
    let value: Value = serde_json::from_str(&download).unwrap();
    assert_eq!(value["text"], raw);
    for forbidden in [key, &encoded, "hidden-private-material", "Hidden inline attachment"] {
        assert!(!raw.contains(forbidden), "{raw}");
    }
    assert!(raw.contains("Visible plain text [redacted key]") && raw.contains("<p>Visible HTML</p>"), "{raw}");
    assert!(raw.contains(&format!("fixture.json · application/json · {} bytes", attachment.len())), "{raw}");
    assert!(raw.contains("inline.txt · text/plain"), "{raw}");
    let named = call(&ctx, "read_attachment", json!({"id":fake::message("mime-fixture"),"name":"fixture.json"}));
    assert!(named.contains("fixture [redacted key]") && !named.contains("hidden-private-material") && !named.contains(key), "{named}");
    let direct = run_tool(&ToolCall { id:"test".into(), name:"jmap_download".into(),
        args:json!({"blobId":"json-fixture","type":"application/json"}), invalid:false }, &ctx);
    assert!(direct.unwrap_err().contains("Use read_attachment"));
}

#[test]
fn raw_jmap_refuses_push_subscriptions_and_sensitive_result_paths_before_dispatch() {
    let store = fake::store();
    let ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    let denied = call(&ctx, "jmap_request", json!({"calls":[{"name":"PushSubscription/get"}]}));
    assert!(denied.contains("Push subscription details"));
    for path in ["/verificationCode", "/list/*/verifiCATION-code", "/list/0/private_key", "/keys", "/map~1accessToken"] {
        let denied = call(&ctx, "jmap_request", json!({"calls":[
            {"name":"Email/get", "callId":"q"},
            {"name":"Mailbox/get", "args":{"#ids":{"resultOf":"q", "name":"Email/get", "path":path}}}
        ]}));
        assert!(denied.contains("result references cannot select"), "{path}: {denied}");
    }
    assert!(store.requests().is_empty());
}

#[test]
fn raw_jmap_rejects_blob_body_access_before_dispatch() {
    let store = fake::store();
    let ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    for (name, args) in [
        ("Blob/get", json!({"ids":["b2"]})),
        ("vendor.BLOB/get", json!({})),
        ("Email/parse", json!({"blobIds":["b2"]})),
        ("SieveScript/get", json!({})),
        ("Email/get", json!({"fetchAllBodyValues":true})),
        ("Email/get", json!({"properties":["id","bodyValues"]})),
        ("Email/get", json!({"#properties":{"resultOf":"q","name":"Core/echo","path":"/properties"}})),
    ] {
        let result = call(&ctx, "jmap_request", json!({"calls":[
            {"name":"Core/echo", "callId":"q", "args":{"properties":["bodyValues"]}}, {"name":name, "args":args}
        ]}));
        assert!(result.contains("cannot read blob bodies") && result.contains("jmap_download"), "{result}");
    }
    assert!(store.requests().is_empty());
    let result = call(&ctx, "jmap_request", json!({"calls":[{"name":"Email/get","args":{"accountId":"a","ids":["M2"],"properties":["id","blobId"]}}]}));
    assert!(result.contains("blobId"), "{result}");
}

#[test]
fn sensitive_stems_are_scrubbed_in_data_and_refused_in_references() {
    let fields = ["private_key_pem", "PRIVATE_KEY_PKCS8", "privateKeyBase64", "privATE-KEY-Bytes", "usersecretV2",
        "PASSWORDHash", "legacy-passwd-value", "session-token-value", "actual_API_key_value", "apiKeyV4",
        "CredentialStoreId", "publicPEMBytes", "verify-verification_code_text", "keys/production", "keys.production"];
    let store = fake::store();
    let ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    for field in fields {
        let output = call(&ctx, "jmap_request", json!({"calls":[
            {"name":"Core/echo","args":{"data":{"safe":"visible", (field):"raw-secret-fixture"}}}
        ]}));
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["responses"][0][1]["data"], json!({"safe":"visible"}), "{field}");
    }
    let before = store.requests().len();
    for field in fields {
        let output = call(&ctx, "jmap_request", json!({"calls":[
            {"name":"Core/echo","callId":"q"},
            {"name":"Mailbox/get","args":{"#ids":{"resultOf":"q","name":"Core/echo","path":format!("/items/*/{}", field.replace('/', "~1"))}}}
        ]}));
        assert!(output.contains("result references cannot select"), "{field}: {output}");
    }
    assert_eq!(store.requests().len(), before);
}

#[test]
fn raw_download_accepts_exactly_sixteen_mib_and_refuses_one_more_byte() {
    let limit = 16 * 1024 * 1024;
    let header = "Subject: Limit\r\n\r\n";
    let text = format!("{header}{}", "v".repeat(limit - header.len()));
    let store = fake::store().blob("at-limit", &text).blob("over-limit", &(text + "x"));
    let ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    let output = call(&ctx, "jmap_download", json!({"blobId":"at-limit","type":"text/plain"}));
    let value: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(value["size"], limit);
    assert_eq!(value["truncated"], true);
    assert!(value["text"].as_str().unwrap().starts_with("Subject: Limit\r\n\r\nvvvv"));
    let over = run_tool(&ToolCall { id:"test".into(), name:"jmap_download".into(),
        args: json!({"blobId":"over-limit","type":"text/plain"}), invalid:false }, &ctx);
    assert!(over.unwrap_err().contains("too large to inspect safely"));
}

#[test]
fn attachment_read_decodes_utf16_bom_declared_and_alternating_nuls_before_scrubbing() {
    let key = "synthetic-wide-attachment-Z83";
    let plain = format!("Visible before {key} and after");
    let le = plain.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    let be = plain.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    let bom = [&[0xff, 0xfe][..], &le].concat();
    let declared = format!("日本語の文書にある値 {key}");
    let declared = declared.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    let examples = [("bom", None, &bom), ("le", None, &le), ("be", None, &be), ("declared", Some("UTF-16BE"), &declared)];
    let mut store = fake::store();
    for (id, charset, bytes) in examples {
        store = store.email("a", fake::email(id, "inbox", "a@example.test", "b@example.test", "Wide body",
            "2026-11-30T00:00:00Z", "", &[json!({"partId":"p","blobId":id,"name":"wide.txt","type":"text/plain","charset":charset})]))
            .blob_bytes(id, bytes);
    }
    let mut ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(true)));
    Arc::make_mut(&mut ctx.settings).test_key(crate::assistant::config::Kind::OpenAi, key);
    for (id, _, _) in examples {
        let body = call(&ctx, "read_attachment", json!({"id":fake::message(id),"name":"wide.txt"}));
        assert!(body.contains("[redacted key]") && !body.contains(key) && !body.contains('\0'), "{body}");
        assert!(body.contains(if id == "declared" { "日本語の文書" } else { "and after" }), "{body}");
    }
}

#[test]
fn encoded_mail_headers_and_raw_html_scrub_keys_before_they_leave_the_tools() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let key = "fixture-header-key-K84";
    let encoded = format!("=?UTF-8?B?{}?=", STANDARD.encode(key));
    let mut email = fake::email("encoded", "inbox", "a@example.test", "b@example.test", "Message", "2026-11-30T00:00:00Z", "", &[]);
    email["headers"] = json!([{"name":"Subject","value":format!("Visible {encoded}")}]);
    email["header:Subject:asRaw:all"] = json!([encoded]);
    let blob_id = email["blobId"].as_str().unwrap().to_owned();
    let html = format!("From: a@example.test\r\nSubject: {encoded}\r\nContent-Type: text/html\r\n\r\n<p>Keep fixture-header-&#107;ey-K84 here</p>");
    let store = fake::store().email("a", email).blob(&blob_id, &html);
    let mut ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(true)));
    Arc::make_mut(&mut ctx.settings).test_key(crate::assistant::config::Kind::OpenAi, key);
    let headers = call(&ctx, "read_message", json!({"id":fake::message("encoded"),"headers":true}));
    assert!(headers.contains("Subject: Visible [redacted key]") && !headers.contains(&encoded), "{headers}");
    let raw = call(&ctx, "read_message", json!({"id":fake::message("encoded"),"raw":true}));
    assert!(raw.contains("<p>Keep [redacted key] here</p>") && !raw.contains("&#107;"), "{raw}");
    let raw_headers = call(&ctx, "jmap_request", json!({"calls":[{"name":"Email/get","args":{
        "accountId":"a","ids":["encoded"],"properties":["headers","header:Subject:asRaw:all"]}}]}));
    let raw_headers: Value = serde_json::from_str(&raw_headers).unwrap();
    let row = &raw_headers["responses"][0][1]["list"][0];
    assert_eq!(row["header:Subject:asRaw:all"], json!(["[redacted key]"]));
    assert_eq!(row["headers"][0]["value"], "Visible [redacted key]");
    let before = store.requests().len();
    let snippets = call(&ctx, "jmap_request", json!({"calls":[{"name":"SearchSnippet/get","args":{"accountId":"a"}}]}));
    assert!(snippets.contains("search_mail"));
    assert_eq!(store.requests().len(), before);
}

use super::*;
use crate::{jmap, recovery::Entry, rte::{self, html, model::Doc}};
use serde_json::{json, Value};

const PUNCTUATED_IMAGES: &str = "<p>Pictures</p><img src=\"cid:dir/image%25.png\"><img src=\"CID:dir%2Fimage.png\">";

fn wire(out: &jmap::Outgoing, draft: bool) -> Value {
    jmap::build_email_object(out, &json!({"email":"self@example.test"}), "fixture-box", draft, "self@example.test").unwrap()
}

fn record(rows: &mut Vec<Value>, name: &str, plain: bool, c: &mut Composer) {
    c.sync_body();
    let mut draft = wire(&compose::outgoing(&c.saved_form()), true);
    if let Some(header) = draft.as_object_mut().unwrap().shift_remove(&format!("header:{}:asText", rte::origin::DRAFT_HEADER)) {
        assert!(rte::origin::read_draft_header(header.as_str().unwrap(), draft["bodyValues"]["t"]["value"].as_str().unwrap()).is_some());
    }
    rows.push(json!({
        "case": name, "plain_text_only": plain,
        "send": wire(&compose::outgoing(&c.form()), false),
        "draft": draft,
    }));
}

fn message() -> Value {
    // No receivedAt: the protocol fixtures exercise attribution without baking
    // the machine's local offset or timezone rules into the golden.
    json!({
        "id": "original", "subject": "Fixture subject",
        "from": [{"email":"sender@example.test","name":"Fixture Sender"}],
        "to": [{"email":"self@example.test"}],
        "htmlBody": [{"partId":"h","type":"text/html"}],
        "textBody": [{"partId":"t","type":"text/plain"}],
        "bodyValues": {"h":{"value":"<p>Original <b>text</b><img src=\"cid:quoted-image\" alt=\"Photo\"></p>"},"t":{"value":"Original text"}},
        "attachments": [
            {"cid":"quoted-image","blobId":"quoted-blob","type":"image/png","name":"Quoted.png","size":20},
            {"blobId":"pdf-blob","type":"application/pdf","name":"Agenda.pdf","size":32}
        ]
    })
}

fn signed(opening: &compose::Opening) -> Composer {
    let signature = crate::identities::clean_signature_html(
        r#"<p><b>Robin</b> <a href="https://example.test/info">Info</a> <a href="tel:5550">Phone</a> <a href="./card">Card</a></p>"#);
    let (sender, _) = compose::set_identities("self@example.test", "", &[json!({
        "id": "identity", "email":"self@example.test", "htmlSignature": signature
    })], &opening.reply);
    assert!(compose::apply_signature(sender as i32));
    Composer::new("Fixture", "", opening)
}

fn native_join(rows: &mut Vec<Value>, c: &mut Composer, name: &str, plain: bool, first: &str) {
    use mdshared_ui::{gfx::Gfx, keys::{KeyName, Mods}, textarea::Outcome};
    let mut gfx = Gfx::new();
    let area = Area::new(Rect::new(0.0, 0.0, 360.0, 160.0), Face::Ui, 14.0, 1.0);
    let at = c.body.text().find(first).unwrap() + first.len();
    assert_eq!(c.body.text().as_bytes()[at], b'\n');
    c.body.select_range(at..at + 1);
    assert_eq!(c.body.key_with_repeat(&mut gfx, area, &KeyName::Char(','), Mods::default(), Some(", "), false), Outcome::Edited);
    c.body_dirty = true;
    c.track_quote();
    record(rows, name, plain, c);
    let ctrl = Mods { ctrl: true, ..Mods::default() };
    for (suffix, key) in [("undo", 'z'), ("redo", 'y')] {
        assert_eq!(c.body.key_with_repeat(&mut gfx, area, &KeyName::Char(key), ctrl, None, false), Outcome::Edited);
        c.body_dirty = true;
        c.track_quote();
        record(rows, &format!("{name} {suffix}"), plain, c);
    }
}

fn recovery_composer(saved: &jmap::Outgoing) -> (Composer, Value) {
    let entry = Entry::from_outgoing("entry", "fixture", "Recovered", "", 0, saved);
    let (doc, quoted_inline, complete) = entry.document();
    let restored = entry.to_outgoing();
    compose::set_recovered(compose::Recovered {
        in_reply_to: vec![], references: vec![], answering: None, forwarding: false,
        attachments: entry.attachments(), draft_id: restored.replaces_draft.clone(), draft_account: None, quoted_inline,
    });
    rte::set_doc(doc);
    let mut c = Composer::new("Recovered", "", &compose::Opening::default());
    c.recovered_html = entry.html.is_some();
    (c, json!({"complete":complete,"wire":wire(&restored, true)}))
}

fn compatibility_edges(rows: &mut Vec<Value>) {
    crate::settings::set_pref("plainTextMode", json!(false));
    let mut source = message();
    source["attachments"][0]["disposition"] = json!("attachment");
    source["attachments"].as_array_mut().unwrap().push(json!({
        "blobId":"quoted-blob","name":"Separate.png","type":"image/png","disposition":"attachment"
    }));
    let opening = compose::start(compose::ComposeKind::Forward, Some(&source), "self@example.test", &[]);
    record(rows, "forward attachment disposition and shared blob", false, &mut Composer::new("Forward", "", &opening));

    let html_source = "<style>.logo{background:url(cid:logo)}</style><!--[if mso]><img src=\"cid:logo\"><![endif]-->";
    rows.push(json!({"case":"reader stylesheet and conditional CID", "refs":html::cid_references(html_source),
        "reader":html::replace_cid(html_source, "logo", "data:image/png;base64,AA==")}));

    let img = PUNCTUATED_IMAGES;
    rows.push(json!({"case":"CID URL punctuation and case", "refs":html::cid_references(img), "gate":html::plain_image_draft(img),
        "images":html::image_cids(img), "html":html::export(&Doc { blocks:html::import(img) })}));
    let draft = json!({"id":"punctuation","htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":img}},
        "attachments":[{"cid":"dir/image%25.png","blobId":"raw-image","name":"Raw.png","type":"image/png"},
            {"cid":"dir%2Fimage.png","blobId":"escaped-image","name":"Escaped.png","type":"image/png"}]});
    let (opening, _) = compose::start_draft(&draft);
    record(rows, "CID URL punctuation draft MIME", false, &mut Composer::new("Draft", "", &opening));

    let source = "<table><tr><td><pre>Code  \t</pre></td><td>Next</td></tr></table>";
    let doc = Doc { blocks: html::import(source) };
    rows.push(json!({"case":"preformatted table cell","html":html::export(&doc),"text":html::to_text(&doc)}));

    let saved = jmap::Outgoing {
        html: Some("<p><strong>Draft</strong></p><img src=\"cid:good\"><img src=\"cid:bad\">".into()),
        text: "Draft".into(), replaces_draft: Some("original".into()),
        inline: [("good", "good-blob"), ("bad", "")].into_iter().map(|(cid, blob)| {
            (cid.into(), jmap::Attachment { blob_id: blob.into(), name: format!("{cid}.png"), mime: "image/png".into(), size: 5 })
        }).collect(),
        ..Default::default()
    };
    let (_, recovered) = recovery_composer(&saved);
    rows.push(json!({"case":"recovery with one invalid inline part","recovery":recovered}));

    let saved = jmap::Outgoing {
        html: Some("<p>Literal cid:unused</p><p><strong>Robin</strong> <a href=\"cid:signature-file\">Card</a></p>".into()),
        text: "Literal cid:unused\nRobin Card <cid:signature-file>".into(),
        draft_signature: Some((1, 2)), replaces_draft: Some("signature-draft".into()),
        inline: vec![("signature-file".into(), jmap::Attachment { blob_id:"signature-blob".into(),
            name:"Card.pdf".into(), mime:"application/pdf".into(), size:5 })],
        ..Default::default()
    };
    let (_, recovered) = recovery_composer(&saved);
    rows.push(json!({"case":"default recovery of signature CID link and literal CID text","recovery":recovered}));
}

#[test]
fn flag_off_matches_dfca648_outgoing() {
    // the legacy plain composer; the rich editor is the default now
    let _legacy = crate::compose::RichEditorScope::for_mode(false);
    use compose::ComposeKind::{Forward, New, Reply};
    assert_ne!(std::env::var("MDMAIL_RICH_COMPOSE").as_deref(), Ok("1"));
    // Tests that install the live settings singleton can otherwise redirect
    // set_pref away from this corpus's private settings cache.
    let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
    let _prefs = crate::settings::CacheScope::new();
    crate::settings::set_pref("signatureSeparatorEnabled", json!(false));
    crate::settings::set_pref("signaturePosition", json!("below_quote"));
    let mut rows = Vec::new();
    for plain in [false, true] {
        crate::settings::set_pref("plainTextMode", json!(plain));
        let opening = compose::start(New, None, "self@example.test", &[]);
        let mut c = Composer::new("New", "", &opening);
        assert!(c.replace_body_range(0..0, "First\nSecond"));
        record(&mut rows, "new draft", plain, &mut c);

        let opening = compose::start(New, None, "self@example.test", &[]);
        let mut c = signed(&opening);
        assert!(c.replace_body_range(0..0, "One\nTwo\n\n"));
        c.sync_body();
        assert!(c.replace_body_range(3..4, " "));
        record(&mut rows, "HTML signature and multiline edit", plain, &mut c);

        for open in [false, true] {
            let m = message();
            let opening = compose::start(Reply, Some(&m), "self@example.test", &[]);
            let mut c = signed(&opening);
            assert!(c.replace_body_range(0..0, "My reply"));
            c.sync_body();
            if open { c.toggle_quote(); }
            let end = c.body.text().len();
            assert!(c.replace_body_range(end..end, "\n"));
            c.sync_body();
            let name = c.body.text().find("Robin").unwrap();
            assert!(c.replace_body_range(name..name + 1, "X"));
            record(&mut rows, if open { "unfolded signed reply" } else { "folded signed reply" }, plain, &mut c);
        }

        let m = message();
        let opening = compose::start(Reply, Some(&m), "self@example.test", &[]);
        let mut c = signed(&opening);
        assert!(c.replace_body_range(0..0, "Hi\nthere"));
        c.sync_body();
        native_join(&mut rows, &mut c, "signed reply line-break join", plain, "Hi");

        let mut reopened = m.clone();
        let mut doc = rte::doc();
        doc.blocks[0].runs[0].marks.bold = true;
        reopened["id"] = json!("formatted-reply");
        reopened["bodyValues"]["h"]["value"] = json!(html::export(&doc));
        let opens = compose::composer_draft(&reopened);
        let (opening, _) = compose::start_draft(&reopened);
        let mut c = Composer::new("Reopened reply", "", &opening);
        record(&mut rows, "formatted reopened reply", plain, &mut c);
        rows.last_mut().unwrap()["reopens"] = json!(opens);

        let m = message();
        let opening = compose::start(Forward, Some(&m), "self@example.test", &[]);
        let mut c = Composer::new("Forward", "", &opening);
        assert!(c.replace_body_range(0..0, "Forwarding"));
        record(&mut rows, "forward with regular and related parts", plain, &mut c);

        for (name, markup, inline) in [
            ("table", "<p>Plan</p><table><tr><td>A</td><td>B</td></tr></table>", vec![]),
            ("CID image", "<p>Photo</p><img src=\"cid:photo\" alt=\"A photo\"><p>After</p>", vec![
                json!({"cid":"photo","blobId":"photo-blob","type":"image/png","name":"Photo.png","size":24})
            ]),
        ] {
            let doc = Doc { blocks: html::import(markup) };
            let m = json!({
                "id": "saved", "htmlBody": [{"partId":"h","type":"text/html"}],
                "bodyValues":{"h":{"value":html::export(&doc)}},"attachments":inline
            });
            let opens = compose::composer_draft(&m);
            let (opening, _) = compose::start_draft(&m);
            let mut c = Composer::new("Draft", "", &opening);
            assert!(c.replace_body_range(0..0, "New "));
            record(&mut rows, name, plain, &mut c);
            rows.last_mut().unwrap()["reopens"] = json!(opens);
        }

        let saved = jmap::Outgoing {
            text: "Recovered\nPhoto\n[Image]".into(),
            html: Some(html::export(&Doc { blocks: html::import("<h2>Recovered</h2><p>Photo</p><img src=\"cid:recovered\">") })),
            inline: vec![("recovered".into(), jmap::Attachment { blob_id: "recovered-blob".into(), mime: "image/png".into(), name: "Image.png".into(), size: 64 })],
            attachments: vec![jmap::Attachment { blob_id: "recover-pdf".into(), mime: "application/pdf".into(), name: "Paper.pdf".into(), size: 70 }],
            replaces_draft: Some("recovered-draft".into()), ..Default::default()
        };
        let (mut c, recovery) = recovery_composer(&saved);
        record(&mut rows, "crash recovery", plain, &mut c);
        rows.last_mut().unwrap()["recovery"] = recovery;

        let saved = jmap::Outgoing {
            text: "Alpha\nBeta\nRobin".into(),
            html: Some(html::export(&Doc { blocks: html::import("<p>Alpha</p><p>Beta</p><p><b>Robin</b></p>") })),
            draft_signature: Some((2, 3)), replaces_draft: Some("recovered-signature".into()), ..Default::default()
        };
        let (mut c, _) = recovery_composer(&saved);
        native_join(&mut rows, &mut c, "recovered HTML line-break join", plain, "Alpha");
    }
    compatibility_edges(&mut rows);
    let actual = serde_json::to_string_pretty(&rows).unwrap() + "\n";
    if let Some(path) = std::env::var_os("MDMAIL_EQUIVALENCE_OUTPUT") {
        std::fs::write(path, &actual).unwrap();
    } else {
        let mut golden: Vec<Value> = serde_json::from_str(include_str!("../../tests/fixtures/compose-dfca648.json")).unwrap();
        // Keep the historical fixture intact and apply only the intentional wire changes:
        // plain replies and forwards project the retained photo as an image label and file,
        // and a separately named part with the same blob travels as its own attachment.
        for (case, plain, file) in [
            ("folded signed reply", true, "Quoted.png"),
            ("unfolded signed reply", true, "Quoted.png"),
            ("signed reply line-break join", true, "Quoted.png"),
            ("signed reply line-break join undo", true, "Quoted.png"),
            ("signed reply line-break join redo", true, "Quoted.png"),
            ("forward with regular and related parts", true, "Quoted.png"),
            ("forward attachment disposition and shared blob", false, "Separate.png"),
        ] {
            let row = golden.iter_mut().find(|row| row["case"] == case && row["plain_text_only"] == plain).unwrap();
            for kind in ["send", "draft"] {
                let part = json!({
                    "blobId":"quoted-blob", "type":"image/png", "name":file, "disposition":"attachment"
                });
                if plain {
                    let (source, caption) = if case.starts_with("forward") { ("Original text", "[Photo]") } else { ("> Original text", "> [Photo]") };
                    let text = row[kind]["bodyValues"]["t"]["value"].as_str().unwrap();
                    row[kind]["bodyValues"]["t"]["value"] = json!(text.replacen(source, &format!("{source}\n{caption}"), 1));
                    if kind == "draft" {
                        let header = format!("header:{}:asText", jmap::SIGNATURE_HEADER);
                        if let Some((start, end)) = row[kind][&header].as_str().and_then(|range| range.split_once('-')) {
                            let (start, end) = (start.parse::<usize>().unwrap(), end.parse::<usize>().unwrap());
                            row[kind][&header] = json!(format!("{}-{}", start + 1, end + 1));
                        }
                    }
                }
                let body = &mut row[kind]["bodyStructure"];
                if let Some(parts) = body.get_mut("subParts").and_then(Value::as_array_mut) { parts.push(part); }
                else {
                    assert_eq!(body["type"], "text/plain");
                    *body = json!({"type":"multipart/mixed", "subParts":[std::mem::take(body), part]});
                }
            }
        }
        for (case, blob, name) in [("formatted reopened reply", "quoted-blob", "Quoted.png"),
            ("CID image", "photo-blob", "Photo.png")] {
            let row = golden.iter_mut().find(|row| row["case"] == case && row["plain_text_only"] == true).unwrap();
            for kind in ["send", "draft"] {
                let mail = &mut row[kind];
                mail["bodyValues"].as_object_mut().unwrap().remove("h");
                let mut parts = vec![json!({"partId":"t","type":"text/plain"})];
                if case == "formatted reopened reply" {
                    parts.push(json!({"blobId":"pdf-blob","type":"application/pdf","name":"Agenda.pdf","disposition":"attachment"}));
                }
                parts.push(json!({"blobId":blob,"type":"image/png","name":name,"disposition":"attachment"}));
                mail["bodyStructure"] = json!({"type":"multipart/mixed","subParts":parts});
            }
        }
        // An untouched draft keeps the MIME alternatives supplied by the fixture.
        let saved_reply = golden.iter().find(|row| row["case"] == "signed reply line-break join redo"
            && row["plain_text_only"] == false).unwrap()["draft"]["bodyValues"]["h"]["value"]
            .as_str().unwrap().replacen("Hi<strong>", "<strong>Hi</strong><strong>", 1);
        for row in golden.iter_mut().filter(|row| row["case"] == "formatted reopened reply") {
            for kind in ["send", "draft"] {
                row[kind]["bodyValues"]["t"]["value"] = message()["bodyValues"]["t"]["value"].clone();
                if row["plain_text_only"] == false { row[kind]["bodyValues"]["h"]["value"] = json!(saved_reply); }
            }
        }
        let row = golden.iter_mut().find(|row| row["case"] == "CID URL punctuation draft MIME").unwrap();
        for kind in ["send", "draft"] {
            row[kind]["bodyValues"]["h"]["value"] = json!(PUNCTUATED_IMAGES);
            row[kind]["bodyStructure"]["subParts"][1]["subParts"].as_array_mut().unwrap().push(
                json!({"blobId":"escaped-image","type":"image/png","name":"Escaped.png","disposition":"inline","cid":"dir%2Fimage.png"}));
        }
        let golden = serde_json::to_string_pretty(&golden).unwrap() + "\n";
        if actual != golden {
            let at = actual.bytes().zip(golden.bytes()).position(|(a, b)| a != b).unwrap_or(actual.len().min(golden.len()));
            let line = actual.as_bytes()[..at].iter().filter(|b| **b == b'\n').count();
            panic!("flag-off wire output diverged at byte {at}, line {}\nbranch: {:?}\nmain:   {:?}", line + 1,
                actual.lines().nth(line), golden.lines().nth(line));
        }
    }
}

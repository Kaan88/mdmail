//! `page::quiet_remote`: what Servo's prefetcher could fetch is moved aside.
#[path = "../src/page.rs"]
mod page;
use page::quiet_remote as q;

#[test]
fn remote_sources_move_aside() {
    assert_eq!(q(r#"<img src="https://x/a.png" width=1>"#), r#"<img data-blocked data-blocked-src="https://x/a.png" width=1>"#);
    assert_eq!(q("<IMG\tSRC=http://x/a>"), "<IMG data-blocked\tdata-blocked-SRC=http://x/a>");
    assert_eq!(q("<img/src='//x/a'>"), "<img data-blocked/data-blocked-src='//x/a'>");
    // an entity-encoded scheme is still not data:, so it goes aside too
    assert_eq!(q(r#"<img src="&#104;ttp://x/a">"#), r#"<img data-blocked data-blocked-src="&#104;ttp://x/a">"#);
    assert_eq!(q(r#"<link rel=stylesheet href="https://x/s.css">"#), r#"<link rel=stylesheet data-blocked-href="https://x/s.css">"#);
    assert_eq!(q(r#"<script src="https://x/s.js"></script>"#), r#"<script data-blocked-src="https://x/s.js"></script>"#);
    assert_eq!(q(r#"<img src=a src=b>"#), r#"<img data-blocked data-blocked-src=a data-blocked-src=b>"#);
}

#[test]
fn local_pictures_and_other_tags_stay() {
    for s in [r#"<img src="data:image/png;base64,AA==">"#, r#"<img src=" DATA:image/gif,x">"#, r#"<a href="https://x">x</a>"#, "<p>a < b</p>", "<img", "<img src=\"https://x"] {
        let out = q(s);
        if s.starts_with("<img src=\"https") { assert!(out.contains("data-blocked-src")); continue; }
        assert_eq!(out, s);
    }
}

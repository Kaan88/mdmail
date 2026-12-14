"""Build the spike's mail corpus: one message body per .html file.

    python3 -I corpus/prepare.py <mdmail checkout> <out dir> [<cache dir>]

Sources, in this order:
  * the repository's own HTML fixtures: src/fixtures/copycode/*.html (notification and newsletter
    shapes) and the text/html part of each src/fixtures/mail/*.eml that has one;
  * public, MIT-licensed or published-as-examples email templates, cloned at pinned commits (not
    committed here): Cerberus, Postmark's transactional templates, Mailchimp's email-blueprints
    and Lee Munroe's responsive template;
  * two made here: a message with an inline picture as the reader hands it over (cid: already
    turned into a data: URI, main.rs inline_cid_images) and a long plain-text body as <pre>.
"""
import base64, email, email.policy, os, struct, subprocess, sys, zlib

PUBLIC = {
    # repo: (commit, [(path in repo, name)])
    "TedGoas/Cerberus": ("af3cec9dd12fbbea0c6e9a1b0bf82a0479726957", [
        ("cerberus-hybrid.html", "pub-cerberus-hybrid"),
        ("cerberus-responsive.html", "pub-cerberus-responsive"),
    ]),
    "ActiveCampaign/postmark-templates": ("fa73527acb4eb59cf673a54572d213e908f1515c", [
        ("templates-inlined/basic/receipt/content.html", "pub-postmark-receipt"),
        ("templates-inlined/basic/invoice/content.html", "pub-postmark-invoice"),
        ("templates-inlined/basic/welcome/content.html", "pub-postmark-welcome"),
        ("templates-inlined/basic/comment-notification/content.html", "pub-postmark-comment"),
    ]),
    "mailchimp/email-blueprints": ("4d4daa85a8107baf128b88dd3baaf16137befb8e", [
        ("modular-template-patterns/modular-template-patterns.html", "pub-mailchimp-modular"),
        ("templates/transactional_tabular.html", "pub-mailchimp-transactional"),
        ("templates/fancy-2-1-3-leftsidebar.html", "pub-mailchimp-fancy"),
    ]),
    "leemunroe/responsive-html-email-template": ("60b5b6ddf9600e4b7d7e1ef60e5a3a8f1e56e186", [
        ("email-inlined.html", "pub-leemunroe-inlined"),
    ]),
}


def png(w, h):
    """A small RGB gradient PNG, no dependencies."""
    rows = b"".join(b"\x00" + bytes(v for x in range(w) for v in (x * 255 // w, y * 255 // h, 160)) for y in range(h))
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


def html_part(path):
    with open(path, "rb") as f:
        msg = email.message_from_binary_file(f, policy=email.policy.default)
    part = msg.get_body(preferencelist=("html",))
    return part.get_content() if part is not None else None


def main():
    repo, out = sys.argv[1], sys.argv[2]
    cache = sys.argv[3] if len(sys.argv) > 3 else os.path.join(out, "..", "corpus-cache")
    os.makedirs(out, exist_ok=True)
    os.makedirs(cache, exist_ok=True)
    def write(name, text):
        with open(os.path.join(out, name + ".html"), "w", encoding="utf-8") as f:
            f.write(text)

    cc = os.path.join(repo, "src", "fixtures", "copycode")
    for n in sorted(os.listdir(cc)):
        if n.endswith(".html"):
            with open(os.path.join(cc, n), encoding="utf-8") as f:
                write("repo-copycode-" + n[:-5], f.read())
    ml = os.path.join(repo, "src", "fixtures", "mail")
    for n in sorted(os.listdir(ml)):
        if n.endswith(".eml"):
            h = html_part(os.path.join(ml, n))
            if h:
                write("repo-eml-" + n[:-4], h)

    for repo_name, (sha, files) in PUBLIC.items():
        d = os.path.join(cache, repo_name.replace("/", "__"))
        if not os.path.isdir(os.path.join(d, ".git")):
            subprocess.run(["git", "init", "-q", d], check=True)
            subprocess.run(["git", "-C", d, "fetch", "-q", "--depth", "1", f"https://github.com/{repo_name}.git", sha], check=True)
            subprocess.run(["git", "-C", d, "checkout", "-q", "FETCH_HEAD"], check=True)
        for path, name in files:
            with open(os.path.join(d, path), encoding="utf-8", errors="replace") as f:
                write(name, f.read())

    uri = "data:image/png;base64," + base64.b64encode(png(480, 160)).decode()
    write("made-inline-picture", f"""<div style="font-family:Arial,sans-serif;color:#222">
<p>Hi,</p><p>Here is the chart from this morning, pasted inline:</p>
<p><img src="{uri}" width="480" height="160" alt="chart"></p>
<p>And a picture that would load from the web, blocked by default:</p>
<p><img src="https://example.com/pixel.png" width="300" height="80" alt="remote"></p>
<table style="border-collapse:collapse" border="1" cellpadding="6"><tr><th>Week</th><th>Count</th></tr>
<tr><td>49</td><td>1,204</td></tr><tr><td>50</td><td>1,377</td></tr></table>
<p>Thanks</p></div>""")
    lines = "\n".join(f"{i:04d}  The quick brown fox jumps over the lazy dog; &lt;tags&gt; stay text. ÇĞİÖŞÜ çğıöşü" for i in range(400))
    write("made-plain-long", f"<pre>{lines}</pre>")
    print(len(os.listdir(out)), "mails in", out)


main()

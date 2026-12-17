"""switch_speed: switching between messages opened before, measured on the composed window (c18-switch-speed).

Three realistic HTML messages (an image-heavy marketing mail, an order confirmation with product
pictures, a newsletter), their pictures inline as `data:` URIs as the reader gets `cid:` parts,
are opened once each and then switched between again and again (three rows of the demo's
Inbox, `--rows`, `reader-pref body-from` before each). Every frame DWM composes for the window is recorded
(Windows Graphics Capture: the page is in it, as a WebView2 layer or the Servo layer). Per switch,
the reader's header strip (above the page) and its page slot are each classed in every frame:

  header: old | new | other
  body:   old | new | blank (the page's ground only) | partial (neither: images coming in,
          a half-laid-out page)

and the report gives per switch the time from the click to the first frame of the whole new
message (header and body), the time the body was blank or partial, and the frames where the
header and the body belong to different messages (`mixed`: new header over the old, a blank or a
partial body; or the old header over the new body).

  python tools/flicker/switch_speed.py EXE OUT [--engine webview|servo] [--rounds 4]
  python tools/flicker/switch_speed.py --measure OUT/<engine>/switch

Servo needs MDMAIL_SERVO_LIBRARY (its engine library) and an exe built with `servo-reader`.
Needs Python 3.11+, numpy, opencv-python, Pillow, websockets, windows-capture.
"""
import argparse, base64, csv, io, json, os, random, sys, time
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))


def photo(w, h, seed, q=84):
    """A photo-like JPEG (gradients and noise, so it compresses as a photo does), as a data URI."""
    rnd = np.random.default_rng(seed)
    y, x = np.mgrid[0:h, 0:w].astype(np.float32)
    c = rnd.uniform(40, 215, size=3)
    img = np.stack([c[i] + 40 * np.sin(x / (17 + 7 * i) + seed) + 35 * np.cos(y / (23 + 5 * i)) for i in range(3)], -1)
    img += rnd.normal(0, 18, size=img.shape)
    im = Image.fromarray(np.clip(img, 0, 255).astype(np.uint8))
    d = ImageDraw.Draw(im)
    for _ in range(6):
        x0, y0 = int(rnd.uniform(0, w * 0.8)), int(rnd.uniform(0, h * 0.8))
        d.ellipse([x0, y0, x0 + w // 5, y0 + h // 5], fill=tuple(int(v) for v in rnd.uniform(0, 255, 3)))
    b = io.BytesIO()
    im.save(b, "JPEG", quality=q)
    return "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()


def icon(w, h, seed):
    """A small flat PNG (a logo, a social icon)."""
    rnd = random.Random(seed)
    im = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle([0, 0, w - 1, h - 1], radius=min(w, h) // 4, fill=(rnd.randrange(256), rnd.randrange(256), rnd.randrange(256), 255))
    d.text((w // 4, h // 4), "md", fill=(255, 255, 255, 255))
    b = io.BytesIO()
    im.save(b, "PNG")
    return "data:image/png;base64," + base64.b64encode(b.getvalue()).decode()


def wrap(subject, sender, email, inner, bg="#ffffff"):
    html = f"<html><head><style>body{{margin:0;background:{bg}}}td{{font:14px/1.45 Arial,sans-serif;color:#222}}</style></head><body>{inner}</body></html>"
    return {"subject": subject, "from": [{"name": sender, "email": email}], "to": [{"name": "Robin", "email": "robin@example.com"}],
            "htmlBody": [{"partId": "1", "type": "text/html"}], "textBody": [{"partId": "1", "type": "text/html"}],
            "bodyValues": {"1": {"value": html}}, "attachments": []}


def marketing():
    """An image-heavy marketing mail (the owner's illy): a hero, a grid of product photos, icons."""
    rows = []
    rows.append(f"<tr><td align=center style='background:#1b1b1b;padding:18px'><img src='{icon(160, 48, 1)}' width=160 height=48 alt='logo'></td></tr>")
    rows.append(f"<tr><td><img src='{photo(1200, 720, 2)}' width=600 style='display:block;width:600px;height:auto' alt='hero'></td></tr>")
    rows.append("<tr><td style='padding:24px 30px;font:bold 26px Georgia,serif;text-align:center;color:#a0120f'>The winter blend is here</td></tr>")
    for r in range(3):
        cells = "".join(f"<td width=300 align=center style='padding:10px'><img src='{photo(560, 560, 10 + r * 2 + c)}' width=280 height=280 style='display:block' alt='product'>"
                        f"<p style='margin:8px 0 0;font:bold 15px Arial'>Blend {r * 2 + c + 1}</p><p style='margin:4px 0 12px'>Rich, round, roasted slow.</p>"
                        f"<a href='https://shop.example/p{r}{c}' style='background:#a0120f;color:#fff;padding:8px 18px;text-decoration:none;font:bold 13px Arial'>Shop now</a></td>" for c in range(2))
        rows.append(f"<tr><td><table width=600 cellpadding=0 cellspacing=0><tr>{cells}</tr></table></td></tr>")
    rows.append(f"<tr><td><img src='{photo(1200, 500, 30)}' width=600 style='display:block;width:600px;height:auto' alt='banner'></td></tr>")
    icons = "".join(f"<img src='{icon(32, 32, 40 + i)}' width=32 height=32 style='margin:0 6px' alt='icon'>" for i in range(6))
    rows.append(f"<tr><td align=center style='padding:20px;background:#f4f1ec'>{icons}<p style='font:12px Arial;color:#666'>You get this mail because you signed up. Unsubscribe any time.</p></td></tr>")
    inner = f"<table align=center width=600 cellpadding=0 cellspacing=0 style='margin:0 auto'>{''.join(rows)}</table>"
    return wrap("Winter blend: 20% off this week", "illy caffè", "news@illy.example", inner, "#f4f1ec")


def order():
    """An order confirmation (the owner's Amazon mail): a logo, product thumbnails, tables of text."""
    items = "".join(f"<tr><td width=110 style='padding:10px'><img src='{photo(200, 200, 60 + i, 80)}' width=100 height=100 alt='item'></td>"
                    f"<td style='padding:10px'><b>Item {i + 1}: a useful thing, size {i + 3}</b><br>Sold by Example Seller<br>Qty: 1</td>"
                    f"<td align=right style='padding:10px'><b>€{19 + i * 7}.99</b></td></tr>" for i in range(7))
    rows = [f"<tr><td style='padding:16px;border-bottom:3px solid #ff9900'><img src='{icon(120, 36, 50)}' width=120 height=36 alt='logo'></td></tr>",
            "<tr><td style='padding:16px'><h2 style='margin:0 0 8px;font:bold 22px Arial'>Thanks for your order, Robin</h2>"
            "<p>We'll let you know when your items have shipped. Your order number is 302-1234567-7654321.</p></td></tr>",
            f"<tr><td><table width=100% cellpadding=0 cellspacing=0>{items}</table></td></tr>",
            "<tr><td style='padding:16px;background:#f3f3f3'>" + "".join(f"<p style='margin:0 0 6px'>Line {i + 1} of the summary: delivery, payment, address and the rest of what such a mail says.</p>" for i in range(8)) + "</td></tr>"]
    inner = f"<table align=center width=640 cellpadding=0 cellspacing=0 style='margin:0 auto'>{''.join(rows)}</table>"
    return wrap("Your order of 7 items", "Shop.example", "auto-confirm@shop.example", inner)


def newsletter():
    """A newsletter: mostly text, two pictures."""
    paras = "".join(f"<p style='margin:0 0 14px;font:16px/1.6 Georgia,serif;color:#222'>Paragraph {i + 1}. " + "The week in short: what happened, what it means and what comes next. " * 4 + "</p>" for i in range(9))
    inner = (f"<div style='max-width:640px;margin:0 auto;padding:24px'><h1 style='font:bold 30px Georgia,serif'>Weekly notes</h1>"
             f"<img src='{photo(1280, 600, 80)}' width=640 style='width:100%;height:auto'>{paras[:len(paras) // 2]}"
             f"<img src='{photo(1280, 500, 81)}' width=640 style='width:100%;height:auto'>{paras[len(paras) // 2:]}</div>")
    return wrap("Weekly notes: the week in short", "The Weekly", "notes@weekly.example", inner)


def record(a):
    import flicker
    out = Path(a.out) / a.engine
    out.mkdir(parents=True, exist_ok=True)
    bodies = out / "bodies"
    bodies.mkdir(exist_ok=True)
    for k, m in enumerate((marketing(), order(), newsletter())):
        (bodies / f"m{k}.json").write_text(json.dumps(m))
    if a.engine == "servo" and not os.environ.get("MDMAIL_SERVO_LIBRARY"):
        raise SystemExit("switch_speed: --engine servo needs MDMAIL_SERVO_LIBRARY")
    # the engine is chosen once a run (`MDMAIL_WEBVIEW`, over the setting)
    os.environ["MDMAIL_WEBVIEW"] = "servo" if a.engine == "servo" else "system"
    r = flicker.Run(a.exe, out, flicker.mockshot.free_port(a.port), a.cdp, "mockups-html", a.theme)
    steps = []
    try:
        if a.threading_off:
            r.s("settings open")
            r.s("settings tab reading")
            print("  threading:", r.s("settings set disableThreading on"))
            r.s("settings close")
            time.sleep(0.5)

        rows = tuple(int(x) for x in a.rows.split(','))
        # each row its own message (`body-for`): a page kept or made ahead for one is its own. An
        # older build without it gets the body before each open (`body-from`), the same mails
        per_row = True
        for i, row in enumerate(rows):
            r.s(f"select {row}")
            time.sleep(0.3)
            mid = r.j("reader")["id"]
            per_row = r.s(f"reader-pref body-for {mid} {bodies / f'm{i}.json'}").startswith("ok") and per_row
        print("  bodies:", "body-for" if per_row else "body-from before each open")

        def show(k):
            if not per_row:
                r.s(f"reader-pref body-from {bodies / f'm{k}.json'}")
        # opened once each before the recording: their bodies are cached
        for i, row in enumerate(rows):
            show(i)
            r.s(f"select {row}")
            time.sleep(2.5 if a.engine == "servo" else 1.5)
        probe = r.j("reader")
        slot = (probe.get("web") or {}).get("slot") or probe.get("slot")
        web = probe.get("web") or {}
        print("  probe: slot", web.get("slot"), "layers", json.dumps((web.get("layers") or {}).get("mode")), "servo", json.dumps((web.get("layers") or {}).get("servo")))

        def go(i, how):
            show(i)
            r.s(f"rec mark step {rows[i]} {how}")
            r.s(f"select {rows[i]}")
            time.sleep(a.wait)
            pr = r.j("reader")
            steps.append({"row": rows[i], "how": how, "slot": (pr.get("web") or {}).get("slot") or pr.get("slot"), "subject": pr.get("subject")})

        def run():
            time.sleep(0.4)
            for rnd in range(a.rounds):
                for i in (0, 1, 2):
                    go(i, "cycle")
            for rnd in range(a.rounds // 2):
                for i in (1, 0):
                    go(i, "back")
            time.sleep(0.5)
        r.record("switch", run)
        meta = json.loads((out / "switch" / "meta.json").read_text())
        meta.update({"slot": slot, "steps": steps, "engine": a.engine, "probe": probe.get("web")})
        (out / "switch" / "meta.json").write_text(json.dumps(meta, indent=1))
    finally:
        r.close()
    measure(out / "switch")


def load(p):
    return np.asarray(Image.open(p).convert("RGB"), dtype=np.int16)


def measure(d):
    d = Path(d)
    meta = json.loads((d / "meta.json").read_text())
    qpf = meta["qpf"]
    wgc = [dict(r) for r in csv.DictReader(open(d / "wgc" / "wgc.csv"))]
    ev = [dict(r) for r in csv.DictReader(open(d / "app" / "events.csv"))]
    marks = [(int(e["qpc"]), e["what"][len("cmd rec mark "):]) for e in ev if e["what"].startswith("cmd rec mark step")]
    sel = [int(e["qpc"]) for e in ev if e["what"].startswith("cmd select")]
    stages = [(int(e["qpc"]), e["what"]) for e in ev if e["what"].startswith("switch ")]
    ms = lambda q0, q1: (q1 - q0) * 1000 / qpf
    first = load(d / "wgc" / f"w{int(wgc[0]['idx']):05d}.png")
    H, W = first.shape[:2]
    lw = int(os.environ.get("FLICKER_SIZE", "1280 800").split()[0])
    s = W / lw
    ox = (W - round(lw * s)) // 2

    def boxes(slot):
        x, y, w, h = slot
        body = (int(x * s) + ox + 2, int(y * s) + 2, int((x + w) * s) + ox - 14, min(H, int((y + h) * s)) - 2)
        # the header strip: the subject and sender lines above the page
        head = (int(x * s) + ox + 2, max(0, int((y - 120) * s)), int((x + w) * s) + ox - 14, int(y * s) - 4)
        return head, body
    steps = meta.get("steps") or []
    rows = []
    lines = ["| # | switch | whole new ms | body blank ms | body partial ms | mixed frames | frames (header/body) |", "|---|---|---|---|---|---|---|"]
    refs = {}
    crop_of = lambda k, b: load(d / "wgc" / f"w{int(wgc[k]['idx']):05d}.png")[b[1]:b[3], b[0]:b[2]]
    dist = lambda a, b: np.abs(a - b).max(axis=-1)
    for i, (q, what) in enumerate(marks):
        q_click = next((c for c in sel if c >= q), q)
        q_end = marks[i + 1][0] if i + 1 < len(marks) else int(wgc[-1]["qpc"]) + 1
        idx = [k for k, f in enumerate(wgc) if q_click <= int(f["qpc"]) < q_end]
        before = [k for k, f in enumerate(wgc) if int(f["qpc"]) < q_click]
        if not idx or not before:
            lines.append(f"| {i} | {what} | (no frames) | | | | |")
            continue
        slot = steps[i]["slot"] if i < len(steps) and steps[i].get("slot") else meta["slot"]
        # both messages are looked at in the new message's boxes (the strip above its page and the
        # page): the old one as it stood before the click, the new one as it settled the first
        # time this run showed it (not this switch's own last frame)
        hb, bb = boxes(slot)
        row = steps[i]["row"] if i < len(steps) else what
        old_h, old_b = crop_of(before[-1], hb), crop_of(before[-1], bb)
        if row not in refs or refs[row][0].shape != crop_of(idx[-1], hb).shape or refs[row][1].shape != crop_of(idx[-1], bb).shape:
            refs[row] = (crop_of(idx[-1], hb), crop_of(idx[-1], bb))
        new_h, new_b = refs[row]
        # the ground: the colour most common in the new body's settled frame's edges
        edge = np.concatenate([new_b[:, :8].reshape(-1, 3), new_b[:, -8:].reshape(-1, 3)])
        vals, counts = np.unique(edge, axis=0, return_counts=True)
        ground = vals[counts.argmax()]
        kinds = []
        for k in idx:
            t = ms(q_click, int(wgc[k]["qpc"]))
            fh, fb = crop_of(k, hb), crop_of(k, bb)
            dh_new, dh_old = (dist(fh, new_h) > 24).mean(), (dist(fh, old_h) > 24).mean()
            hk = "new" if dh_new < 0.01 else "old" if dh_old < 0.01 else "x"
            db_new, db_old = (dist(fb, new_b) > 24).mean(), (dist(fb, old_b) > 24).mean()
            ink = (dist(fb, ground) > 24).mean()
            if db_new < 0.01:
                bk = "new"
            elif db_old < 0.01:
                bk = "old"
            elif ink < 0.01:
                bk = "blank"
            else:
                bk = "partial"
            kinds.append((t, hk, bk))

        def span(pred):
            tot = 0.0
            for j, kd in enumerate(kinds):
                if pred(kd):
                    t1 = kinds[j + 1][0] if j + 1 < len(kinds) else kd[0]
                    tot += t1 - kd[0]
            return tot
        done = next((t for t, hk, bk in kinds if hk == "new" and bk == "new"), None)
        # a frame is mixed when its header and its page are not of one message, shown whole
        # (a header neither old nor new, `x`: a hover or a tooltip over it, is not counted as either)
        mixed = sum(1 for t, hk, bk in kinds if hk != "x" and (hk, bk) not in (("old", "old"), ("new", "new")))
        unclassified = sum(1 for t, hk, bk in kinds if hk == "x")
        # the two ways header and page can disagree, counted apart: the new header over the old
        # page (or none of it yet) breaks the requirement; the old header over the new page is the
        # disclosed interim limit with WebView2
        # (a partial page under either header is counted with the partial frames)
        ahead = sum(1 for t, hk, bk in kinds if hk == "new" and bk in ("old", "blank"))
        behind = sum(1 for t, hk, bk in kinds if hk == "old" and bk == "new")
        blank = span(lambda kd: kd[2] == "blank")
        partial = span(lambda kd: kd[2] == "partial")
        st = [(round(ms(q_click, qq)), w[len("switch "):]) for qq, w in stages if q_click <= qq < q_end]
        rows.append({"switch": what, "whole_new": done, "blank": blank, "partial": partial, "mixed": mixed, "header_ahead": ahead, "header_behind": behind, "unclassified": unclassified,
                     "kinds": [(round(t), hk, bk) for t, hk, bk in kinds[:40]], "stages": st})
        f2 = lambda v: "-" if v is None else f"{v:.0f}"
        seq = " ".join(f"{hk[0]}{bk[0]}" for _, hk, bk in kinds[:24])
        lines.append(f"| {i} | {what} | {f2(done)} | {blank:.0f} | {partial:.0f} | {mixed} | {seq} |")
    v = sorted(r["whole_new"] for r in rows if r["whole_new"] is not None)
    med = v[len(v) // 2] if v else None
    worst = v[-1] if v else None
    summ = [f"engine {meta.get('engine')}: {len(rows)} switches, whole new message median {med if med is None else round(med)} ms, worst {worst if worst is None else round(worst)} ms; "
            f"switches with a blank body {sum(1 for r in rows if r['blank'] > 0)}, with a partial body {sum(1 for r in rows if r['partial'] > 0)}, "
            f"mixed frames {sum(r['mixed'] for r in rows)} in {sum(1 for r in rows if r['mixed'])} switches; "
            f"new header over the old or a blank page {sum(r['header_ahead'] for r in rows)} frames in {sum(1 for r in rows if r['header_ahead'])} switches, "
            f"old header over the new page {sum(r['header_behind'] for r in rows)} frames in {sum(1 for r in rows if r['header_behind'])} switches; "
            f"headers unclassified {sum(r['unclassified'] for r in rows)} frames"]
    stage_lines = ["", "Stages (ms after the click, from the app's `switch` events):"] + [f"- {r['switch']}: " + ", ".join(f"{w} {t}" for t, w in r["stages"]) for r in rows]
    report = "\n".join([f"# switch-speed ({d})", ""] + summ + ["", "Frame letters: header then page (o old, n new; page also b blank, p partial; header x neither).", ""] + lines + stage_lines)
    (d / "report.md").write_text(report, encoding="utf-8")
    (d / "measure.json").write_text(json.dumps(rows, indent=1))
    print(report)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("exe", nargs="?")
    ap.add_argument("out", nargs="?")
    ap.add_argument("--engine", choices=("webview", "servo"), default="webview")
    ap.add_argument("--theme", default="light")
    ap.add_argument("--rounds", type=int, default=4)
    ap.add_argument("--wait", type=float, default=1.2)
    ap.add_argument("--threading-off", action="store_true")
    ap.add_argument("--rows", default="2,3,4", help="the Inbox rows switched between (single messages in the demo)")
    ap.add_argument("--port", type=int, default=8996)
    ap.add_argument("--cdp", type=int, default=9346)
    ap.add_argument("--measure")
    a = ap.parse_args()
    if a.measure:
        measure(a.measure)
    else:
        record(a)


if __name__ == "__main__":
    main()

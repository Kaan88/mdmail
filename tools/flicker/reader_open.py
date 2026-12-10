"""reader_open: what opening a message looks like, measured on the composed window (fix/reader-open-flash).

Clicks through messages in mdmail's demo (MDMAIL_DEMO=mockups-html, automation, a background
window, a throwaway profile under OUT), each one a distinct HTML message (`reader-pref body-from`),
the first visit of each after `--latency` ms (`MDMAIL_DEMO_LATENCY_MS`, as a server's answer), and
records every frame DWM composes for the window (Windows Graphics Capture: the WebView2 page is in
it, as a layer or a windowed child). Per open, in the reader's page slot, each composed frame is one of:

  old    the message before, as it stood
  blank  the page background only
  skel   the skeleton (faint bars on the background, nothing of either message)
  ghost  the message before showing where the new one is blank (a fade over the old message)
  fade   the new message coming in
  new    the new message, settled

and the report gives, per open: the time from the click to the first frame of the new message
(first paint) and to the settled one, the time the skeleton showed, and the strongest ghost
(1.0: the old message fully there; 0: none).

  python tools/flicker/reader_open.py EXE OUT [--latency 200] [--theme light] [--rounds 1]
  python tools/flicker/reader_open.py --measure OUT/<theme>/reader-open

Needs Python 3.11+, numpy, opencv-python, Pillow, websockets, windows-capture.
"""
import argparse, csv, json, os, sys, time
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

COLOURS = ["#c0392b", "#1f6feb", "#2e8b57", "#8e44ad", "#d35400", "#16a085", "#2c3e50", "#b03a8c"]


def message_json(k):
    """A newsletter-like HTML message: a big coloured banner, a heading and paragraphs."""
    c = COLOURS[k % len(COLOURS)]
    # each message's banner sits at another height, so one message's ink lands on the other's blank
    top = 20 + (k % 4) * 90
    paras = "".join(f"<p style='margin:0 0 14px;font:15px/1.5 Segoe UI,sans-serif;color:#222'>Paragraph {i + 1} of message {k}: "
                    f"{'lorem ipsum dolor sit amet ' * 6}</p>" for i in range(5))
    html = (f"<html><body style='margin:0;background:#ffffff'><div style='height:{top}px'></div>"
            f"<div style='margin:0 auto;width:560px;height:220px;background:{c};color:#fff;font:bold 34px Segoe UI,sans-serif;"
            f"display:flex;align-items:center;justify-content:center'>MESSAGE {k}</div>"
            f"<div style='width:560px;margin:18px auto'>{paras}</div></body></html>")
    return {"subject": f"Test message {k}", "from": [{"name": f"Sender {k}", "email": f"s{k}@example.org"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}],
            "htmlBody": [{"partId": "1", "type": "text/html"}], "textBody": [{"partId": "1", "type": "text/html"}],
            "bodyValues": {"1": {"value": html}}, "attachments": []}


def record(a):
    import flicker
    os.environ["MDMAIL_DEMO_LATENCY_MS"] = str(a.latency)
    out = Path(a.out) / a.theme
    out.mkdir(parents=True, exist_ok=True)
    bodies = out / "bodies"
    bodies.mkdir(exist_ok=True)
    for k in range(8):
        (bodies / f"m{k}.json").write_text(json.dumps(message_json(k)))
    r = flicker.Run(a.exe, out, flicker.mockshot.free_port(a.port), a.cdp, "mockups-html", a.theme)
    steps = []
    try:
        # rows 1..7 of the Inbox; row k shows body m(k)
        def show(k):
            r.s(f"reader-pref body-from {bodies / f'm{k % 8}.json'}")
        if a.windowed:
            print("  layers give-up:", r.s("layers give-up"))
        show(0)
        r.s("select 0")
        time.sleep(1.5 + a.latency / 1000)
        probe = r.j("reader")
        slot = (probe.get("web") or {}).get("slot") or probe.get("slot")

        def go(k, how, wait):
            show(k)
            r.s(f"rec mark step {k} {how}")
            r.s(f"select {k}")
            time.sleep(wait)
            # where the page lay once it settled (the header above it differs between messages)
            pr = r.j("reader")
            steps.append({"row": k, "how": how, "slot": (pr.get("web") or {}).get("slot") or pr.get("slot")})

        def run():
            time.sleep(0.4)
            # jumps to rows no prefetch reached yet: the body comes after the latency
            for k in (9, 4, 7):
                go(k, "cold", 1.0 + a.latency / 1000)
            for rnd in range(a.rounds):
                for k in range(1, 8):
                    go(k, "next" if rnd == 0 else "again", 1.0 + a.latency / 1000)
                for k in range(6, -1, -1):
                    go(k, "again", 0.9)
            # quick click-through, as the arrow keys go (prefetched neighbours)
            for q in range(a.quick):
                for k in (range(1, 8) if q % 2 == 0 else range(6, -1, -1)):
                    go(k, "quick", 0.45)
            time.sleep(0.6)
        r.record("reader-open", run)
        meta = json.loads((out / "reader-open" / "meta.json").read_text())
        meta.update({"slot": slot, "steps": steps, "latency": a.latency, "probe": probe.get("web")})
        (out / "reader-open" / "meta.json").write_text(json.dumps(meta, indent=1))
    finally:
        r.close()
    measure(out / "reader-open")


def load(p):
    return np.asarray(Image.open(p).convert("RGB"), dtype=np.int16)


def measure(d):
    d = Path(d)
    meta = json.loads((d / "meta.json").read_text())
    qpf = meta["qpf"]
    wgc = [dict(r) for r in csv.DictReader(open(d / "wgc" / "wgc.csv"))]
    ev = [dict(r) for r in csv.DictReader(open(d / "app" / "events.csv"))]
    marks = [(int(e["qpc"]), e["what"][len("cmd rec mark "):]) for e in ev if e["what"].startswith("cmd rec mark step")]
    # the click itself: the `select` command after each mark
    sel = [int(e["qpc"]) for e in ev if e["what"].startswith("cmd select")]
    ms = lambda q0, q1: (q1 - q0) * 1000 / qpf
    first = load(d / "wgc" / f"w{int(wgc[0]['idx']):05d}.png")
    H, W = first.shape[:2]
    # the window's logical width is FLICKER_SIZE (default 1280): device px per logical px
    lw = int(os.environ.get("FLICKER_SIZE", "1280 800").split()[0])
    s = W / lw
    # the capture can carry a border: centre the client in it
    ox = (W - round(lw * s)) // 2

    def box_of(slot):
        x, y, w, h = slot
        return (int(x * s) + ox + 2, int(y * s) + 2, int((x + w) * s) + ox - 14, min(H, int((y + h) * s)) - 2)
    steps = meta.get("steps") or []
    box = box_of(meta["slot"])
    rows = []
    out_lines = ["| # | open | half in ms | settled ms | skeleton ms | blank ms | old shown ms | ghost (max) | frames |", "|---|---|---|---|---|---|---|---|---|"]
    tot = {"ghost_steps": 0}
    for i, (q, what) in enumerate(marks):
        q_click = next((c for c in sel if c >= q), q)
        q_end = marks[i + 1][0] if i + 1 < len(marks) else int(wgc[-1]["qpc"]) + 1
        idx = [k for k, f in enumerate(wgc) if q_click <= int(f["qpc"]) < q_end]
        before = [k for k, f in enumerate(wgc) if int(f["qpc"]) < q_click]
        if not idx or not before:
            out_lines.append(f"| {i} | {what} | (no frames) | | | | | | |")
            continue
        st_slot = steps[i]["slot"] if i < len(steps) and steps[i].get("slot") else meta["slot"]
        bx0, by0, bx1, by1 = box_of(st_slot)
        crop = lambda k: load(d / "wgc" / f"w{int(wgc[k]['idx']):05d}.png")[by0:by1, bx0:bx1]
        old = crop(before[-1])
        new = crop(idx[-1])
        dist = lambda a, b: np.abs(a - b).max(axis=-1)
        # the page's background: the colour most common where the two messages agree (their
        # banners and lines sit at different heights, so what they share is the ground)
        agree = dist(old, new) < 6
        flat = new[agree] if agree.sum() > 1000 else new.reshape(-1, 3)
        vals, counts = np.unique(flat.reshape(-1, 3), axis=0, return_counts=True)
        bg = vals[counts.argmax()]
        old_ink = dist(old, bg) > 60
        new_ink = dist(new, bg) > 60
        only_old = old_ink & (dist(new, bg) < 10)
        n_new = max(1, new_ink.sum())
        kinds = []
        for k in idx:
            f = crop(k)
            t = ms(q_click, int(wgc[k]["qpc"]))
            prog = float(np.clip(1 - dist(f, new)[new_ink] / np.maximum(1, dist(new, bg)[new_ink]), 0, 1).mean()) if new_ink.any() else 1.0
            ghost = float(np.clip(dist(f, bg)[only_old] / np.maximum(1, dist(old, bg)[only_old]), 0, 1).mean()) if only_old.sum() > 200 else 0.0
            same_old = (dist(f, old) > 24).mean() < 0.03
            if same_old and not (dist(old, new) > 24).mean() < 0.01:
                kind = "old"
            elif prog > 0.97 and ghost < 0.05:
                kind = "new"
            elif ghost > 0.25 and prog < 0.3 and all(kd == "old" for _, kd, _, _ in kinds):
                # the message before, still alone, before anything of the click showed (a windowed
                # page re-laid out with or without its scrollbar): latency, not a blend
                kind = "old"
            elif ghost > 0.25:
                kind = "ghost"
            elif prog > 0.12:
                kind = "fade"
            else:
                # the skeleton's bars are faint: a few per cent of the slot a little off the ground
                g = dist(f, bg)
                kind = "skel" if ((g > 5) & (g < 60)).mean() > 0.02 else "blank"
            kinds.append((t, kind, ghost, prog))
        def span(kind):
            tot_ms = 0.0
            for j, (t, kd, _, _) in enumerate(kinds):
                if kd == kind:
                    t1 = kinds[j + 1][0] if j + 1 < len(kinds) else t
                    tot_ms += t1 - t
            return tot_ms
        # first paint: the new message half way in (a fade's middle; a swap's first frame)
        fp = next((t for t, kd, _, p in kinds if kd != "old" and p >= 0.5), None)
        st = next((t for t, kd, _, _ in kinds if kd == "new"), None)
        gmax = max((g for t, kd, g, _ in kinds if kd != "old"), default=0.0)
        if gmax > 0.25:
            tot["ghost_steps"] += 1
        rows.append({"open": what, "first_paint": fp, "settled": st, "skel": span("skel"), "blank": span("blank"), "old": span("old"), "ghost": gmax,
                     "kinds": [(round(t), kd, round(g, 2), round(p, 2)) for t, kd, g, p in kinds]})
        f2 = lambda v: "-" if v is None else f"{v:.0f}"
        out_lines.append(f"| {i} | {what} | {f2(fp)} | {f2(st)} | {span('skel'):.0f} | {span('blank'):.0f} | {span('old'):.0f} | {gmax:.2f} | {' '.join(kd[0] for _, kd, _, _ in kinds)} |")
    def med(key, how):
        v = sorted(r[key] for r in rows if r[key] is not None and how in r["open"])
        return v[len(v) // 2] if v else None
    summ = []
    for how in ("cold", "next", "again", "quick"):
        fp, sk = med("first_paint", how), med("skel", how)
        n = sum(1 for r in rows if how in r["open"])
        if n:
            gh = sum(1 for r in rows if how in r["open"] and r["ghost"] > 0.25)
            sks = sum(1 for r in rows if how in r["open"] and r["skel"] > 0)
            summ.append(f"{how}: {n} opens, half-in median {fp:.0f} ms, skeleton shown in {sks}, ghost frames in {gh}" if fp is not None else f"{how}: {n} opens")
    report = "\n".join([f"# reader-open ({d})", "", f"latency {meta.get('latency')} ms, slot {meta['slot']}, crop {box}", ""] + summ + [""] + out_lines)
    (d / "report.md").write_text(report)
    (d / "measure.json").write_text(json.dumps(rows, indent=1))
    print(report)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("exe", nargs="?")
    ap.add_argument("out", nargs="?")
    ap.add_argument("--latency", type=int, default=200)
    ap.add_argument("--theme", default="light")
    ap.add_argument("--rounds", type=int, default=1)
    ap.add_argument("--quick", type=int, default=1, help="passes of the quick click-through")
    ap.add_argument("--windowed", action="store_true", help="pages as windowed WebView2 children (`layers give-up`)")
    ap.add_argument("--port", type=int, default=8995)
    ap.add_argument("--cdp", type=int, default=9345)
    ap.add_argument("--measure")
    a = ap.parse_args()
    if a.measure:
        measure(a.measure)
    else:
        record(a)


if __name__ == "__main__":
    main()

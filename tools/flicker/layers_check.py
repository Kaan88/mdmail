"""layers_check: the web view seams (docs/webview-seams.md S1-S10) on Windows with the message
pages as composition layers (src/ui/webview/win_layer.rs).

Runs mdmail's demo (MDMAIL_DEMO=mockups-html, automation, a throwaway profile under OUT, a
background window that never takes the keyboard) and checks what can be checked from outside,
on the window as the system composes it (Windows Graphics Capture) and over CDP in the page:

  S1  a list row's menu, the page's own menu, the palette, a toast and a tooltip over an HTML
      message: the page stays live (`reader` probe: place Shown, no still, no cover capture) and
      the composed window shows each over the page (pictures);
  S2  under an open menu the page still gets the pointer beside the menu, and keeps animating;
  S3  the page painted magenta, the window resized in steps: in every composed frame the page's
      right edge is the slot's;
  S4  dark theme: the first HTML message after start, several in a row, a plain one: no composed
      frame with a light block in the reader's slot; a PDF preview (pictures);
  S6  a click in the page is the page's (the keyboard part needs a window in front: by hand);
  S7  the wheel over the page scrolls it;
  S10 the time from `open 2` to the page revealed, first (cold) and again (warm).
  and the host's lost-device path (`layers rebuild`) and the fallback in the middle of a session
  (`layers give-up`: the reader, a card and a Files preview back as windowed views).

Pictures go to OUT/img/*.png, the table to OUT/report.md.

  python tools/flicker/layers_check.py EXE OUT [--theme dark] [--port 8996] [--cdp 9346]

Needs Python 3.11+, numpy, opencv-python, Pillow, websockets, windows-capture.
"""
import argparse, json, os, sys, threading, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent / "mockshot"))
import flicker  # noqa: E402


class Check:
    def __init__(self, out):
        self.rows = []
        self.out = out

    def ok(self, sid, what, passed, detail=""):
        self.rows.append((sid, what, bool(passed), detail))
        print(f"  {'PASS' if passed else 'FAIL'} {sid} {what} {detail}", flush=True)

    def write(self):
        lines = ["| S | check | result | detail |", "|---|---|---|---|"]
        for sid, what, passed, detail in self.rows:
            lines.append(f"| {sid} | {what} | {'pass' if passed else 'FAIL'} | {detail} |")
        (self.out / "report.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
        return all(r[2] for r in self.rows)


class Latest:
    """Windows Graphics Capture of the window: the latest composed frame, and every frame while
    recording. A frame comes only when the composed picture changed, so the latest is kept."""

    def __init__(self, hwnd):
        from windows_capture import WindowsCapture
        self.lock = threading.Lock()
        self.buf = None
        self.rec = None
        cap = WindowsCapture(cursor_capture=False, draw_border=False, window_hwnd=hwnd, minimum_update_interval=1, dirty_region=False)

        @cap.event
        def on_frame_arrived(frame, control):
            b = frame.frame_buffer.copy()
            with self.lock:
                self.buf = b
                if self.rec is not None:
                    self.rec.append(b)

        @cap.event
        def on_closed():
            pass
        self.ctl = cap.start_free_threaded()

    def latest(self):
        with self.lock:
            return self.buf

    def start(self):
        with self.lock:
            self.rec = []

    def stop(self):
        with self.lock:
            r, self.rec = self.rec or [], None
        return r

    def close(self):
        try:
            self.ctl.stop()
        except Exception:
            pass


def save(run, name, img):
    import cv2
    if img is None:
        return
    (run.out / "img").mkdir(parents=True, exist_ok=True)
    cv2.imwrite(str(run.out / "img" / f"{name}.png"), img)


def grab(run, name, settle=0.35):
    """The window as composed now, saved as OUT/img/NAME.png; the BGRA array."""
    time.sleep(settle)
    img = run.cap.latest()
    save(run, name, img)
    return img


def grab_while(run, name, action, settle=0.4):
    """Every composed frame while `action()` runs (and `settle` after): the last saved as NAME.png."""
    run.cap.start()
    action()
    time.sleep(settle)
    imgs = run.cap.stop()
    save(run, name, imgs[-1] if imgs else run.cap.latest())
    return imgs


def reader(run):
    return run.j("reader")


def light_block(img, slot, scale, thresh=200, frac=0.25):
    """Whether the reader's slot (logical px) in a composed frame is mostly light: a white flash."""
    if img is None or slot is None:
        return False
    x, y, w, h = [int(round(v * scale)) for v in slot]
    crop = img[y:y + h, x:x + w, :3]
    if crop.size == 0:
        return False
    return (crop.min(axis=2) >= thresh).mean() >= frac


def frame_js(page, body):
    """`body` run in the message frame (`w` is its window); its value."""
    return page.js("(function(){var c=__bb.cur();if(!c)return null;var w=c.contentWindow;" + body + "})()")


def magenta_edges(img):
    """The magenta block (the page painted #ff00ff) in a composed frame: (x0, y0, x1, y1) or None."""
    import numpy as np
    if img is None:
        return None
    b, g, r = img[:, :, 0].astype(int), img[:, :, 1].astype(int), img[:, :, 2].astype(int)
    ys, xs = np.nonzero((r > 235) & (b > 235) & (g < 25))
    if len(xs) < 100:
        return None
    return int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1


def toolbar_right(img, y0=50, y1=76):
    """The right end of the reader toolbar's last icon (the window's own pixels): the rightmost
    light column in the toolbar's rows."""
    import numpy as np
    if img is None:
        return None
    band = img[y0:y1, :, :3].min(axis=2)
    cols = np.nonzero((band > 150).any(axis=0))[0]
    return int(cols.max()) + 1 if len(cols) else None


def menu_open(run):
    return run.s("menu-pick zzzz") != "no menu"


def wait_revealed(run, timeout=8.0):
    t0 = time.time()
    while time.time() - t0 < timeout:
        w = reader(run)["web"]
        if w.get("revealed") and w.get("revealed") == w.get("seq"):
            return time.time() - t0
        time.sleep(0.01)
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("exe")
    ap.add_argument("out")
    ap.add_argument("--theme", default="dark")
    ap.add_argument("--port", type=int, default=8996)
    ap.add_argument("--cdp", type=int, default=9346)
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    os.environ.setdefault("MDMAIL_WEBVIEW", "layers")
    ck = Check(out)
    run = flicker.Run(a.exe, out, a.port, a.cdp, "mockups-html", a.theme)
    run.wgc.close()
    run.cap = Latest(run.hwnd)
    time.sleep(0.5)
    page = None
    dark = a.theme == "dark"
    scale = 1.0
    try:
        # S10 cold: the first HTML message after start (the WebView2 made on first use)
        run.s("open 2")
        cold = wait_revealed(run)
        web = reader(run)["web"]
        lay = web.get("layers") or {}
        ck.ok("setup", "pages are layers", lay.get("mode") == "layers" and lay.get("reader_layered"), json.dumps(lay)[:300])
        kw = lay.get("keyboard_wait") or {}
        ck.ok("S6", "the page's keyboard window is found at its make (exactly one new window)", kw.get("new_windows") == 1, f"{kw}")
        ck.ok("S10", "cold open to revealed", cold is not None, f"{cold and round(cold * 1000)} ms")
        slot = web.get("slot")
        img = grab(run, "s4-first-message", settle=0.6)
        ck.ok("S4", "first HTML message: no light block in the slot", not (dark and light_block(img, slot, scale)), f"slot {slot}")
        page = run.page()

        # S1: a list row's menu over the live page
        caps0 = web["cover_captures"]
        run.s(f"rclick {slot[0] - 120} {slot[1] + 40}")
        time.sleep(0.6)
        r = reader(run)
        grab(run, "s1-row-menu-over-html")
        ck.ok("S1", "row menu over the page: page live (Shown, no still, no capture)",
              menu_open(run) and r["web"]["place"] == "Shown" and not r["web"]["still_shown"] and r["web"]["cover_captures"] == caps0,
              f"place {r['web']['place']} still {r['web']['still_shown']} captures {r['web']['cover_captures']}")
        # S2: the page under the menu keeps running and gets the pointer beside the menu
        frame_js(page, "w.__moves=0;w.__wheels=0;w.addEventListener('mousemove',function(){w.__moves++},true);w.addEventListener('wheel',function(){w.__wheels++},true);return 1")
        hx, hy = slot[0] + slot[2] - 40, slot[1] + slot[3] - 40
        run.s(f"hover {hx} {hy}")
        run.s(f"hover {hx - 10} {hy - 10}")
        time.sleep(0.3)
        moves = frame_js(page, "return w.__moves")
        ck.ok("S2", "page gets the pointer beside an open menu", (moves or 0) > 0 and menu_open(run), f"moves {moves}")
        frame_js(page, "w.__raf=0;(function t(){w.__raf++;w.requestAnimationFrame(t)})();return 1")
        time.sleep(0.5)
        frames = frame_js(page, "return w.__raf")
        ck.ok("S2", "page keeps animating under an open menu", (frames or 0) > 10, f"{frames} animation frames in 0.5 s")
        run.s("key escape")
        time.sleep(0.5)

        # S1: the page's own menu (a right-click in the page goes to the page, which asks for it)
        run.s(f"rclick {slot[0] + 60} {slot[1] + 30}")
        time.sleep(0.8)
        r = reader(run)
        grab(run, "s1-body-menu-over-html")
        ck.ok("S1", "right-click in the page opens the body menu over it", menu_open(run) and r["web"]["place"] == "Shown", f"place {r['web']['place']}")
        run.s("key escape")
        time.sleep(0.5)

        # S1: the palette, a toast, a tooltip
        run.s("palette"); time.sleep(0.6)
        grab(run, "s1-palette-over-html")
        r = reader(run)
        ck.ok("S1", "palette over the page: page live", r["web"]["place"] == "Shown" and not r["web"]["still_shown"], f"place {r['web']['place']}")
        run.s("palette"); time.sleep(0.5)
        run.s("toast Layers check: a toast over the page"); time.sleep(0.7)
        grab(run, "s1-toast-over-html")
        run.s("hover 26 146"); time.sleep(1.6)
        grab(run, "s1-tooltip")
        run.s("hover 700 400"); time.sleep(0.3)
        r = reader(run)
        ck.ok("S1", "no cover capture in the whole run", r["web"]["cover_captures"] == caps0, f"captures {r['web']['cover_captures']}")

        # the host's layers made again (as after a lost graphics device): the page attaches again
        import numpy as np
        before = grab(run, "rebuild-before", settle=0.4)
        said = run.s("layers rebuild")
        time.sleep(1.2)
        after = grab(run, "rebuild-after", settle=0.2)
        x, y, w, h = [int(v * scale) for v in slot]
        diff = None
        if before is not None and after is not None and before.shape == after.shape:
            diff = float(np.abs(before[y:y + h, x:x + w, :3].astype(int) - after[y:y + h, x:x + w, :3].astype(int)).mean())
        mode = reader(run)["web"]["layers"]["mode"]
        ck.ok("reset", "layers rebuilt: the page shows again in its slot", said == "ok" and diff is not None and diff < 2.0 and mode == "layers",
              f"rebuild {said}, mean difference in the slot {diff and round(diff, 2)}, mode {mode}")

        # S6: a press in the page is the page's (the pointer; the keyboard only in front)
        run.s(f"click {slot[0] + 40} {slot[1] + 40}")
        time.sleep(0.4)
        lay = reader(run)["web"]["layers"]
        ck.ok("S6", "a click in the page is the page's", lay.get("over") == "Reader" and lay.get("held") is None, f"over {lay.get('over')} held {lay.get('held')}")

        # S7: the wheel over the page (a short window: the page scrolls itself)
        run.s("resize 1280 560"); time.sleep(0.8)
        slot = reader(run)["web"]["slot"]
        top0 = frame_js(page, "return w.scrollY")
        run.s(f"wheel {slot[0] + 100} {slot[1] + 60} 0 -96")
        time.sleep(0.7)
        top1 = frame_js(page, "return w.scrollY")
        wheels = frame_js(page, "return w.__wheels")
        ck.ok("S7", "the wheel over the page scrolls it", (wheels or 0) > 0 and (top1 or 0) > (top0 or 0), f"wheel events {wheels}, scrollY {top0} -> {top1}")
        run.s("resize 1280 800"); time.sleep(0.8)

        # S3: the page painted magenta, the window resized in steps: in every composed frame the
        # page's right edge is the slot's (the window's width less the reader's margin)
        frame_js(page, "w.document.documentElement.style.background='#ff00ff';w.document.body.style.background='#ff00ff';return 1")
        time.sleep(0.4)
        r = reader(run)
        slot = r["web"]["slot"]
        width = r.get("size", [1280, 800])[0]
        margin = width - (slot[0] + slot[2])

        def resize_steps():
            for k in list(range(1, 25)) + list(range(24, -1, -1)):
                run.s(f"resize {1280 - 9 * k} {800 - 5 * k}")
                time.sleep(0.016)
        still = run.cap.latest()
        gap = (magenta_edges(still) or (0, 0, 0, 0))[2] - (toolbar_right(still) or 0)
        f0 = reader(run)["web"]["layers"].get("frames", {})
        imgs = grab_while(run, "s3-resize-magenta", resize_steps, settle=0.5)
        f1 = reader(run)["web"]["layers"].get("frames", {})
        host = f"host: {f1.get('committed', 0) - f0.get('committed', 0)} layer commits, {f1.get('whole', 0) - f0.get('whole', 0)} with the whole frame"
        over, short, seen = [], [], 0
        for i, im in enumerate(imgs):
            e, t = magenta_edges(im), toolbar_right(im)
            if e is None or t is None:
                continue
            seen += 1
            # the page against the window's own pixels of the same composed frame: past its
            # slot's edge is overdraw (the page over the window's margin); short of it, the slot's
            # ground shows (the page's own background colour on a real page, here not magenta)
            d = (e[2] - t) - gap
            if d > 1.5:
                over.append((i, e[2], t))
                if len(over) <= 2:
                    save(run, f"s3-over-{i}", im)
            elif d < -1.5:
                short.append(i)
                if len(short) <= 1:
                    save(run, f"s3-short-{i}", im)
        if dark:
            ck.ok("S3", "resize: the page never draws past its slot's edge (composed frames)", seen > 0 and not over,
                  f"{len(imgs)} frames ({seen} with the page), past the edge: {over[:6]}")
            ck.ok("S3", "resize: frames where the page's edge and the window's pixels are a step apart", True,
                  f"{len(short)} of {seen} (informational: the gap shows the page's ground, its own background on a real page); {host}")
        else:
            # the edge's reference is the toolbar's light icons on the dark theme's toolbar
            ck.ok("S3", "resize: edge check (dark theme only)", True, f"skipped in {a.theme}; {len(imgs)} frames pictured; {host}")
        frame_js(page, "w.document.documentElement.style.background='';w.document.body.style.background='';return 1")
        time.sleep(0.3)

        # S4: several HTML messages, a plain one, and back
        slot = reader(run)["web"]["slot"] or slot

        def walk():
            for n in (3, 4, 2, 0, 2, 5, 2):
                run.s(f"open {n}")
                time.sleep(0.4)
        imgs = grab_while(run, "s4-walk", walk, settle=0.6)
        bad = [i for i, im in enumerate(imgs) if light_block(im, slot, scale)] if dark else []
        ck.ok("S4", "messages in a row: no light frame in the slot", not bad, f"{len(imgs)} frames, light {bad[:8]}")
        page.close()
        page = None

        # S5: a conversation's pages (the open message's and the cards'), scrolled under the
        # sticky header: each page is cut to the reader's view (the probe's slots) and nothing
        # of it shows over the header (picture)
        # (flicker's case_card_bodymenu: row 8's conversation, its card -m104 has an HTML page)
        run.s("open 8")
        time.sleep(2.5)
        r = reader(run)
        if r.get("conv"):
            ids = [c["id"] for c in r["conv"]["cards"]]
            cid = next((i for i in ids if i.endswith("-m104")), None)
            if cid is not None:
                run.s(f"thread {ids.index(cid)}")
            time.sleep(2.0)
            r = reader(run)
            grab(run, "s5-conversation-top")
            pages0 = reader(run)["web"]["layers"]["pages"]
            vp = r["conv"]["viewport"]
            run.s(f"wheel {vp[0] + 200} {vp[1] + 200} 0 -300")
            time.sleep(1.0)
            r = reader(run)
            pages = r["web"]["layers"]["pages"]
            grab(run, "s5-conversation-scrolled")
            vp = r["conv"]["viewport"]
            outside = [p for p in pages if p["page"] != "Files" and (p["slot"][1] < vp[1] - 0.5 or p["slot"][1] + p["slot"][3] > vp[1] + vp[3] + 0.5)]
            ck.ok("S5", "conversation pages are cut to the reader's view", pages and not outside,
                  f"{len(pages0)} pages at the top, {len(pages)} after the scroll, outside the view {outside[:2]}; view {vp}")
        else:
            ck.ok("S5", "a conversation to check", False, "no conversation opened")

        # S10 warm: the same message again
        run.s("open 0"); time.sleep(0.8)
        run.s("open 2")
        warm = wait_revealed(run)
        ck.ok("S10", "warm open to revealed", warm is not None, f"{warm and round(warm * 1000)} ms (cold {cold and round(cold * 1000)} ms)")
        time.sleep(0.5)
        grab(run, "s1-reader-after")

        # S4: a file preview (Files: a PDF), and a menu over it
        run.s("files open"); time.sleep(1.5)
        names = run.s("files rows").split(" | ")
        pick = next((i for i, n in enumerate(names) if n.lower().endswith(".pdf")), None)
        if pick is not None:
            run.s(f"files select {pick}"); time.sleep(0.2)
            grab_while(run, "s4-files-pdf", lambda: (run.s("files activate"), time.sleep(2.5)), settle=0.3)
            st = run.s("files preview state")
            ck.ok("S4", "file preview (PDF) shown", "web" in st, st[:200])
            run.s("menu"); time.sleep(0.6)
            grab(run, "s1-menu-over-pdf")
            run.s("key escape"); time.sleep(0.4)
            run.s("files preview close"); time.sleep(0.5)
        # the fallback in the middle of a session (a layer failed, a screen reader started):
        # the layered pages go and come back windowed, next to the layers' WebView2 environment
        run.s("key ctrl+1")   # back to Mail
        time.sleep(0.8)
        run.s("open 8")
        time.sleep(2.5)
        r = reader(run)
        ids = [c["id"] for c in (r.get("conv") or {}).get("cards", [])]
        cid = next((i for i in ids if i.endswith("-m104")), None)
        if cid is not None:
            run.s(f"thread {ids.index(cid)}")
            time.sleep(2.0)
        said = run.s("layers give-up")
        time.sleep(3.0)
        r = reader(run)
        lay = r["web"]["layers"]
        cards = [p for p in (r.get("conv") or {}).get("pages", []) if p.get("owner")]
        shown_cards = [p for p in cards if p.get("place") == "Shown"]
        grab(run, "fallback-conversation-windowed", settle=0.5)
        ck.ok("fallback", "give-up mid-session: the conversation's card page is back, windowed",
              said == "ok" and lay.get("mode", "").startswith("windowed") and shown_cards and (r.get("conv") or {}).get("page_error") is None,
              f"mode {lay.get('mode')}, card pages {[(p.get('tag'), p.get('place'), p.get('shell')) for p in cards]}, error {(r.get('conv') or {}).get('page_error')}")
        run.s("open 2")
        back = wait_revealed(run)
        time.sleep(0.6)
        r = reader(run)
        grab(run, "fallback-reader-windowed")
        ck.ok("fallback", "give-up mid-session: the reader's page is back, windowed, and shows the mail",
              back is not None and not r["web"]["layers"]["reader_layered"] and r["web"]["made"] and r["web"]["place"] == "Shown" and r["web"]["error"] is None,
              f"revealed in {back and round(back * 1000)} ms, place {r['web']['place']}, error {r['web']['error']}")
        run.s("files open"); time.sleep(1.5)
        names = run.s("files rows").split(" | ")
        pick = next((i for i, n in enumerate(names) if n.lower().endswith(".pdf")), None)
        if pick is not None:
            run.s(f"files select {pick}"); time.sleep(0.2)
            run.s("files activate"); time.sleep(3.0)
            st = run.s("files preview state")
            grab(run, "fallback-files-windowed")
            ok = '"web":true' in st.replace(" ", "") and '"placement":"Shown"' in st.replace(" ", "") and '"web_error":null' in st.replace(" ", "")
            ck.ok("fallback", "give-up mid-session: a Files preview opens windowed", ok, st[:220])
            run.s("files preview close"); time.sleep(0.5)
    finally:
        if page is not None:
            page.close()
        run.cap.close()
        run.close()
    passed = ck.write()
    print("report:", out / "report.md")
    sys.exit(0 if passed else 1)


if __name__ == "__main__":
    main()

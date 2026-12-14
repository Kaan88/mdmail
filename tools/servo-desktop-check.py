"""Desktop verification for Servo as an opt-in reader engine on Windows.

Launches target\\release\\mdmail.exe in the mockups-html demo (MDMAIL_AUTOMATION=1,
isolated profile, background window) and checks both Servo (MDMAIL_WEBVIEW=servo,
MDMAIL_SERVO_LOG=1) and the WebView2 baseline (MDMAIL_WEBVIEW=layers):
  - render: row 2 (HTML digest) reveals with non-uniform pixels in its slot
  - body-menu: right-click in the message opens the body context menu
  - selection-copy: drag-select + Ctrl+C (and Ctrl+A + Ctrl+C) copies text to the clipboard
  - keys: j / k from the page move between messages
  - links: clicking the web link in the digest records the link click
  - remote-blocked: a custom HTML message with a local HTTP server <img> makes 0 requests
  - wheel: scrolling down a tall HTML message changes the composed pixels in the slot
  - remote-allowed: clicking the remote-images banner allows the <img> to hit the local server
  - crash-fallback (Servo): `layers servo-crash` switches to WebView2 and re-reveals the message
  - missing-dll-fallback (Servo): a copy of mdmail.exe without mdmail_servo.dll falls back to WebView2

Usage:
  python tools/servo-desktop-check.py [--exe target\\release\\mdmail.exe] [--out <dir>] [--theme dark]
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import http.server
import json
import os
import shutil
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO / "tools" / "mockshot"))
sys.path.insert(0, str(REPO / "tools" / "flicker"))
import mockshot  # noqa: E402

try:
    import cv2
    import numpy as np
    from windows_capture import WindowsCapture
    HAS_WGC = True
except Exception:
    HAS_WGC = False

u32 = ctypes.windll.user32
k32 = ctypes.windll.kernel32

# 1x1 transparent PNG
PNG_1X1 = (
    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01"
    b"\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\nIDATx\x9cc\x00\x01"
    b"\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82"
)


def window_of(pid):
    found = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def cb(h, _):
        p = wt.DWORD()
        u32.GetWindowThreadProcessId(h, ctypes.byref(p))
        if p.value == pid and u32.IsWindowVisible(h):
            r = wt.RECT()
            u32.GetWindowRect(h, ctypes.byref(r))
            found.append(((r.right - r.left) * (r.bottom - r.top), h))
        return True

    u32.EnumWindows(cb, 0)
    return max(found)[1] if found else None


class LatestFrame:
    """Windows Graphics Capture of one window: keeps the latest composed frame."""

    def __init__(self, hwnd):
        self.lock = threading.Lock()
        self.buf = None
        self.ctl = None
        if not HAS_WGC or not hwnd:
            return
        cap = WindowsCapture(
            cursor_capture=False,
            draw_border=False,
            window_hwnd=hwnd,
            minimum_update_interval=1,
            dirty_region=False,
        )

        @cap.event
        def on_frame_arrived(frame, control):
            b = frame.frame_buffer.copy()
            with self.lock:
                self.buf = b

        @cap.event
        def on_closed():
            pass

        self.ctl = cap.start_free_threaded()

    def latest(self):
        with self.lock:
            return None if self.buf is None else self.buf.copy()

    def close(self):
        if self.ctl is not None:
            try:
                self.ctl.stop()
            except Exception:
                pass


class PixelServer:
    """Local HTTP server on 127.0.0.1 that serves a 1x1 PNG and counts requests."""

    def __init__(self):
        self.hits = []
        hits = self.hits

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                hits.append(self.path)
                self.send_response(200)
                self.send_header("Content-Type", "image/png")
                self.send_header("Content-Length", str(len(PNG_1X1)))
                self.end_headers()
                self.wfile.write(PNG_1X1)

            def log_message(self, fmt, *args):
                pass

        self.httpd = socketserver.TCPServer(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_address[1]
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def reset(self):
        self.hits.clear()

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()


def get_clipboard_text():
    CF_UNICODETEXT = 13
    u32.GetClipboardData.restype = ctypes.c_void_p
    k32.GlobalLock.argtypes = [ctypes.c_void_p]
    k32.GlobalLock.restype = ctypes.c_void_p
    k32.GlobalUnlock.argtypes = [ctypes.c_void_p]
    for _ in range(5):
        if u32.OpenClipboard(0):
            try:
                h = u32.GetClipboardData(CF_UNICODETEXT)
                if not h:
                    return ""
                p = k32.GlobalLock(h)
                if not p:
                    return ""
                try:
                    return ctypes.wstring_at(p)
                finally:
                    k32.GlobalUnlock(h)
            finally:
                u32.CloseClipboard()
        time.sleep(0.05)
    return None


def set_clipboard_text(text):
    subprocess.run(
        ["powershell", "-NoProfile", "-Command", f"Set-Clipboard -Value '{text}'"],
        check=False,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


class DesktopSession:
    """Launches mdmail.exe in isolated automation mode and talks over its TCP channel."""

    def __init__(self, exe: Path, out: Path, name: str, demo: str, env_overrides: dict, theme: str):
        self.out = out
        self.name = name
        self.port = mockshot.free_port(8990)
        self.root = out / "runtime" / name
        shutil.rmtree(self.root, ignore_errors=True)
        self.root.mkdir(parents=True, exist_ok=True)
        self.log_path = out / f"{name}-stderr.log"
        self.log_file = open(self.log_path, "wb")

        env = dict(os.environ)
        env.pop("MDMAIL_WEBVIEW", None)
        env.pop("MDMAIL_SERVO_LIBRARY", None)
        env.pop("MDMAIL_SERVO_LOG", None)
        env.update(
            {
                "MDMAIL_AUTOMATION": "1",
                "MDMAIL_DEMO": demo,
                "MDMAIL_PROFILE": f"servo-check-{name}",
                "MDMAIL_AUTOMATION_PORT": str(self.port),
                "MDMAIL_SHOTS_DIR": str(out),
                "APPDATA": str(self.root),
                "LOCALAPPDATA": str(self.root),
                "TEMP": str(self.root),
                "TMP": str(self.root),
                "WEBVIEW2_USER_DATA_FOLDER": str(self.root / "webview"),
            }
        )
        for k, v in env_overrides.items():
            if v is None:
                env.pop(k, None)
            else:
                env[k] = v

        si = subprocess.STARTUPINFO()
        si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        si.wShowWindow = 4  # SW_SHOWNOACTIVATE
        self.proc = subprocess.Popen(
            [str(exe)],
            env=env,
            cwd=str(exe.parent),
            stdout=subprocess.DEVNULL,
            stderr=self.log_file,
            startupinfo=si,
        )
        mockshot.tie_to_job(self.proc)

        # Wait for the automation channel to answer
        deadline = time.time() + 25.0
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(f"mdmail exited early with code {self.proc.returncode} (see {self.log_path})")
            try:
                ans = self.send("shell", timeout=2.0)
                if ans.startswith("{"):
                    break
            except Exception:
                time.sleep(0.15)
        else:
            raise RuntimeError(f"automation channel on port {self.port} did not answer (see {self.log_path})")

        self.send(f"theme {theme}")
        self.send("resize 1280 800")
        time.sleep(0.5)
        self.hwnd = window_of(self.proc.pid)
        self.cap = LatestFrame(self.hwnd)
        time.sleep(0.4)

    def send(self, cmd: str, timeout: float = 10.0) -> str:
        with socket.create_connection(("127.0.0.1", self.port), timeout=timeout) as s:
            s.settimeout(timeout)
            s.sendall((cmd + "\n").encode("utf-8"))
            chunks = []
            while True:
                data = s.recv(65536)
                if not data:
                    break
                chunks.append(data)
                if b"\n" in data:
                    break
            return b"".join(chunks).decode("utf-8", errors="replace").strip()

    def reader(self) -> dict:
        return json.loads(self.send("reader"))

    def wait_revealed(self, timeout: float = 12.0, min_seq: int = 1):
        t0 = time.time()
        while time.time() - t0 < timeout:
            w = self.reader().get("web", {})
            seq = w.get("seq") or 0
            rev = w.get("revealed") or 0
            if seq >= min_seq and rev == seq and w.get("slot"):
                return time.time() - t0, w
            time.sleep(0.05)
        return None, self.reader().get("web", {})

    def grab(self, filename: str, settle: float = 0.35):
        time.sleep(settle)
        img = self.cap.latest()
        if img is not None and HAS_WGC:
            shots = self.out / "screenshots"
            shots.mkdir(parents=True, exist_ok=True)
            cv2.imwrite(str(shots / f"{filename}.png"), img)
        return img

    def close(self):
        self.cap.close()
        try:
            self.proc.terminate()
            self.proc.wait(timeout=5)
        except Exception:
            try:
                self.proc.kill()
            except Exception:
                pass
        self.log_file.close()


def slot_std(img, slot):
    if img is None or not slot or not HAS_WGC:
        return None
    x, y, w, h = [int(round(v)) for v in slot]
    crop = img[y : y + h, x : x + w, :3]
    if crop.size == 0:
        return None
    return float(crop.std())


def slot_diff(img_a, img_b, slot):
    if img_a is None or img_b is None or not slot or not HAS_WGC:
        return None
    x, y, w, h = [int(round(v)) for v in slot]
    a = img_a[y : y + h, x : x + w, :3].astype(int)
    b = img_b[y : y + h, x : x + w, :3].astype(int)
    if a.size == 0 or a.shape != b.shape:
        return None
    return float(np.abs(a - b).mean())


class Results:
    def __init__(self):
        self.rows = []

    def record(self, engine: str, check: str, passed: bool, detail: str = ""):
        self.rows.append((engine, check, bool(passed), detail))
        tag = "PASS" if passed else "FAIL"
        print(f"{tag:4s}  [{engine}] {check}: {detail}", flush=True)

    def all_passed(self) -> bool:
        return all(r[2] for r in self.rows)


def run_engine_suite(results: Results, exe: Path, out: Path, engine_label: str, env_overrides: dict, theme: str, is_servo: bool):
    server = PixelServer()
    sess = DesktopSession(exe, out, engine_label, "mockups-html", env_overrides, theme)
    try:
        # 1. Open row 2 (the HTML digest in mockups-html)
        sess.send("open 2")
        elapsed, w = sess.wait_revealed(timeout=15.0)
        lay = w.get("layers") or {}
        if is_servo:
            results.record(
                engine_label,
                "servo-active",
                lay.get("servo") == "servo" and bool(lay.get("reader_layered")),
                f"servo={lay.get('servo')!r} mode={lay.get('mode')!r} reader_layered={lay.get('reader_layered')}",
            )

        slot = w.get("slot")
        img = sess.grab(f"{engine_label}-render", settle=0.5)
        std = slot_std(img, slot)
        render_ok = (
            elapsed is not None
            and w.get("place") == "Shown"
            and slot is not None
            and (std is None or std > 5.0)
        )
        results.record(
            engine_label,
            "render",
            render_ok,
            f"revealed={elapsed and round(elapsed * 1000)}ms place={w.get('place')} slot={slot} pixel_std={std and round(std, 1)}",
        )
        if not slot:
            results.record(engine_label, "suite-aborted", False, "no slot available for further checks")
            return sess.log_path

        sx, sy, sw, sh = slot

        # 2. Right-click body menu
        sess.send(f"rclick {int(sx + 80)} {int(sy + 45)}")
        time.sleep(0.6)
        r_menu = sess.reader()
        menu_items = r_menu.get("menu") or []
        sess.grab(f"{engine_label}-body-menu", settle=0.2)
        results.record(
            engine_label,
            "body-menu",
            len(menu_items) > 0,
            f"items={menu_items[:6]}",
        )
        sess.send("key escape")
        time.sleep(0.3)

        # 3. Drag-select + Ctrl+C (with Ctrl+A fallback diagnostic)
        set_clipboard_text("__BEFORE_COPY__")
        sess.send(f"down {int(sx + 12)} {int(sy + 18)}")
        for step in range(1, 9):
            mx = int(sx + 12 + (320 * step / 8))
            my = int(sy + 18 + (55 * step / 8))
            sess.send(f"hover {mx} {my}")
            time.sleep(0.03)
        sess.send(f"up {int(sx + 332)} {int(sy + 73)}")
        time.sleep(0.35)
        sess.send("key ctrl+c")
        time.sleep(0.5)
        clip = get_clipboard_text() or ""
        drag_ok = bool(clip) and clip != "__BEFORE_COPY__"
        if not drag_ok:
            # Also try Ctrl+A + Ctrl+C to distinguish selection-by-drag vs clipboard path
            sess.send(f"click {int(sx + 80)} {int(sy + 45)}")
            time.sleep(0.2)
            sess.send("key ctrl+a")
            time.sleep(0.25)
            sess.send("key ctrl+c")
            time.sleep(0.5)
            clip_all = get_clipboard_text() or ""
            all_ok = bool(clip_all) and clip_all != "__BEFORE_COPY__"
            results.record(
                engine_label,
                "selection-copy",
                all_ok,
                f"drag_copy=False, ctrl_a_copy={all_ok} text={clip_all[:60]!r}",
            )
        else:
            results.record(
                engine_label,
                "selection-copy",
                True,
                f"drag_copy=True text={clip[:60]!r}",
            )

        # 4. Keys from the page: j moves to next message, k returns to row 2
        id_row2 = sess.reader().get("id")
        sess.send(f"click {int(sx + 80)} {int(sy + 45)}")
        time.sleep(0.25)
        sess.send("key j")
        time.sleep(0.5)
        id_after_j = sess.reader().get("id")
        sess.send("key k")
        time.sleep(0.5)
        id_after_k = sess.reader().get("id")
        sess.wait_revealed(timeout=8.0)
        results.record(
            engine_label,
            "keys",
            id_after_j != id_row2 and id_after_k == id_row2,
            f"row2={id_row2} after_j={id_after_j} after_k={id_after_k}",
        )

        # 5. Link click handling (digest_html has "Read it online" -> https://news.example.net/read?issue=48)
        links_before = list(sess.reader().get("links") or [])
        clicked_link = None
        for dy in (155, 175, 195, 215, 135):
            if dy >= sh - 10:
                continue
            sess.send(f"click {int(sx + 55)} {int(sy + dy)}")
            time.sleep(0.35)
            links_now = sess.reader().get("links") or []
            if len(links_now) > len(links_before):
                clicked_link = links_now[-1]
                break
        results.record(
            engine_label,
            "links",
            clicked_link is not None and "news.example.net" in str(clicked_link),
            f"clicked={clicked_link!r}",
        )

        # 6. Remote content blocked + wheel scroll + remote content allowed (via custom body-from JSON)
        server.reset()
        stripes = "".join(
            f'<div style="height:100px;background:{"#2a4d69" if i % 2 == 0 else "#e7eff6"};color:#000;padding:12px;font-size:22px">Block {i}</div>'
            for i in range(25)
        )
        tall_html = (
            f'<html><body style="margin:0;font-family:Segoe UI,sans-serif">'
            f'<p style="padding:12px;margin:0;background:#ffffff;color:#111111">Remote pixel test '
            f'<img src="http://127.0.0.1:{server.port}/pixel.png" width="24" height="24" alt="remote"></p>'
            f"{stripes}</body></html>"
        )
        body_json = out / f"{engine_label}-remote-body.json"
        body_json.write_text(
            json.dumps(
                {
                    "htmlBody": [{"partId": "1", "type": "text/html"}],
                    "textBody": [{"partId": "1", "type": "text/html"}],
                    "bodyValues": {"1": {"value": tall_html}},
                }
            ),
            encoding="utf-8",
        )
        sess.send(f"reader-pref body-from {body_json}")
        prev_seq = (sess.reader().get("web") or {}).get("seq") or 0
        sess.send("open 1")
        elapsed_tall, w_tall = sess.wait_revealed(timeout=12.0, min_seq=prev_seq + 1)
        time.sleep(0.5)
        r_tall = sess.reader()
        banners = r_tall.get("banners") or []
        remote_banner = next((b for b in banners if b.get("key") == "remote"), None)
        results.record(
            engine_label,
            "remote-blocked",
            elapsed_tall is not None and len(server.hits) == 0 and remote_banner is not None,
            f"server_hits={len(server.hits)} images={r_tall.get('images')} remote_banner={bool(remote_banner)}",
        )

        # 7. Wheel scrolling on the tall HTML message
        slot_tall = w_tall.get("slot") or slot
        before_wheel = sess.grab(f"{engine_label}-wheel-before", settle=0.25)
        sess.send(f"wheel {int(slot_tall[0] + 120)} {int(slot_tall[1] + 120)} 0 -360")
        time.sleep(0.5)
        after_wheel = sess.grab(f"{engine_label}-wheel-after", settle=0.25)
        wdiff = slot_diff(before_wheel, after_wheel, slot_tall)
        results.record(
            engine_label,
            "wheel",
            wdiff is None or wdiff > 2.0,
            f"slot_pixel_diff={wdiff and round(wdiff, 2)}",
        )

        # 8. Allow remote content via the remote banner action
        allow_ok = False
        allow_detail = "no remote banner action"
        if remote_banner and remote_banner.get("actions"):
            act_id = remote_banner["actions"][0]["id"]
            prev_seq2 = (sess.reader().get("web") or {}).get("seq") or 0
            sess.send(f"banner remote {act_id}")
            sess.wait_revealed(timeout=10.0, min_seq=prev_seq2 + 1)
            deadline = time.time() + 5.0
            while len(server.hits) == 0 and time.time() < deadline:
                time.sleep(0.1)
            r_allow = sess.reader()
            allow_ok = bool(r_allow.get("images")) and len(server.hits) > 0
            allow_detail = f"action={act_id} images={r_allow.get('images')} server_hits={len(server.hits)}"
        results.record(engine_label, "remote-allowed", allow_ok, allow_detail)

        # 9. Crash fallback to WebView2 (Servo only)
        if is_servo:
            prev_seq3 = (sess.reader().get("web") or {}).get("seq") or 0
            ans = sess.send("layers servo-crash")
            elapsed_fb, w_fb = sess.wait_revealed(timeout=15.0, min_seq=prev_seq3 + 1)
            r_fb = sess.reader()
            lay_fb = (r_fb.get("web") or {}).get("layers") or {}
            status_fb = str(r_fb.get("status") or "")
            sess.grab(f"{engine_label}-crash-fallback", settle=0.4)
            fb_ok = (
                ans == "ok"
                and str(lay_fb.get("servo") or "").startswith("servo stopped:")
                and elapsed_fb is not None
                and "Servo" in status_fb
            )
            results.record(
                engine_label,
                "crash-fallback",
                fb_ok,
                f"servo={lay_fb.get('servo')!r} revealed={elapsed_fb and round(elapsed_fb * 1000)}ms status={status_fb!r}",
            )

        return sess.log_path
    finally:
        sess.close()
        server.close()


def run_missing_dll_fallback(results: Results, exe: Path, out: Path, theme: str):
    tmp_bin_dir = out / "no-servo-dll-bin"
    shutil.rmtree(tmp_bin_dir, ignore_errors=True)
    tmp_bin_dir.mkdir(parents=True, exist_ok=True)
    exe_copy = tmp_bin_dir / exe.name
    shutil.copy2(exe, exe_copy)
    sess = DesktopSession(
        exe_copy,
        out,
        "servo-missing-dll",
        "mockups-html",
        {"MDMAIL_WEBVIEW": "servo"},
        theme,
    )
    try:
        sess.send("open 2")
        elapsed, w = sess.wait_revealed(timeout=15.0)
        lay = w.get("layers") or {}
        sess.grab("servo-missing-dll-fallback", settle=0.4)
        ok = str(lay.get("servo") or "").startswith("servo failed:") and elapsed is not None and w.get("place") == "Shown"
        results.record(
            "servo",
            "missing-dll-fallback",
            ok,
            f"servo={lay.get('servo')!r} revealed={elapsed and round(elapsed * 1000)}ms place={w.get('place')}",
        )
    finally:
        sess.close()


def main():
    ap = argparse.ArgumentParser(description="Verify mdmail with Servo and WebView2 on Windows.")
    ap.add_argument("--exe", default=str(REPO / "target" / "release" / "mdmail.exe"), help="Path to mdmail.exe")
    ap.add_argument("--out", default="", help="Output folder for screenshots and logs (default: temp dir)")
    ap.add_argument("--theme", default="dark", choices=["dark", "light"])
    ap.add_argument("--servo-only", action="store_true", help="Skip the WebView2 baseline")
    args = ap.parse_args()

    exe = Path(args.exe).resolve()
    if not exe.is_file():
        raise SystemExit(f"exe not found: {exe}")

    out = Path(args.out).resolve() if args.out else Path(tempfile.mkdtemp(prefix="mdmail-servo-desktop-"))
    out.mkdir(parents=True, exist_ok=True)
    print(f"Output folder: {out}", flush=True)
    print(f"Screenshots:   {out / 'screenshots'}", flush=True)
    if not HAS_WGC:
        print("NOTE: windows-capture/cv2/numpy not installed; pixel checks and WGC screenshots will be skipped.", flush=True)

    results = Results()

    servo_log = run_engine_suite(
        results,
        exe,
        out,
        "servo",
        {"MDMAIL_WEBVIEW": "servo", "MDMAIL_SERVO_LOG": "1"},
        args.theme,
        is_servo=True,
    )
    print(f"Servo log:     {servo_log}", flush=True)

    run_missing_dll_fallback(results, exe, out, args.theme)

    if not args.servo_only:
        wv2_log = run_engine_suite(
            results,
            exe,
            out,
            "webview2",
            {"MDMAIL_WEBVIEW": "layers"},
            args.theme,
            is_servo=False,
        )
        print(f"WebView2 log:  {wv2_log}", flush=True)

    passed = sum(1 for r in results.rows if r[2])
    total = len(results.rows)
    print(f"\nSummary: {passed}/{total} passed", flush=True)
    return 0 if results.all_passed() else 1


if __name__ == "__main__":
    raise SystemExit(main())

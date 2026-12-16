"""Desktop verification and memory/RAM benchmark for Servo vs WebView2 on Windows.

Modes:
  Default (verification):
    Launches target\\release\\mdmail.exe in the mockups-html demo (MDMAIL_AUTOMATION=1,
    isolated profile, background window) and checks both Servo (MDMAIL_WEBVIEW=servo,
    MDMAIL_SERVO_LOG=1) and the WebView2 baseline (MDMAIL_WEBVIEW=layers):
      - servo-status-initial / servo-active: "never tried" before HTML, "running" once revealed
      - render: row 2 (HTML digest) reveals with non-uniform pixels in its slot
      - body-menu: right-click in the message opens the body context menu
      - drag-select-copy: drag across deterministic large text + Ctrl+C copies text
      - select-all-copy: Ctrl+A + Ctrl+C copies text (reported separately from drag)
      - keys: j / k from the page move between messages
      - links: clicking the web link in the digest records the link click
      - remote-blocked: custom HTML with a local HTTP server <img> makes 0 requests, `images` banner shown
      - wheel: scrolling down a tall HTML message changes the composed pixels in the slot
      - remote-allowed: `banner images show` allows the <img> to hit the local server
      - crash-fallback (Servo): `layers servo-crash` on a single-message HTML view switches to WebView2
      - missing-dll-fallback (Servo): a copy of mdmail.exe without mdmail_servo.dll falls back to WebView2

  Benchmark (`--bench`):
    Measures whole process tree memory (mdmail.exe + all descendants such as msedgewebview2.exe:
    working set, private bytes, peak working set, process count) and cold/warm reveal latency across
    3 runs per engine at 5 stages:
      1. idle_start: after start, list only
      2. first_html: first HTML message revealed (cold reveal time)
      3. long_conv: 15-message HTML conversation with all cards expanded
      4. after_30_msgs: after opening 30 distinct HTML messages in a row (warm reveal median, leak check)
      5. idle_after_60s: 60 s after returning to idle (plain-text view)
    Prints a median comparison table and writes bench.csv and bench.json into --out.

Usage:
  python tools/servo-desktop-check.py [--exe target\\release\\mdmail.exe] [--out <dir>] [--theme dark]
  python tools/servo-desktop-check.py --bench [--runs 3] [--idle-secs 60] [--out <dir>]
"""
import argparse
import csv
import ctypes
import ctypes.wintypes as wt
import http.server
import json
import os
import shutil
import socket
import socketserver
import statistics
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
psapi = ctypes.windll.psapi

# 1x1 transparent PNG
PNG_1X1 = (
    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01"
    b"\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\nIDATx\x9cc\x00\x01"
    b"\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82"
)


# ---------------------------------------------------------------- Win32 process tree memory

TH32CS_SNAPPROCESS = 0x00000002
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
PROCESS_VM_READ = 0x0010


class PROCESSENTRY32W(ctypes.Structure):
    _fields_ = [
        ("dwSize", wt.DWORD),
        ("cntUsage", wt.DWORD),
        ("th32ProcessID", wt.DWORD),
        ("th32DefaultHeapID", ctypes.POINTER(ctypes.c_ulong)),
        ("th32ModuleID", wt.DWORD),
        ("cntThreads", wt.DWORD),
        ("th32ParentProcessID", wt.DWORD),
        ("pcPriClassBase", ctypes.c_long),
        ("dwFlags", wt.DWORD),
        ("szExeFile", wt.WCHAR * 260),
    ]


class PROCESS_MEMORY_COUNTERS_EX(ctypes.Structure):
    _fields_ = [
        ("cb", wt.DWORD),
        ("PageFaultCount", wt.DWORD),
        ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t),
        ("PrivateUsage", ctypes.c_size_t),
    ]


k32.CreateToolhelp32Snapshot.restype = wt.HANDLE
k32.CreateToolhelp32Snapshot.argtypes = [wt.DWORD, wt.DWORD]
k32.Process32FirstW.argtypes = [wt.HANDLE, ctypes.POINTER(PROCESSENTRY32W)]
k32.Process32NextW.argtypes = [wt.HANDLE, ctypes.POINTER(PROCESSENTRY32W)]
k32.OpenProcess.restype = wt.HANDLE
k32.OpenProcess.argtypes = [wt.DWORD, wt.BOOL, wt.DWORD]
k32.CloseHandle.argtypes = [wt.HANDLE]
psapi.GetProcessMemoryInfo.argtypes = [wt.HANDLE, ctypes.POINTER(PROCESS_MEMORY_COUNTERS_EX), wt.DWORD]
psapi.GetProcessMemoryInfo.restype = wt.BOOL


def process_tree_pids(root_pid: int) -> list[int]:
    """Returns root_pid and all descendant PIDs currently alive."""
    snap = k32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    if not snap or snap == wt.HANDLE(-1).value:
        return [root_pid]
    children: dict[int, list[int]] = {}
    try:
        pe = PROCESSENTRY32W()
        pe.dwSize = ctypes.sizeof(PROCESSENTRY32W)
        if k32.Process32FirstW(snap, ctypes.byref(pe)):
            while True:
                children.setdefault(pe.th32ParentProcessID, []).append(pe.th32ProcessID)
                if not k32.Process32NextW(snap, ctypes.byref(pe)):
                    break
    finally:
        k32.CloseHandle(snap)
    out = []
    stack = [root_pid]
    seen = set()
    while stack:
        p = stack.pop()
        if p in seen:
            continue
        seen.add(p)
        out.append(p)
        stack.extend(children.get(p, []))
    return out


def sample_tree_memory(root_pid: int) -> dict:
    """Sums WorkingSet, PrivateBytes, and PeakWorkingSet (MiB) across root_pid + all descendants."""
    pids = process_tree_pids(root_pid)
    ws = 0
    priv = 0
    peak_ws = 0
    alive = 0
    for pid in pids:
        h = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, False, pid)
        if not h:
            h = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
        if not h:
            continue
        try:
            pmc = PROCESS_MEMORY_COUNTERS_EX()
            pmc.cb = ctypes.sizeof(PROCESS_MEMORY_COUNTERS_EX)
            if psapi.GetProcessMemoryInfo(h, ctypes.byref(pmc), pmc.cb):
                ws += pmc.WorkingSetSize
                priv += pmc.PrivateUsage
                peak_ws += pmc.PeakWorkingSetSize
                alive += 1
        finally:
            k32.CloseHandle(h)
    mib = 1024.0 * 1024.0
    return {
        "procs": alive,
        "ws_mib": round(ws / mib, 1),
        "private_mib": round(priv / mib, 1),
        "peak_ws_mib": round(peak_ws / mib, 1),
    }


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

    def __init__(self, hwnd, enabled=True):
        self.lock = threading.Lock()
        self.buf = None
        self.ctl = None
        if not enabled or not HAS_WGC or not hwnd:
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

    def __init__(self, exe: Path, out: Path, name: str, demo: str, env_overrides: dict, theme: str, capture: bool = True):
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
        self.cap = LatestFrame(self.hwnd, enabled=capture)
        if capture:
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

    def wait_revealed(self, timeout: float = 12.0, min_seq: int = 1, started_at: float | None = None):
        t0 = started_at if started_at is not None else time.time()
        deadline = time.time() + timeout
        while time.time() < deadline:
            w = self.reader().get("web", {})
            seq = w.get("seq") or 0
            rev = w.get("revealed") or 0
            if seq >= min_seq and rev == seq and w.get("slot"):
                return time.time() - t0, w
            time.sleep(0.03)
        return None, self.reader().get("web", {})

    def wait_replacement_revealed(self, timeout: float = 15.0):
        """S08: after a crash fallback, the replacement WebView2 starts its own seq at 1."""
        t0 = time.time()
        while time.time() - t0 < timeout:
            r = self.reader()
            w = r.get("web", {})
            lay = w.get("layers") or {}
            stopped = str(lay.get("servo") or "").startswith("stopped:")
            seq = w.get("seq") or 0
            rev = w.get("revealed") or 0
            if stopped and w.get("shell") and seq >= 1 and rev == seq and w.get("slot"):
                return time.time() - t0, r
            time.sleep(0.05)
        return None, self.reader()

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
        # 0. Initial status probe before any HTML message opens
        init_lay = (sess.reader().get("web") or {}).get("layers") or {}
        print(f"INFO  [{engine_label}] initial probe: servo={init_lay.get('servo')!r} mode={init_lay.get('mode')!r}", flush=True)
        if is_servo:
            results.record(
                engine_label,
                "servo-status-initial",
                init_lay.get("servo") == "never tried",
                f"servo={init_lay.get('servo')!r}",
            )

        # 1. Open row 2 (the HTML digest in mockups-html — single message, not a conversation)
        sess.send("open 2")
        elapsed, w = sess.wait_revealed(timeout=15.0)
        lay = w.get("layers") or {}
        if is_servo:
            results.record(
                engine_label,
                "servo-active",
                lay.get("servo") == "running" and bool(lay.get("reader_layered")),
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

        # 3. Keys from the page: j moves to next message, k returns to row 2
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

        # 4. Link click handling (digest_html has "Read it online" -> https://news.example.net/read?issue=48)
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

        # 5. S09: Deterministic selection fixture — report drag-select-copy and select-all-copy separately
        sel_html = (
            '<html><body style="margin:0;padding:8px;background:#ffffff;color:#111111;'
            'font-family:Segoe UI,sans-serif;font-size:28px;line-height:42px;user-select:text">'
            '<p style="margin:0">Alpha Beta Gamma Delta Epsilon Zeta</p>'
            '<p style="margin:0">Second Line Selectable Text Here</p>'
            "</body></html>"
        )
        sel_json = out / f"{engine_label}-select-body.json"
        sel_json.write_text(
            json.dumps(
                {
                    "htmlBody": [{"partId": "1", "type": "text/html"}],
                    "textBody": [{"partId": "1", "type": "text/html"}],
                    "bodyValues": {"1": {"value": sel_html}},
                }
            ),
            encoding="utf-8",
        )
        sess.send(f"reader-pref body-from {sel_json}")
        prev_seq = (sess.reader().get("web") or {}).get("seq") or 0
        sess.send("open 3")
        _, w_sel = sess.wait_revealed(timeout=10.0, min_seq=prev_seq + 1)
        slot_sel = w_sel.get("slot") or slot
        time.sleep(0.35)
        sess.grab(f"{engine_label}-select-fixture", settle=0.2)

        # 5a. Drag-select + Ctrl+C
        set_clipboard_text("__BEFORE_DRAG__")
        y_line = int(slot_sel[1] + 28)
        x_start = int(slot_sel[0] + 10)
        x_end = int(slot_sel[0] + 420)
        sess.send(f"hover {x_start} {y_line}")
        sess.send(f"down {x_start} {y_line}")
        for step in range(1, 13):
            mx = int(x_start + (x_end - x_start) * step / 12)
            sess.send(f"hover {mx} {y_line}")
            time.sleep(0.025)
        sess.send(f"up {x_end} {y_line}")
        time.sleep(0.35)
        sess.send("key ctrl+c")
        time.sleep(0.45)
        clip_drag = get_clipboard_text() or ""
        drag_ok = bool(clip_drag) and clip_drag != "__BEFORE_DRAG__" and ("Alpha" in clip_drag or "Beta" in clip_drag or "Gamma" in clip_drag)
        results.record(
            engine_label,
            "drag-select-copy",
            drag_ok,
            f"text={clip_drag[:60]!r}",
        )

        # 5b. Ctrl+A + Ctrl+C (separate from drag)
        set_clipboard_text("__BEFORE_ALL__")
        sess.send(f"click {int(slot_sel[0] + 50)} {y_line}")
        time.sleep(0.2)
        sess.send("key ctrl+a")
        time.sleep(0.25)
        sess.send("key ctrl+c")
        time.sleep(0.45)
        clip_all = get_clipboard_text() or ""
        all_ok = bool(clip_all) and clip_all != "__BEFORE_ALL__" and "Alpha" in clip_all
        results.record(
            engine_label,
            "select-all-copy",
            all_ok,
            f"text={clip_all[:60]!r}",
        )

        # 6. S07: Remote content blocked + wheel scroll + remote content allowed (`images` banner)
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
        sess.send("open 4")
        elapsed_tall, w_tall = sess.wait_revealed(timeout=12.0, min_seq=prev_seq + 1)
        time.sleep(0.5)
        r_tall = sess.reader()
        banners = r_tall.get("banners") or []
        images_banner = next((b for b in banners if b.get("key") == "images"), None)
        results.record(
            engine_label,
            "remote-blocked",
            elapsed_tall is not None and len(server.hits) == 0 and images_banner is not None,
            f"server_hits={len(server.hits)} images={r_tall.get('images')} banner_keys={[b.get('key') for b in banners]}",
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

        # 8. Allow remote content via `banner images show`
        allow_ok = False
        allow_detail = "no images banner action"
        if images_banner and images_banner.get("actions"):
            act_id = next((a["id"] for a in images_banner["actions"] if a["id"] == "show"), images_banner["actions"][0]["id"])
            prev_seq2 = (sess.reader().get("web") or {}).get("seq") or 0
            sess.send(f"banner images {act_id}")
            sess.wait_revealed(timeout=10.0, min_seq=prev_seq2 + 1)
            deadline = time.time() + 5.0
            while len(server.hits) == 0 and time.time() < deadline:
                time.sleep(0.1)
            r_allow = sess.reader()
            allow_ok = bool(r_allow.get("images")) and len(server.hits) > 0
            allow_detail = f"action=images/{act_id} images={r_allow.get('images')} server_hits={len(server.hits)}"
        results.record(engine_label, "remote-allowed", allow_ok, allow_detail)

        # 9. S08: Crash fallback to WebView2 on a single-message HTML view (Servo only)
        if is_servo:
            sess.send("reader-pref body-clear")
            prev_seq3 = (sess.reader().get("web") or {}).get("seq") or 0
            sess.send("open 2")
            sess.wait_revealed(timeout=10.0, min_seq=prev_seq3 + 1)
            ans = sess.send("layers servo-crash")
            elapsed_fb, r_fb = sess.wait_replacement_revealed(timeout=15.0)
            w_fb = r_fb.get("web") or {}
            lay_fb = w_fb.get("layers") or {}
            status_fb = str(r_fb.get("status") or "")
            sess.grab(f"{engine_label}-crash-fallback", settle=0.4)
            fb_ok = (
                ans == "ok"
                and str(lay_fb.get("servo") or "").startswith("stopped:")
                and elapsed_fb is not None
                and "Servo" in status_fb
            )
            results.record(
                engine_label,
                "crash-fallback",
                fb_ok,
                f"servo={lay_fb.get('servo')!r} replacement_seq={w_fb.get('seq')} revealed={elapsed_fb and round(elapsed_fb * 1000)}ms status={status_fb!r}",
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
        ok = str(lay.get("servo") or "").startswith("failed:") and elapsed is not None and w.get("place") == "Shown"
        results.record(
            "servo",
            "missing-dll-fallback",
            ok,
            f"servo={lay.get('servo')!r} revealed={elapsed and round(elapsed * 1000)}ms place={w.get('place')}",
        )
    finally:
        sess.close()


# ---------------------------------------------------------------- --bench mode

def make_bench_fixtures(out: Path, n_cards: int = 15, n_msgs: int = 30):
    """Generates a 15-message HTML conversation and 30 distinct HTML messages for --bench."""
    fdir = out / "bench-fixtures"
    fdir.mkdir(parents=True, exist_ok=True)
    thread = []
    for i in range(n_cards):
        html = (
            f'<html><body style="font-family:Segoe UI,sans-serif">'
            f"<p>Card {i + 1} of {n_cards}: quarterly status update and notes.</p>"
            f'<table border="1" cellpadding="4"><tr><th>Item</th><th>Value</th></tr>'
            f"<tr><td>Metric {i}</td><td>{1000 + i * 37}</td></tr></table>"
            f'<p><a href="https://example.net/card/{i}">Open detail {i}</a></p>'
            f"</body></html>"
        )
        thread.append(
            {
                "id": f"bench-card-{i}",
                "from": [{"name": f"Sender {i}", "email": f"sender{i}@example.org"}],
                "to": [{"name": "Robin Ashgrove", "email": "robin@example.com"}],
                "subject": "Long HTML conversation benchmark",
                "receivedAt": f"2026-12-01T{8 + (i // 4):02d}:{(i % 4) * 15:02d}:00Z",
                "preview": f"Card {i + 1} of {n_cards}: quarterly status update",
                "htmlBody": [{"partId": "1", "type": "text/html"}],
                "textBody": [{"partId": "1", "type": "text/html"}],
                "bodyValues": {"1": {"value": html}},
            }
        )
    thread_path = fdir / "thread-15.json"
    thread_path.write_text(json.dumps(thread), encoding="utf-8")

    msg_paths = []
    for i in range(n_msgs):
        paras = "".join(
            f"<p>Message #{i + 1} paragraph {p}: The quick brown fox jumps over the lazy dog ({i * 17 + p}).</p>"
            for p in range(12)
        )
        html = f'<html><body style="font-family:Segoe UI,sans-serif"><h2>Bench message {i + 1}</h2>{paras}</body></html>'
        p = fdir / f"msg-{i:02d}.json"
        p.write_text(
            json.dumps(
                {
                    "htmlBody": [{"partId": "1", "type": "text/html"}],
                    "textBody": [{"partId": "1", "type": "text/html"}],
                    "bodyValues": {"1": {"value": html}},
                }
            ),
            encoding="utf-8",
        )
        msg_paths.append(p)
    return thread_path, msg_paths


def verify_bench_engine(engine_label: str, lay: dict, stage: str):
    """S12: refuse benchmark runs whose active engine does not match the requested engine."""
    servo_state = lay.get("servo")
    if engine_label == "servo":
        if servo_state != "running" or not lay.get("reader_layered"):
            raise RuntimeError(
                f"bench refused ({engine_label} @ {stage}): expected servo='running' and reader_layered=True, "
                f"got servo={servo_state!r} reader_layered={lay.get('reader_layered')!r} mode={lay.get('mode')!r}"
            )
    elif engine_label == "webview2":
        if servo_state not in (None, "never tried"):
            raise RuntimeError(
                f"bench refused ({engine_label} @ {stage}): expected WebView2 (servo=None or 'never tried'), "
                f"got servo={servo_state!r} mode={lay.get('mode')!r}"
            )


def run_bench_once(exe: Path, out: Path, engine_label: str, run_idx: int, env_overrides: dict, theme: str, thread_path: Path, msg_paths: list[Path], idle_secs: int) -> dict:
    sess = DesktopSession(exe, out, f"bench-{engine_label}-r{run_idx}", "mockups-html", env_overrides, theme, capture=False)
    try:
        # Stage 1: idle after start, list only
        time.sleep(1.0)
        s1 = sample_tree_memory(sess.proc.pid)

        # Stage 2: first HTML message revealed (cold) — S11: start timer before sending `open`
        t_cold = time.time()
        sess.send("open 2")
        cold_s, w = sess.wait_revealed(timeout=20.0, started_at=t_cold)
        lay = w.get("layers") or {}
        verify_bench_engine(engine_label, lay, "2_first_html")
        time.sleep(0.5)
        s2 = sample_tree_memory(sess.proc.pid)
        cold_ms = round(cold_s * 1000.0, 1) if cold_s is not None else None

        # Stage 3: long conversation with 15 HTML cards expanded
        sess.send(f"reader-pref thread-from {thread_path}")
        prev_seq = (sess.reader().get("web") or {}).get("seq") or 0
        sess.send("open 0")
        sess.wait_revealed(timeout=15.0, min_seq=prev_seq + 1)
        sess.send("reader-pref conv-expand-all")
        time.sleep(2.5)
        s3 = sample_tree_memory(sess.proc.pid)

        # Stage 4: open 30 distinct HTML messages in a row (warm reveal + leak check)
        sess.send("reader-pref thread-clear")
        warm_times = []
        peak_ws_30 = 0.0
        peak_priv_30 = 0.0
        for i, mp in enumerate(msg_paths):
            sess.send(f"reader-pref body-from {mp}")
            prev_seq = (sess.reader().get("web") or {}).get("seq") or 0
            row = 1 + (i % 5)
            t_warm = time.time()
            sess.send(f"open {row}")
            dt, w_msg = sess.wait_revealed(timeout=12.0, min_seq=prev_seq + 1, started_at=t_warm)
            if i == len(msg_paths) - 1:
                verify_bench_engine(engine_label, w_msg.get("layers") or {}, "4_after_30_msgs")
            if dt is not None:
                warm_times.append(dt * 1000.0)
            if i % 5 == 4:
                m = sample_tree_memory(sess.proc.pid)
                peak_ws_30 = max(peak_ws_30, m["ws_mib"])
                peak_priv_30 = max(peak_priv_30, m["private_mib"])
        time.sleep(0.5)
        s4 = sample_tree_memory(sess.proc.pid)
        s4["peak_ws_during_30_mib"] = round(max(peak_ws_30, s4["ws_mib"]), 1)
        s4["peak_priv_during_30_mib"] = round(max(peak_priv_30, s4["private_mib"]), 1)
        warm_ms = round(statistics.median(warm_times), 1) if warm_times else None

        # Stage 5: back to idle (plain-text view) and wait idle_secs
        sess.send("reader-pref body-clear")
        sess.send("open 3")
        deadline = time.time() + idle_secs
        while time.time() < deadline:
            time.sleep(min(2.0, max(0.1, deadline - time.time())))
        s5 = sample_tree_memory(sess.proc.pid)
        lay_end = (sess.reader().get("web") or {}).get("layers") or {}
        if engine_label == "servo" and lay_end.get("servo") != "running":
            raise RuntimeError(f"bench refused ({engine_label} @ 5_idle_after_60s): servo={lay_end.get('servo')!r}")

        row_data = {
            "engine": engine_label,
            "run": run_idx,
            "servo_probe": lay.get("servo"),
            "cold_reveal_ms": cold_ms,
            "warm_reveal_ms": warm_ms,
            "stages": {
                "1_idle_start": s1,
                "2_first_html": s2,
                "3_long_conv": s3,
                "4_after_30_msgs": s4,
                "5_idle_after_60s": s5,
            },
        }
        print(
            f"BENCH [{engine_label}] run {run_idx}: cold={cold_ms}ms warm={warm_ms}ms | "
            f"WS(MiB): idle={s1['ws_mib']} html1={s2['ws_mib']} conv={s3['ws_mib']} 30msg={s4['ws_mib']} idle60={s5['ws_mib']} | "
            f"Priv(MiB): idle={s1['private_mib']} html1={s2['private_mib']} conv={s3['private_mib']} 30msg={s4['private_mib']} idle60={s5['private_mib']} (procs={s4['procs']})",
            flush=True,
        )
        return row_data
    finally:
        sess.close()


def run_benchmark(exe: Path, out: Path, theme: str, runs: int, idle_secs: int, servo_only: bool):
    thread_path, msg_paths = make_bench_fixtures(out)
    engines = [("servo", {"MDMAIL_WEBVIEW": "servo"})]
    if not servo_only:
        engines.append(("webview2", {"MDMAIL_WEBVIEW": "layers"}))

    all_runs = []
    for label, env_ov in engines:
        for r in range(1, runs + 1):
            all_runs.append(run_bench_once(exe, out, label, r, env_ov, theme, thread_path, msg_paths, idle_secs))

    # Compute medians per engine
    stage_keys = ["1_idle_start", "2_first_html", "3_long_conv", "4_after_30_msgs", "5_idle_after_60s"]
    summary = {}
    for label, _ in engines:
        eruns = [x for x in all_runs if x["engine"] == label]
        colds = [x["cold_reveal_ms"] for x in eruns if x["cold_reveal_ms"] is not None]
        warms = [x["warm_reveal_ms"] for x in eruns if x["warm_reveal_ms"] is not None]
        stages_med = {}
        for sk in stage_keys:
            stages_med[sk] = {
                "procs": round(statistics.median(x["stages"][sk]["procs"] for x in eruns), 1),
                "ws_mib": round(statistics.median(x["stages"][sk]["ws_mib"] for x in eruns), 1),
                "private_mib": round(statistics.median(x["stages"][sk]["private_mib"] for x in eruns), 1),
                "peak_ws_mib": round(statistics.median(x["stages"][sk]["peak_ws_mib"] for x in eruns), 1),
            }
        summary[label] = {
            "cold_reveal_ms": round(statistics.median(colds), 1) if colds else None,
            "warm_reveal_ms": round(statistics.median(warms), 1) if warms else None,
            "stages": stages_med,
        }

    # Write JSON
    json_path = out / "bench.json"
    json_path.write_text(json.dumps({"runs": all_runs, "medians": summary}, indent=2), encoding="utf-8")

    # Write CSV
    csv_path = out / "bench.csv"
    with open(csv_path, "w", newline="", encoding="utf-8") as f:
        w = csv.writer(f)
        w.writerow(["engine", "run", "stage", "procs", "ws_mib", "private_mib", "peak_ws_mib", "cold_reveal_ms", "warm_reveal_ms"])
        for x in all_runs:
            for sk in stage_keys:
                st = x["stages"][sk]
                w.writerow([x["engine"], x["run"], sk, st["procs"], st["ws_mib"], st["private_mib"], st["peak_ws_mib"], x["cold_reveal_ms"], x["warm_reveal_ms"]])

    # Print median table
    print("\n=== Median Whole-Process-Tree Memory & Reveal Latency ===", flush=True)
    header = f"{'Stage / Metric':<22} | {'Servo WS':>9} {'Priv':>8} {'Peak':>8} {'Procs':>5}"
    if "webview2" in summary:
        header += f" | {'WV2 WS':>9} {'Priv':>8} {'Peak':>8} {'Procs':>5}"
    print(header)
    print("-" * len(header))
    for sk in stage_keys:
        sv = summary["servo"]["stages"][sk]
        line = f"{sk:<22} | {sv['ws_mib']:>8.1f}M {sv['private_mib']:>7.1f}M {sv['peak_ws_mib']:>7.1f}M {sv['procs']:>5.0f}"
        if "webview2" in summary:
            wv = summary["webview2"]["stages"][sk]
            line += f" | {wv['ws_mib']:>8.1f}M {wv['private_mib']:>7.1f}M {wv['peak_ws_mib']:>7.1f}M {wv['procs']:>5.0f}"
        print(line)
    print("-" * len(header))
    c_line = f"{'cold_reveal_ms':<22} | {str(summary['servo']['cold_reveal_ms']):>9}"
    w_line = f"{'warm_reveal_ms':<22} | {str(summary['servo']['warm_reveal_ms']):>9}"
    if "webview2" in summary:
        c_line += f" {'':>23} | {str(summary['webview2']['cold_reveal_ms']):>9}"
        w_line += f" {'':>23} | {str(summary['webview2']['warm_reveal_ms']):>9}"
    print(c_line)
    print(w_line)
    print(f"\nBench CSV:  {csv_path}")
    print(f"Bench JSON: {json_path}")
    return 0


def main():
    ap = argparse.ArgumentParser(description="Verify and benchmark mdmail with Servo vs WebView2 on Windows.")
    ap.add_argument("--exe", default=str(REPO / "target" / "release" / "mdmail.exe"), help="Path to mdmail.exe")
    ap.add_argument("--out", default="", help="Output folder for screenshots, logs, and bench CSV/JSON")
    ap.add_argument("--theme", default="dark", choices=["dark", "light"])
    ap.add_argument("--servo-only", action="store_true", help="Skip the WebView2 baseline")
    ap.add_argument("--bench", action="store_true", help="Run memory/RAM + latency benchmark instead of functional checks")
    ap.add_argument("--runs", type=int, default=3, help="Runs per engine in --bench mode (default: 3)")
    ap.add_argument("--idle-secs", type=int, default=60, help="Idle wait in seconds for stage 5 of --bench (default: 60)")
    args = ap.parse_args()

    exe = Path(args.exe).resolve()
    if not exe.is_file():
        raise SystemExit(f"exe not found: {exe}")

    prefix = "mdmail-servo-bench-" if args.bench else "mdmail-servo-desktop-"
    out = Path(args.out).resolve() if args.out else Path(tempfile.mkdtemp(prefix=prefix))
    out.mkdir(parents=True, exist_ok=True)
    print(f"Output folder: {out}", flush=True)

    if args.bench:
        return run_benchmark(exe, out, args.theme, args.runs, args.idle_secs, args.servo_only)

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

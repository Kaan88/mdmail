"""Smoke-test the packaged app, profile lock and macOS Launch Services delivery."""
import errno
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time


def send(port, command, timeout=2):
    with socket.create_connection(("127.0.0.1", port), timeout=timeout) as conn:
        conn.sendall((command + "\n").encode())
        with conn.makefile() as stream:
            return stream.readline().strip()


def wait_for_state(app, port, predicate, description, command="shell"):
    deadline = time.monotonic() + 40
    state = None
    while time.monotonic() < deadline and app.poll() is None:
        try:
            state = json.loads(send(port, command))
            if isinstance(state, dict) and predicate(state):
                return state
        except (OSError, ValueError):
            pass
        time.sleep(0.25)
    raise RuntimeError(f"mdmail did not reach {description} (exit status {app.poll()}, last {command}: {state})")


def open_startup_gate(app, gate):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline and app.poll() is None:
        try:
            return os.fdopen(os.open(gate, os.O_WRONLY | os.O_NONBLOCK), "w")
        except OSError as error:
            if error.errno != errno.ENXIO:
                raise
        time.sleep(0.05)
    raise RuntimeError("The primary never entered startup recovery")


def check_web_reader(app, port, scratch, *, enabled=True, macos=False):
    if send(port, "composer close") != "ok":
        raise RuntimeError("Could not close the handoff draft")
    wait_for_state(app, port, lambda s: s.get("composer") is None, "the closed handoff draft")
    fixture = Path(scratch) / "html-message.json"
    html = "<h2>Packaged web reader smoke test</h2><p>HTML reader fixture.</p>"
    if macos:
        html += "<p>Scroll the message body below the title search.</p>" * 60
    fixture.write_text(json.dumps({
        "htmlBody": [{"partId": "1", "type": "text/html"}],
        "bodyValues": {"1": {"value": html}},
    }), encoding="utf-8")
    for command in (f"reader-pref body-from {fixture}", "open 0"):
        reply = send(port, command)
        if not reply.startswith("ok"):
            raise RuntimeError(f"{command} returned {reply}")

    if not enabled:
        wait_for_state(app, port, lambda s: not s["html"] and not s["web"]["made"] and s["web"]["error"],
                       "the text-only reader fallback", command="reader")
        print("The packaged app opened the message in the text reader.")
        return

    def reader_shown(state):
        web = state["web"]
        return (state["html"] and web["shell"] and web["seq"] == web["revealed"]
                and web["seq"] > 0 and web["page_h"] and web["place"] == "Shown")

    wait_for_state(app, port, reader_shown, "a measured HTML message in its native child slot", command="reader")
    if macos:
        if send(port, "ctx at 8 100") != "ok":
            raise RuntimeError("Could not open the context menu outside the reader")
        wait_for_state(app, port, lambda s: s.get("menu_rect") is not None,
                       "the laid-out context menu", command="reader")
        for _ in range(5):
            state = json.loads(send(port, "reader"))
            mx, _, mw, _ = state["menu_rect"]
            if mx + mw > state["web"]["slot"][0] or not reader_shown(state) or state["web"]["covered"]:
                raise RuntimeError(f"The non-overlapping menu disturbed the web view: {state['web']}")
            time.sleep(0.05)
        send(port, "key Escape")
        wait_for_state(app, port, lambda s: s["menu"] is None, "the dismissed context menu", command="reader")
        print("The macOS HTML reader stayed shown under a non-overlapping context menu.")
        x, y, _, _ = state["web"]["slot"]
        if send(port, f"ctx at {x + 20} {y + 20}") != "ok":
            raise RuntimeError("Could not open the context menu over the reader")
        wait_for_state(app, port, lambda s: s["menu_rect"] is not None and s["web"]["place"] == "Parked",
                       "the reader parked under an overlapping context menu", command="reader")
        send(port, "key Escape")
        wait_for_state(app, port, reader_shown, "the reader restored after the overlapping menu", command="reader")
    if not send(port, "code-preview packaged smoke overlay").startswith("ok open=true"):
        raise RuntimeError("Could not open the reader overlay")
    wait_for_state(app, port, lambda s: s["web"]["place"] == "Parked", "the parked web view", command="reader")
    send(port, "code-preview cancel")
    wait_for_state(app, port, reader_shown, "the restored web view", command="reader")
    print("The packaged web view rendered and measured an HTML message, parked under an overlay and restored.")
    if macos:
        state = json.loads(send(port, "reader"))
        x, y, _, _ = state["web"]["slot"]
        if send(port, f"wheel {x + 20} {y + 20} 0 -360") != "ok":
            raise RuntimeError("Could not scroll the HTML reader")
        state = wait_for_state(app, port, lambda s: reader_shown(s) and s["web"]["slot"][1] < y - 20,
                               "the HTML body scrolled up to the reader's top", command="reader")
        sx, sy, sw, sh = state["search_rect"]
        if send(port, f"rclick {sx + sw - 45} {sy + sh / 2}") != "ok":
            raise RuntimeError("Could not right-click the title search field")
        state = wait_for_state(app, port, lambda s: s["first_search_edit_place"] is not None,
                               "the first frame with a laid-out search edit menu", command="reader")
        mx, my, mw, mh = state["search_edit_rect"]
        x, y, w, h = state["web"]["slot"]
        if not (mx < x + w and x < mx + mw and my < y + h and y < my + mh):
            raise RuntimeError(f"The title search edit menu {state['search_edit_rect']} missed the HTML slot {state['web']['slot']}")
        if state["first_search_edit_place"] != "Parked":
            raise RuntimeError(f"The HTML reader was {state['first_search_edit_place']} on the first frame of the search edit menu")
        send(port, "key Escape")
        wait_for_state(app, port, reader_shown, "the reader restored after the search edit menu", command="reader")
        print("The macOS HTML reader parked on the first frame of the overlapping title search edit menu.")


def check_pdf_pixels(app, port, scratch):
    from PIL import Image

    fixture = Path(scratch) / "coloured.pdf"
    paint = b"0.84 0.10 0.71 rg 0 0 300 300 re f\n"
    objects = (
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>",
        f"<< /Length {len(paint)} >>\nstream\n".encode() + paint + b"endstream",
    )
    pdf = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for number, obj in enumerate(objects, 1):
        offsets.append(len(pdf))
        pdf.extend(f"{number} 0 obj\n".encode() + obj + b"\nendobj\n")
    xref = len(pdf)
    pdf.extend(f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode())
    for offset in offsets[1:]:
        pdf.extend(f"{offset:010d} 00000 n \n".encode())
    pdf.extend(f"trailer\n<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    fixture.write_bytes(pdf)
    if send(port, f"files preview fixture {fixture}") != "ok":
        raise RuntimeError("The packaged app could not open the PDF colour fixture.")
    wait_for_state(app, port, lambda s: s["web_loaded"] and s["placement"] == "Shown",
                   "the PDF colour fixture", command="files preview loaded")
    shot = Path(scratch) / "pdf.png"
    for _ in range(8):
        if send(port, f"screenshot {shot}", timeout=8).startswith("ok"):
            with Image.open(shot) as image:
                count = sum(r > 150 and g < 55 and b > 125 for r, g, b in image.convert("RGB").getdata())
                if count > 100:
                    return
        time.sleep(0.25)
    raise RuntimeError("The PDF navigation completed but WebKitGTK did not paint the PDF fixture.")


def check_file_preview(app, port, scratch, *, macos):
    send(port, "files open")
    if not macos:
        html = Path(scratch) / "preview.html"
        html.write_text("<p>Packaged HTML file preview</p>", encoding="utf-8")
        reply = send(port, f"files preview fixture {html}")
        if not reply.startswith("ok"):
            raise RuntimeError(f"Could not open the HTML file preview: {reply}")
        wait_for_state(app, port, lambda s: s["web_loaded"] and s["placement"] == "Shown",
                       "the HTML file loaded in WebKitGTK", command="files preview loaded")
        send(port, "files preview close")
        print("The packaged AppImage opened an HTML file in WebKitGTK.")

    rows = send(port, "files rows").split(" | ")
    pdf = next((row.split(" ", 1)[0] for row in rows if row.endswith(".pdf")), None)
    if pdf is None:
        raise RuntimeError(f"No PDF in the demo files: {rows}")
    for command in (f"files select {pdf}", "files activate"):
        reply = send(port, command)
        if not reply.startswith("ok"):
            raise RuntimeError(f"{command} returned {reply}")
    if macos:
        wait_for_state(app, port, lambda s: s["web_loaded"] and s["placement"] == "Shown",
                       "a PDF loaded into the preview slot", command="files preview loaded")
        print("The packaged WKWebView loaded the demo PDF into the Files preview slot.")
    else:
        state = json.loads(send(port, "files preview state"))
        if state["web"]:
            wait_for_state(app, port, lambda s: s["web_loaded"] and s["placement"] == "Shown",
                           "a PDF loaded into WebKitGTK", command="files preview loaded")
            check_pdf_pixels(app, port, scratch)
            print("The packaged AppImage rendered an inline PDF in WebKitGTK.")
        elif state["kind"] == "pdf" and "cannot display PDF files inline" in (state["web_error"] or ""):
            print("The system WebKitGTK has no inline PDF support. The preview offers Download.")
        else:
            raise RuntimeError(f"The PDF did not load or use its fallback: {state}")
    send(port, "files preview close")


def check_cli_handoff(binary, env, macos, *, web=True):
    port = reserve_port()
    with tempfile.TemporaryDirectory() as scratch:
        home = Path(scratch)
        if macos:
            config = home / "Library/Application Support/mdmail"
        else:
            config = home / ".config/mdmail"
        env = dict(env, HOME=scratch, XDG_CONFIG_HOME=str(config.parent), MDMAIL_AUTOMATION_PORT=str(port))
        if not macos:
            env["MDMAIL_SHOTS_DIR"] = scratch
        profile = config / "profiles" / env["MDMAIL_PROFILE"]
        profile.mkdir(parents=True)
        # Recovery reads this journal before UI startup. The FIFO holds it there
        # until the secondary has finished, without a production test hook.
        gate = profile / "legacy-backup-pending.json"
        os.mkfifo(gate)
        duplicate = {key: value for key, value in env.items() if key not in ("MDMAIL_AUTOMATION", "MDMAIL_DEMO")}
        # This is a private test profile. Let normal launches exercise their
        # production endpoint lookup against the demo's port-scoped listener.
        (profile / "instance.json").symlink_to(f"instance-{port}.json")

        def relaunch(*args):
            result = subprocess.run([*binary, *args], env=duplicate, capture_output=True, text=True, timeout=15)
            if result.returncode or result.stderr:
                raise RuntimeError(f"The secondary launch failed ({result.returncode}): {result.stderr}")

        with subprocess.Popen(binary, env=env) as app:
            try:
                with open_startup_gate(app, gate) as journal:
                    relaunch("mailto:ci@example.invalid?subject=CI%20early%20handoff")
                    journal.write('{"backup":"legacy-backup-2000-01-01","items":[]}')
                wait_for_state(app, port, lambda s: (s.get("composer") or {}).get("subject") == "CI early handoff",
                               "the draft handed off before the window existed")

                if send(port, "close-to-tray on") != "ok" or send(port, "window close") != "ok":
                    raise RuntimeError("Could not put the demo in the tray")
                wait_for_state(app, port, lambda s: s.get("hidden") is True, "a hidden window", command="desk")
                relaunch("--autostart")
                if not json.loads(send(port, "desk"))["hidden"]:
                    raise RuntimeError("A duplicate login launch showed the window")
                relaunch()
                wait_for_state(app, port, lambda s: s.get("hidden") is False, "the window shown by a relaunch", command="desk")
                check_web_reader(app, port, scratch, enabled=web, macos=macos)
                if web:
                    check_file_preview(app, port, scratch, macos=macos)
                if macos:
                    check_mac_chrome(app, port)
                if send(port, "tray quit") != "ok" or app.wait(timeout=20) != 0:
                    raise RuntimeError("The handoff demo did not shut down cleanly")
            finally:
                if app.poll() is None:
                    app.kill()


def check_mac_chrome(app, port):
    wait_for_state(app, port, lambda s: s["title_inset"] > 0 and not s["fullscreen"],
                   "the windowed traffic-light inset", command="window chrome")
    if send(port, "window fullscreen") != "ok":
        raise RuntimeError("Could not enter macOS full screen")
    wait_for_state(app, port, lambda s: s["fullscreen"] and s["title_inset"] == 0,
                   "the full-screen title without traffic lights", command="window chrome")
    if send(port, "window exit-fullscreen") != "ok":
        raise RuntimeError("Could not exit macOS full screen")
    wait_for_state(app, port, lambda s: s["title_inset"] > 0 and not s["fullscreen"],
                   "the restored traffic-light inset", command="window chrome")
    print("The macOS title inset followed the transition into and out of full screen.")


def check_mac_links(app, port, bundle):
    wait_for_state(app, port, lambda s: (s.get("composer") or {}).get("subject") == "CI cold open", "the cold-launch draft")
    with tempfile.TemporaryDirectory() as scratch:
        event = Path(scratch) / "event.ics"
        event.write_text("BEGIN:VCALENDAR\nVERSION:2.0\nEND:VCALENDAR\n", encoding="ascii")
        # Leave the draft open so these launches wait in the normal mail/calendar queue.
        for index, target in enumerate(("webcal://example.invalid/a", "webcals://example.invalid/b", str(event)), 1):
            subprocess.run(["/usr/bin/open", "-g", "-a", str(bundle), target], check=True, timeout=10)
            wait_for_state(app, port, lambda s: s.get("pending_launches") == index, f"queued warm launch {index}")


def reserve_port():
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        return reservation.getsockname()[1]


def main():
    port = reserve_port()
    env = dict(os.environ, MDMAIL_AUTOMATION="1", MDMAIL_DEMO="1",
               MDMAIL_PROFILE=f"ci-desktop-{port}", MDMAIL_AUTOMATION_PORT=str(port))
    if sys.argv[1] == "--linux-text":
        check_cli_handoff(sys.argv[2:], env, False, web=False)
        return
    bundle = Path(sys.argv[2]).resolve() if sys.argv[1] == "--macos-bundle" else None
    if bundle:
        binary = [str(bundle / "Contents/MacOS/mdmail")]
        launch = ["/usr/bin/open", "-g", "-W", "-n", "-a", str(bundle)]
        for key in ("MDMAIL_AUTOMATION", "MDMAIL_DEMO", "MDMAIL_PROFILE", "MDMAIL_AUTOMATION_PORT"):
            launch += ["--env", f"{key}={env[key]}"]
        launch += ["mailto:ci@example.invalid?subject=CI%20cold%20open"]
    else:
        binary = launch = sys.argv[1:]

    check_cli_handoff(binary, env, bundle is not None)
    if not bundle:
        check_cli_handoff(binary, dict(env, GDK_BACKEND="wayland"), False, web=False)
    with subprocess.Popen(launch, env=env) as app:
        try:
            wait_for_state(app, port, lambda state: state.get("session") == "demo", "the demo")
            duplicate = dict(env)
            duplicate.pop("MDMAIL_AUTOMATION")
            duplicate.pop("MDMAIL_DEMO")
            result = subprocess.run(binary, env=duplicate, capture_output=True, text=True, timeout=15)
            if result.returncode or "already running for this profile" not in result.stderr:
                raise RuntimeError(f"The profile lock did not exclude the second launch: {result.stderr}")
            if bundle:
                check_mac_links(app, port, bundle)
            if send(port, "tray quit") != "ok" or app.wait(timeout=20) != 0:
                raise RuntimeError("mdmail did not shut down cleanly")
        finally:
            if app.poll() is None:
                if bundle:
                    try:
                        send(port, "tray quit")
                        app.wait(timeout=5)
                    except (OSError, subprocess.TimeoutExpired):
                        pass
                if app.poll() is None:
                    app.kill()
    print("The packaged demo accepted a pre-window link, showed on interactive relaunch, stayed hidden on login relaunch and quit cleanly.")


if __name__ == "__main__":
    main()

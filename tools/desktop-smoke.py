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


def send(port, command):
    with socket.create_connection(("127.0.0.1", port), timeout=2) as conn:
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
                return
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


def check_mac_web(app, port, scratch):
    if send(port, "composer close") != "ok":
        raise RuntimeError("Could not close the handoff draft")
    wait_for_state(app, port, lambda s: s.get("composer") is None, "the closed handoff draft")
    fixture = Path(scratch) / "html-message.json"
    fixture.write_text(json.dumps({
        "htmlBody": [{"partId": "1", "type": "text/html"}],
        "bodyValues": {"1": {"value": "<h2>Packaged WKWebView smoke test</h2><p>HTML reader fixture.</p>"}},
    }), encoding="utf-8")
    for command in (f"reader-pref body-from {fixture}", "open 0"):
        reply = send(port, command)
        if not reply.startswith("ok"):
            raise RuntimeError(f"{command} returned {reply}")

    def reader_shown(state):
        web = state["web"]
        return (state["html"] and web["shell"] and web["seq"] == web["revealed"]
                and web["seq"] > 0 and web["page_h"] and web["place"] == "Shown")

    wait_for_state(app, port, reader_shown, "a measured HTML message in its WKWebView slot", command="reader")
    if not send(port, "code-preview macOS smoke overlay").startswith("ok open=true"):
        raise RuntimeError("Could not open the reader overlay")
    wait_for_state(app, port, lambda s: s["web"]["place"] == "Parked", "the parked WKWebView", command="reader")
    send(port, "code-preview cancel")
    wait_for_state(app, port, reader_shown, "the restored WKWebView", command="reader")
    print("The packaged WKWebView rendered and measured an HTML message, parked under an overlay and restored.")

    send(port, "files open")
    rows = send(port, "files rows").split(" | ")
    pdf = next((row.split(" ", 1)[0] for row in rows if row.endswith(".pdf")), None)
    if pdf is None:
        raise RuntimeError(f"No PDF in the demo files: {rows}")
    for command in (f"files select {pdf}", "files activate"):
        reply = send(port, command)
        if not reply.startswith("ok"):
            raise RuntimeError(f"{command} returned {reply}")
    wait_for_state(app, port, lambda s: s["web_loaded"] and s["placement"] == "Shown",
                   "a PDF loaded into the preview slot", command="files preview loaded")
    send(port, "files preview close")
    print("The packaged WKWebView loaded the demo PDF into the Files preview slot.")


def check_cli_handoff(binary, env, macos):
    port = reserve_port()
    with tempfile.TemporaryDirectory() as scratch:
        home = Path(scratch)
        if macos:
            config = home / "Library/Application Support/mdmail"
        else:
            config = home / ".config/mdmail"
        env = dict(env, HOME=scratch, XDG_CONFIG_HOME=str(config.parent), MDMAIL_AUTOMATION_PORT=str(port))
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
                if macos:
                    check_mac_web(app, port, scratch)
                if send(port, "tray quit") != "ok" or app.wait(timeout=20) != 0:
                    raise RuntimeError("The handoff demo did not shut down cleanly")
            finally:
                if app.poll() is None:
                    app.kill()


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

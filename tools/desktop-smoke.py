"""Smoke-test the packaged app, profile lock and macOS Launch Services delivery."""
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


def wait_for_state(app, port, predicate, description):
    deadline = time.monotonic() + 40
    while time.monotonic() < deadline and app.poll() is None:
        try:
            state = json.loads(send(port, "shell"))
            if isinstance(state, dict) and predicate(state):
                return
        except (OSError, ValueError):
            pass
        time.sleep(0.25)
    raise RuntimeError(f"mdmail did not reach {description} (exit status {app.poll()})")


def check_mac_links(app, port, bundle):
    wait_for_state(app, port, lambda s: (s.get("composer") or {}).get("subject") == "CI cold open", "the cold-launch draft")
    with tempfile.TemporaryDirectory() as scratch:
        event = Path(scratch) / "event.ics"
        event.write_text("BEGIN:VCALENDAR\nVERSION:2.0\nEND:VCALENDAR\n", encoding="ascii")
        # Leave the draft open so these launches wait in the normal mail/calendar queue.
        for index, target in enumerate(("webcal://example.invalid/a", "webcals://example.invalid/b", str(event)), 1):
            subprocess.run(["/usr/bin/open", "-g", "-a", str(bundle), target], check=True, timeout=10)
            wait_for_state(app, port, lambda s: s.get("pending_launches") == index, f"queued warm launch {index}")


def main():
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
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
    print("The packaged demo answered its event loop probe, excluded a duplicate profile and quit cleanly.")


if __name__ == "__main__":
    main()

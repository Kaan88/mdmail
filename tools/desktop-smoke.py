"""Launch a packaged demo on a CI desktop and ask its event loop for a reply."""
import json
import os
import socket
import subprocess
import sys
import time


def send(port, command):
    with socket.create_connection(("127.0.0.1", port), timeout=2) as conn:
        conn.sendall((command + "\n").encode())
        with conn.makefile() as stream:
            return stream.readline().strip()


def main():
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    env = dict(os.environ, MDMAIL_AUTOMATION="1", MDMAIL_DEMO="1",
               MDMAIL_PROFILE="ci-desktop", MDMAIL_AUTOMATION_PORT=str(port))
    with subprocess.Popen(sys.argv[1:], env=env) as app:
        try:
            deadline = time.monotonic() + 40
            while time.monotonic() < deadline and app.poll() is None:
                try:
                    reply = send(port, "shell")
                    if reply and isinstance(json.loads(reply), dict):
                        break
                except (OSError, ValueError):
                    pass
                time.sleep(0.25)
            else:
                raise RuntimeError(f"mdmail's event loop did not respond (exit status {app.poll()})")
            if send(port, "tray quit") != "ok" or app.wait(timeout=15) != 0:
                raise RuntimeError("mdmail did not shut down cleanly")
        finally:
            if app.poll() is None:
                app.kill()
    print("The packaged demo answered its event loop probe and quit cleanly.")


if __name__ == "__main__":
    main()

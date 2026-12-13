"""Capture quick triage and Reduce motion using the demo's controlled row-action clock."""
import argparse
import json
from pathlib import Path

from PIL import Image

from mockshot import App, free_port


DELIA = "a0-inbox-m2"


def capture(exe, root, phase, theme):
    app = App(exe, root, free_port(9240), "mail-pointer-round-seven", private_desktop=True)

    def send(line):
        answer = app.send(line)
        assert not answer.startswith(("error", "usage", "refused", "timeout", "no ")), (line, answer)
        return answer

    def state(line):
        return json.loads(send(line))

    def shot(name):
        path = root / f"{name}-{phase}-{theme}.png"
        send(f"screenshot {path}")
        assert path.is_file(), path
        return path

    def fresh_inbox():
        send("folder a0-archive")
        send("folder a0-inbox")
        send("hover 680 100")
        send("sleep 0.3")
        return next(row for row in state("list-rows") if row["id"] == DELIA)

    def motion(choice):
        send("settings tab accessibility")
        send(f"settings set reduceMotion {choice}")
        rows = send("settings rows")
        assert f"select reduceMotion {('System', 'On', 'Off')[choice]} Reduce motion" in rows, rows
        send("settings close")

    try:
        send("resize 1280 800")
        shell = state("shell")
        assert shell["size"] == [1280, 800] and shell["scale"] == 1 and shell["background"], shell
        send("theme " + theme)
        send("settings tab appearance")
        send("settings set density 3")
        send("settings close")
        send("settings tab message_list")
        send("settings set hoverActionsMode 1")
        send("settings set hoverActionsCorner 1")
        send("settings close")
        send("reader-pref showRowActionButton off")
        motion(2)

        for action, offset, initial, expected in [
            ("Star", 113, "unread!", "star"),
            ("Mark-unread", 141, "read!", "unread"),
        ]:
            row = fresh_inbox()
            send(f"act-row {initial} {DELIA}")
            unread = state("reader")["inbox_unread"]
            send("row-action-clock start")
            send(f"hover {row['x'] + 214} {row['y'] + 48}")
            settle = root / "settle.png"
            send(f"screenshot {settle}")
            x, y = row["x"] + offset, row["y"] + 23.5
            send(f"hover {x} {y}")
            send("row-action-clock 240")
            shot(f"PR65-24-{action}-aim")
            send(f"click {x} {y}")
            send("sleep 0.35")
            shot(f"PR65-24-{action}-result")
            reader = state("reader")
            if phase == "after":
                assert state("shell")["reader_id"] is None
                assert reader["last"].startswith(f"{expected} {DELIA} "), reader["last"]
                assert reader["inbox_unread"] == unread + (action == "Mark-unread"), reader["inbox_unread"]
            else:
                assert state("shell")["reader_id"] == DELIA

        for name, choice in [("reduce-motion", 1), ("standard-motion", 2)]:
            motion(choice)
            row = fresh_inbox()
            send("row-action-clock start")
            delete = next(button for button in state(f"list-controls {DELIA}")["buttons"] if button["action"] == "Delete")
            x, y = delete["x"], delete["y"]
            send(f"hover {x} {y}")
            send(f"screenshot {root / 'settle.png'}")
            send("sleep 0.2")
            images = {}
            previous = 0
            for ms in (0, 120, 240, 300):
                if ms > previous:
                    send(f"row-action-clock {ms - previous}")
                path = shot(f"PR65-25-{name}-{ms}ms")
                with Image.open(path) as image:
                    rect = (round(x - 9), round(y - 8), round(x + 9), round(y + 8))
                    images[ms] = image.crop(rect).convert("RGB").tobytes()
                previous = ms
            if phase == "after" and choice == 1:
                assert images[0] == images[120] == images[240] != images[300], (theme, name)
            else:
                assert len(set(images.values())) == 4, (phase, theme, name)
    finally:
        app.close()
        assert not app.foreground, app.foreground


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("phase", choices=("before", "after"))
    args = parser.parse_args()
    for theme in ("light", "dark"):
        capture(args.exe.resolve(), args.out.resolve(), args.phase, theme)

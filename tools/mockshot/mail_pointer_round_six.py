"""Capture round-six mail pointer behavior using the demo's controlled action clock."""
import argparse
import json
from pathlib import Path

from PIL import Image, ImageChops

from mockshot import App, free_port


DELIA = "a0-inbox-m2"


def capture(exe, root, phase, theme):
    app = App(exe, root, free_port(9220), "mail-pointer-round-six", private_desktop=True)

    def send(line):
        answer = app.send(line)
        assert not answer.startswith(("error", "usage", "refused", "timeout", "no ")), (line, answer)
        return answer

    def state(line):
        return json.loads(send(line))

    def row():
        return next(item for item in state("list-rows") if item["id"] == DELIA)

    def shot(name):
        path = root / f"{name}-{phase}-{theme}.png"
        send(f"screenshot {path}")
        assert path.is_file(), path
        return path

    def configure(density):
        send("settings tab appearance")
        send(f"settings set density {density}")
        send("settings close")
        send("settings tab message_list")
        send("settings set hoverActionsMode 1")
        send("settings set hoverActionsCorner 1")
        send("settings set hoverAction:spam on")
        send("settings close")
        send("theme " + theme)
        send("folder a0-inbox")
        send("hover 680 100")
        send("sleep 0.35")

    try:
        send("resize 1280 800")
        shell = state("shell")
        assert shell["size"] == [1280, 800] and shell["scale"] == 1 and shell["background"], shell
        configure(0)
        send("pane off")
        send("row-action-clock start")
        msg = row()
        send(f"hover {msg['x'] + 33} {msg['y'] + msg['h'] / 2}")
        frames = {}
        prior = 0
        for ms in (0, 120, 299, 300, 500):
            if ms != prior:
                send(f"row-action-clock {ms - prior}")
            frames[ms] = shot(f"PR65-21-{ms}ms")
            prior = ms
        clip = (int(msg["x"] + 20), int(msg["y"] + 2), int(msg["x"] + 46), int(msg["y"] + msg["h"] - 2))
        with Image.open(frames[500]) as armed:
            for ms in (120, 299, 300):
                with Image.open(frames[ms]) as screenshot:
                    differs = ImageChops.difference(screenshot.crop(clip).convert("RGB"), armed.crop(clip).convert("RGB")).getbbox()
                    assert bool(differs) == (phase == "after" and ms < 300), (phase, theme, ms, differs)

        send("pane right")
        configure(0)
        msg = row()
        y = msg["y"] + msg["h"] / 2
        send(f"click {msg['x'] + 185} {y}")
        send("key Ctrl+A")
        initial = state("shell")["selected"]
        assert len(initial) == 50, initial
        x = msg["x"] + 13
        send(f"click {x} {y}")
        send("sleep 0.3")
        unchecked = state("shell")
        assert len(unchecked["selected"]) == 49 and DELIA not in unchecked["selected"], unchecked
        shot("PR65-22-after-uncheck")
        send(f"click {x} {y}")
        send("sleep 0.3")
        checked = state("shell")
        assert checked["selected"] == (initial if phase == "after" else [DELIA]), checked
        shot("PR65-22-click-again")

        configure(3)
        send("row-action-clock start")
        msg = row()
        x, y = msg["x"] + 113, msg["y"] + 23
        send(f"hover {x} {y}")
        settle = root / "settle.png"
        send(f"screenshot {settle}")
        send("row-action-clock 40")
        send(f"click {x} {y}")
        send("sleep 0.25")
        shot("PR65-23-click-40ms")
        assert (state("shell")["reader_id"] == DELIA) == (phase == "after")
        if phase == "before":
            assert state("reader")["last"].startswith(f"star {DELIA}")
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

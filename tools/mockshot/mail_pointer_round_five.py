"""Capture the round-five mail pointer regressions on a private demo desktop."""
import argparse
import json
from pathlib import Path
import time

from mockshot import App, free_port


DELIA = "a0-inbox-m2"


def capture(exe, out, phase, theme):
    app = App(exe, out, free_port(9200), "mail-pointer-round-five", private_desktop=True)
    observed = {}

    def send(line):
        answer = app.send(line)
        if answer.startswith(("usage", "error", "refused", "no ", "timeout")):
            raise RuntimeError(f"{line}: {answer}")
        return answer

    def state(line):
        return json.loads(send(line))

    def row():
        return next(item for item in state("list-rows") if item["id"] == DELIA)

    def shot(name):
        path = out / f"{name}-{phase}-{theme}.png"
        send(f"screenshot {path}")
        assert path.is_file(), path

    def setup(persistent=False, tag=False):
        send("settings tab appearance")
        send("settings set density 0")
        send("settings close")
        send("settings tab message_list")
        send("settings set hoverActionsMode 1")
        send("settings set hoverActionsCorner 1")
        send(f"settings set hoverAction:tag {'on' if tag else 'off'}")
        send("settings close")
        send(f"reader-pref showRowActionButton {'on' if persistent else 'off'}")
        send("theme " + theme)
        send("folder a0-inbox")
        send("hover 680 100")
        send("sleep 0.35")

    def click(x, y):
        send(f"click {x} {y}")

    def timed_click(x, y, ms):
        send(f"hover {x} {y}")
        start = time.perf_counter()
        time.sleep(ms / 1000)
        observed[f"{ms}ms"] = {"wait_ms": round((time.perf_counter() - start) * 1000, 1)}
        click(x, y)
        observed[f"{ms}ms"].update(present=any(item["id"] == DELIA for item in state("list-rows")),
                                  reader=state("shell")["reader_id"], last=state("reader")["last"])

    try:
        send("resize 1280 800")
        shell = state("shell")
        assert shell["size"] == [1280, 800] and shell["scale"] == 1 and shell["background"], shell
        setup()
        msg = row()
        x, y = msg["x"] + 33, msg["y"] + msg["h"] / 2
        shot("PR65-17-idle")
        send(f"hover {x} {y}")
        shot("PR65-17-revealed")
        send("hover 680 100")
        send("sleep 0.2")
        timed_click(x, y, 40)
        send("sleep 0.2")
        shot("PR65-17-click-40ms")
        assert observed["40ms"]["present"] == (phase == "after"), observed
        if phase == "after":
            assert observed["40ms"]["reader"] == DELIA, observed
        else:
            send("undo")
        setup()
        msg = row()
        timed_click(msg["x"] + 33, msg["y"] + msg["h"] / 2, 380)
        assert not observed["380ms"]["present"], observed
        send("sleep 0.2")
        shot("PR65-17-click-380ms")
        send("undo")

        setup()
        msg = row()
        click(msg["x"] + 180, msg["y"] + msg["h"] / 2)
        send("key Ctrl+A")
        send("hover 680 100")
        initial = state("shell")["selected"]
        assert len(initial) == 50, initial
        shot("PR65-18-50-checks")
        msg = row()
        click(msg["x"] + 13, msg["y"] + msg["h"] / 2)
        send("sleep 0.25")
        shot("PR65-18-uncheck")
        selected = state("shell")["selected"]
        observed["uncheck"] = {"initial": len(initial), "remaining": len(selected)}
        assert selected == ([DELIA] if phase == "before" else [key for key in initial if key != DELIA]), selected

        setup(persistent=True)
        shot("PR65-19-idle-status")

        setup(persistent=True, tag=True)
        send("pane off")
        msg = row()
        x, y = msg["x"] + 145, msg["y"] + msg["h"] / 2
        send(f"hover {x} {y}")
        shot("PR65-20-tag-button")
        click(x, y)
        send("sleep 0.2")
        shot("PR65-20-tag-picker")
        labels = state("reader")["menu"] or []
        assert any(label.startswith("Manage tags") for label in labels), labels
    finally:
        app.close()
        assert not app.foreground, app.foreground
        (out / f"{phase}-{theme}.json").write_text(json.dumps(observed, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("phase", choices=("before", "after"))
    args = parser.parse_args()
    for theme in ("light", "dark"):
        capture(args.exe.resolve(), args.out.resolve(), args.phase, theme)

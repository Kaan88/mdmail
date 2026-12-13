"""Capture PR #65 round-four scenarios on an isolated demo desktop."""
import argparse
import json
from pathlib import Path

from mockshot import App, free_port


DELIA = "a0-inbox-m2"
THREAD = "a0-inbox-m3"
DIGEST = "a0-inbox-m0"


def capture(exe, out, phase, theme):
    port = free_port(9190)
    app = App(exe, out, port, "mail-pointer-round-four", private_desktop=True)
    observations = {}

    def send(line):
        answer = app.send(line)
        if answer.startswith(("usage", "error", "refused", "no ", "timeout")):
            raise RuntimeError(f"{line}: {answer}")
        return answer

    def state(line):
        return json.loads(send(line))

    def row(message):
        return next(item for item in state("list-rows") if item["id"] == message)

    def shot(name):
        path = out / f"{name}-{phase}-{theme}.png"
        send(f"screenshot {path}")
        assert path.is_file(), path

    def setup(density, corner=None, more=False):
        send("settings tab appearance")
        send(f"settings set density {density}")
        send("settings close")
        send("settings tab message_list")
        send(f"settings set hoverActionsMode {int(corner is not None)}")
        if corner is not None:
            send(f"settings set hoverActionsCorner {corner}")
        send("settings close")
        send(f"reader-pref showRowActionButton {'on' if more else 'off'}")
        send("theme " + theme)
        send("folder a0-inbox")
        send("hover 680 100")
        send("sleep 0.25")

    def avatar(message):
        m = row(message)
        send(f"click {m['x'] + 36} {m['y'] + 27}")

    try:
        send("resize 1280 800")
        shell = state("shell")
        assert shell["size"] == [1280, 800] and shell["scale"] == 1 and shell["background"], shell
        for label, density, corner, dx, dy, avatar_click in [
            ("comfortable-avatar", 3, 1, 36, 27, True),
            ("comfortable-sender", 3, 1, 114, 23, False),
            ("regular-avatar", 2, 1, 36, 26, True),
            ("compact-right", 1, 0, 295, 16, False),
            ("extra-compact-inline", 0, None, 295, 13, False),
        ]:
            setup(density, corner)
            m = row(DELIA)
            send(f"click {m['x'] + dx} {m['y'] + dy}")
            send("sleep 0.25")
            shot("PR65-13-" + label)
            present = any(item["id"] == DELIA for item in state("list-rows"))
            shell = state("shell")
            observations[label] = {"inbox": present, "selected": shell["selected"], "reader": shell["reader_id"]}
            if phase == "before":
                assert not present, (label, observations[label])
                send("undo")
            else:
                assert present and shell["selected"] == [DELIA], (label, observations[label])
                assert shell["reader_id"] == (None if avatar_click else DELIA), (label, observations[label])

        for label, density in [("compact-left", 1), ("extra-compact-left", 0)]:
            setup(density, 1)
            shot("PR65-14-" + label + "-idle")
            m = row(DELIA)
            send(f"hover {m['x'] + 160} {m['y'] + m['h'] / 2}")
            shot("PR65-14-" + label + "-hover")

        setup(2)
        send("act read! a0-inbox-m4 a0-inbox-m5")
        send(f"open {THREAD}")
        send("thread all")
        send("sleep 0.5")
        send("wheel 1000 400 0 2000")
        send("sleep 0.25")
        conv = state("reader")["conv"]
        first = conv["cards"][0]
        send(f"click {conv['viewport'][0] + 192} {first['screen'][0] + 42}")
        send("sleep 0.3")
        send("wheel 1000 400 0 -145")
        send("sleep 0.25")
        avatar(DIGEST)
        shot("PR65-15-one-check")
        before = state("reader")["conv"]
        avatar(DELIA)
        assert state("shell")["reader"] == "2 selected"
        avatar(DELIA)
        send("sleep 0.55")
        shot("PR65-15-restored")
        after = state("reader")["conv"]
        observations["thread"] = {label: {"scroll": conv["scroll"], "expanded": [k["open"] for k in conv["cards"]]}
                                  for label, conv in [("before checks", before), ("after checks", after)]}
        assert state("shell")["selected"] == [DIGEST]
        if phase == "after":
            assert all(card["open"] for card in after["cards"])
            assert after["cards"][0]["details"][0]
            assert abs(after["scroll"] - before["scroll"]) <= 1.0, observations["thread"]
        else:
            assert not after["cards"][0]["open"] and after["scroll"] != before["scroll"], observations["thread"]

        setup(0, 1, more=True)
        m = row(DELIA)
        send(f"click {m['x'] + 155} {m['y'] + m['h'] / 2}")
        send("hover 680 100")
        for _ in range(35):
            if state("shell")["focus"] == "RowActions":
                break
            send("key tab")
        assert state("shell")["focus"] == "RowActions"
        shot("PR65-16-keyboard-focus")
        send("sleep 0.32")
        send(f"click {m['x'] + 33} {m['y'] + m['h'] / 2}")
        shot("PR65-16-keyboard-click")
        present = any(item["id"] == DELIA for item in state("list-rows"))
        observations["keyboard-delete"] = {"inbox": present}
        assert present == (phase == "before"), observations["keyboard-delete"]
    finally:
        app.close()
        assert not app.foreground, app.foreground
        (out / f"{phase}-{theme}.json").write_text(json.dumps(observations, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("phase", choices=("before", "after"))
    args = parser.parse_args()
    for theme in ("light", "dark"):
        capture(args.exe.resolve(), args.out.resolve(), args.phase, theme)

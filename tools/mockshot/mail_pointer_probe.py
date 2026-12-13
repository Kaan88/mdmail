"""Exercise the mail pointer review findings against a fresh Windows demo."""
import argparse
import json
from pathlib import Path
import time

from mockshot import App, free_port


def run(exe, out, theme, phase):
    out.mkdir(parents=True, exist_ok=True)
    app = App(exe, out, free_port(9100 if phase == "before" else 9110), "mail-pointer", private_desktop=True)
    failures = []

    def send(command):
        result = app.send(command)
        if result.startswith(("usage", "error", "refused", "no ", "timeout")):
            raise RuntimeError(f"{command}: {result}")
        return result

    def state(command):
        return json.loads(send(command))

    def point(row, command, x=None):
        send(f"{command} {x if x is not None else row['x'] + 65} {row['y'] + row['h'] / 2}")

    def row(label):
        return next(row for row in state("tree") if row["label"] == label)

    def mail(suffix):
        return next(row for row in state("list-rows") if row["id"].endswith(suffix))

    def shot(finding, suffix=""):
        path = out / f"{finding}-{phase}-{theme}{suffix}.png"
        send(f"screenshot {path}")
        assert path.is_file(), path

    def resize(width, height):
        send(f"resize {width} {height}")
        shell = state("shell")
        assert shell["size"] == [width, height] and shell["scale"] == 1 and shell["background"], shell

    def expect(name, condition):
        print(f"{theme} {name}: {'PASS' if condition else 'FAIL'}", flush=True)
        if not condition:
            failures.append(name)

    def open_mail(suffix):
        send(f"open {mail(suffix)['r']}")
        time.sleep(0.45)

    def prefs(page, **values):
        send(f"settings tab {page}")
        for key, value in values.items():
            send(f"settings set {key} {value}")
        send("settings close")
        send(f"theme {theme}")
        time.sleep(0.25)

    try:
        resize(1280, 800)
        send(f"theme {theme}")
        unread = state("reader")["inbox_unread"]
        invitation = mail("-m2")
        point(invitation, "down")
        point(row("Archive"), "hover")
        time.sleep(0.65)
        shot("MAIL-2")
        during = state("reader")
        assert state("drag-state")["dragging"]
        send("key Escape")
        cancelled = state("reader")
        expect("drag_and_cancel_leave_the_unread_message_closed",
               during["id"] is None and cancelled["id"] is None
               and during["inbox_unread"] == cancelled["inbox_unread"] == unread)
        point(invitation, "click")
        assert state("reader")["id"] == invitation["id"]

        # Approach a collapsed parent, then hold the pointer at the bottom of the tree.
        point(row("Projects"), "click", x=72)
        assert all(r["label"] != "Q3 report" for r in state("tree"))
        project = row("Projects")
        point(mail("-m0"), "down")
        point(project, "hover")
        time.sleep(0.2)
        point(row("Receipts"), "hover")
        time.sleep(0.75)
        assert all(r["label"] != "Q3 report" for r in state("tree")), "dwell was not cancelled"
        point(project, "hover")
        time.sleep(0.85)
        shot("MAIL-11", "-parent")
        expanded = any(r["label"] == "Q3 report" for r in state("tree"))
        if expanded:
            point(row("Q3 report"), "hover")
            assert "a0-q3" in state("drag-state")["target"]
        old_y = state("tree")[0]["y"]
        send("hover 140 704")
        old_target = state("drag-state")["target"]
        time.sleep(1.2)
        shot("MAIL-11", "-edge")
        expect("mail_drag_expands_parents_and_scrolls_at_the_tree_edge",
               expanded and state("tree")[0]["y"] < old_y and state("drag-state")["target"] != old_target)
        send("key Escape")

        send("folder a0-inbox")
        resize(840, 620)
        open_mail("-m1")
        shot("MAIL-6")
        banners = {b["key"]: b for b in state("reader")["banners"]}
        expect("narrow_security_banners_put_explanations_in_the_wrapping_body",
               len(banners["spam"]["title"]) < 28 and bool(banners["spam"]["message"])
               and "links are turned off" in banners["phish"]["message"].lower())

        resize(1280, 800)
        open_mail("-m3")
        send("reader thread all")
        time.sleep(0.5)
        conv = state("reader")["conv"]
        assert len(conv["cards"]) == 3 and all(card["open"] for card in conv["cards"])
        if phase == "before":
            shot("MAIL-9")
        # The first expanded fixture card has short recipient names.
        first = conv["cards"][0]
        send(f"click {conv['viewport'][0] + 192} {first['screen'][0] + 42}")
        time.sleep(0.35)
        if phase == "after":
            shot("MAIL-9")
        details = state("reader")["conv"]["cards"]
        expect("earlier_card_details_expand_in_place",
               details[0]["open"] and details[0]["screen"][0] == first["screen"][0]
               and details[1]["screen"][0] > conv["cards"][1]["screen"][0] + 120
               and details[1]["screen"][1] - details[1]["screen"][0]
               == conv["cards"][1]["screen"][1] - conv["cards"][1]["screen"][0])

        open_mail("-m6")
        assert state("reader")["attachments"][0]["name"] == "Budget-2026.xlsx"
        send("hover 840 622")
        time.sleep(0.9)
        shot("MAIL-14")
        expect("clipped_attachment_reveals_full_name_on_hover",
               state("shell")["tip"] == "Budget-2026.xlsx")

        send("folder a0-inbox")
        prefs("appearance", density=0)
        hana = mail("-m3")
        assert hana["h"] == 26, hana
        point(hana, "hover")
        shot("MAIL-7")
        point(hana, "hover", x=hana["x"] + hana["w"] - 31)
        time.sleep(0.7)
        expect("compact_hover_shows_more_at_the_right_edge", state("shell")["tip"] == "Actions")

        resize(540, 580)
        send("wheel 75 480 0 -1600")
        send("hover 75 513")
        time.sleep(0.9)
        shot("MAIL-12")
        pink = state("shell")["tip"] == "Pink"
        point(mail("-m2"), "down")
        send("hover 75 513")
        target = state("drag-state")["target"]
        send("key Escape")
        send("click 75 237")
        expect("folded_sidebar_wheel_reaches_lower_tags",
               pink and 'Tag("pink")' in target and state("shell")["folder"] == "a0-books")

        send("wheel 75 480 0 1600")
        resize(1280, 800)
        send("folder a0-books")
        resize(540, 580)
        send("hover 75 513")
        time.sleep(0.7)
        expect("folding_reveals_the_active_folder",
               (state("shell")["tip"] or "").startswith("Book club"))

        resize(1280, 800)
        send("folder a0-inbox")
        prefs("account", enableUnifiedMailbox="on")
        prefs("account", **{"unifiedCrossAccount": "on", "showUnifiedUnread": "on",
              "showUnifiedStarred": "on", "all-mail:all:": "on"})
        send("wheel 125 300 0 2000")
        point(row("Unread"), "hover")
        time.sleep(0.9)
        shot("MAIL-13")
        labels = [r["label"] for r in state("tree")]
        unread_tip = state("shell")["tip"]
        point(row("All mail"), "hover")
        time.sleep(0.7)
        expect("unified_views_identify_scope",
               "Starred across accounts" in labels and labels.count("Starred") == 1
               and unread_tip == "Unread mail across accounts"
               and state("shell")["tip"] == "All mail across accounts")
    finally:
        app.close()
        assert not app.foreground, app.foreground
    return failures


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("phase", choices=["before", "after"])
    args = parser.parse_args()
    failures = [name for theme in ("light", "dark")
                for name in run(args.exe.resolve(), args.out.resolve(), theme, args.phase)]
    raise SystemExit(bool(failures))

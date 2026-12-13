"""Exercise the mail pointer review findings against a fresh Windows demo."""
import argparse
import json
from pathlib import Path
import time

from mockshot import App, free_port


def run(exe, out, theme, phase, follow_up=False, round_three=False):
    out.mkdir(parents=True, exist_ok=True)
    port = (9140 if round_three else 9120 if follow_up else 9100) + (10 if phase == "after" else 0)
    app = App(exe, out, free_port(port), "mail-pointer", private_desktop=True)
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
        return path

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

    def avatar(message):
        send(f"click {message['x'] + 36} {message['y'] + 27}")
        time.sleep(0.15)

    def pr65():
        from PIL import Image, ImageChops

        def differences(first, second):
            diff = ImageChops.difference(first.convert("RGB"), second.convert("RGB")).convert("L")
            return sum(diff.histogram()[13:])

        def tip_at(message, x):
            point(message, "hover", x=x)
            time.sleep(0.7)
            return state("shell")["tip"]

        open_mail("-m6")
        prior = state("shell")["reader_id"]
        digest, invitation = mail("-m0"), mail("-m2")
        avatar(digest)
        avatar(invitation)
        assert state("shell")["selected"] == [digest["id"], invitation["id"]]
        avatar(invitation)
        shot("PR65-1", "-one-check")
        expect("click_removes_one_of_two_checks", state("shell")["selected"] == [digest["id"]])
        avatar(digest)
        shot("PR65-1", "-last-check")
        restored = state("shell")
        expect("click_removes_last_check_and_restores_open_row",
               restored["selected"] == [prior] and restored["reader_id"] == prior)

        send("folder a0-inbox")
        avatar(digest)
        avatar(invitation)
        avatar(invitation)
        send("key e")
        time.sleep(0.4)
        shot("PR65-1", "-archive")
        remaining = {item["id"] for item in state("list-rows")}
        expect("archive_leaves_the_unchecked_message_in_inbox",
               digest["id"] not in remaining and invitation["id"] in remaining)
        send("undo")
        time.sleep(0.4)
        send("folder a0-inbox")
        point(row("Projects"), "click", x=72)
        assert all(r["label"] != "Q3 report" for r in state("tree"))
        point(mail("-m0"), "down")
        point(row("Projects"), "hover", x=126)
        time.sleep(0.85)
        child = row("Q3 report")
        carrying = shot("PR65-6")
        send("key Escape")
        send("hover 680 100")
        time.sleep(0.55)
        idle = out / f"child-control-{theme}.png"
        send(f"screenshot {idle}")
        child_label = (135, round(child["y"] + 8), 194, round(child["y"] + 22))
        with Image.open(carrying) as first, Image.open(idle) as second:
            expect("drag_card_keeps_newly_revealed_child_label_visible",
                   differences(first.crop(child_label), second.crop(child_label)) <= 4)

        prefs("appearance", density=0)
        resize(540, 580)
        send("wheel 75 480 0 -1600")
        point(mail("-m3"), "down")
        send("hover 75 237")
        time.sleep(0.3)
        book_club = state("drag-state")
        first_label = shot("PR65-2")
        send("wheel 75 237 0 38")
        time.sleep(0.3)
        newsletters = state("drag-state")
        second_label = shot("PR65-2", "-scrolled")
        with Image.open(first_label) as first, Image.open(second_label) as second:
            caption = (145, 264, 306, 278)
            expect("folded_drag_names_target_as_strip_scrolls",
                   'Folder("a0-books")' in book_club["target"]
                   and 'Folder("a0-newsletters")' in newsletters["target"]
                   and book_club.get("label") == "Move to Book club"
                   and newsletters.get("label") == "Move to Newsletters"
                   and differences(first.crop(caption), second.crop(caption)) >= 25)
        send("key Escape")

        resize(1280, 800)
        send("pane off")
        hana = mail("-m3")
        assert hana["h"] == 26 and hana["w"] > 900, hana
        point(hana, "hover")
        end = hana["x"] + hana["w"]
        archive, read = tip_at(hana, end - 31), tip_at(hana, end - 59)
        shot("PR65-3")
        expect("wide_compact_row_shows_archive_and_read", archive == "Archive" and read in ("Mark as read", "Mark as unread"))

        send("pane right")
        prefs("message_list", hoverActionsMode=1, hoverActionsCorner=1)
        hana = mail("-m3")
        point(hana, "hover")
        left = tip_at(hana, hana["x"] + 33)
        shot("PR65-5")
        expect("compact_floating_controls_follow_left_corner", left == "Delete")

        prefs("account", enableUnifiedMailbox="on")
        prefs("account", **{"unifiedCrossAccount": "on", "showUnifiedUnread": "on",
              "showUnifiedStarred": "on", "all-mail:all:": "on"})
        send("folder a0-sent")
        resize(540, 580)
        send("wheel 75 390 0 1600")
        send("hover 534 65")
        time.sleep(0.3)
        path = shot("PR65-4")
        with Image.open(path) as strip:
            def glyph(y):
                return strip.crop((66, y - 3, 83, y + 8))
            expect("folded_combined_star_and_inbox_have_distinct_glyphs",
                   differences(glyph(184), glyph(298)) >= 8 and differences(glyph(108), glyph(260)) >= 8)
        return failures

    def pr65_round_three():
        from PIL import Image, ImageChops

        digest, bank, delia = (mail(f"-m{i}") for i in range(3))
        open_mail("-m2")
        send("tool unread")
        time.sleep(0.25)
        marked = state("shell")
        assert marked["unread_selected"] and marked["reader_id"] == delia["id"]
        unread = state("reader")["inbox_unread"]
        avatar(digest)
        avatar(bank)
        avatar(bank)
        retained = state("shell")
        shot("PR65-10")
        expect("one_check_restores_reader_without_changing_bulk_target",
               retained["selected"] == [digest["id"]] and retained["reader_id"] == delia["id"])
        avatar(digest)
        restored = state("shell")
        expect("last_uncheck_keeps_explicitly_unread_message_unread",
               restored["reader_id"] == delia["id"] and restored["unread_selected"]
               and restored["mark_pending"] is None and state("reader")["inbox_unread"] == unread)

        open_mail("-m6")
        avatar(digest)
        avatar(delia)
        avatar(delia)
        send("folder a0-archive")
        send("folder a0-inbox")
        assert state("shell")["reader_id"] is None
        bank = mail("-m1")
        avatar(bank)
        avatar(bank)
        fresh = state("shell")
        expect("clearing_checks_after_folder_round_trip_keeps_reader_empty",
               fresh["selected"] == [] and fresh["reader_id"] is None)

        send("folder a0-inbox")
        prefs("appearance", density=0)
        prefs("message_list", hoverActionsMode=1, hoverActionsCorner=1)
        delia = mail("-m2")
        send("hover 680 100")
        idle = shot("PR65-8", "-idle")
        # Find the actual sender ink at rest. On the reviewed build it sits over Delete.
        x0 = round(delia["x"] + 20)
        y = round(delia["y"] + delia["h"] / 2)
        with Image.open(idle) as screen:
            rgb = screen.convert("RGB")
            bg = rgb.getpixel((x0, y - 9))
            ink = [x for x in range(x0, x0 + 128) if any(
                max(abs(a - b) for a, b in zip(rgb.getpixel((x, yy)), bg)) > 72
                for yy in range(y - 4, y + 5))]
        assert len(ink) > 12, ink
        point(delia, "click", x=ink[12])
        time.sleep(0.4)
        shot("PR65-8")
        present = any(item["id"] == delia["id"] for item in state("list-rows"))
        expect("direct_click_on_idle_sender_opens_message", present and state("shell")["reader_id"] == delia["id"])
        if not present:
            send("undo")
            time.sleep(0.4)
        send("folder a0-inbox")
        delia = mail("-m2")
        send("hover 680 100")
        time.sleep(0.15)
        point(delia, "click", x=delia["x"] + 33)
        time.sleep(0.4)
        present = any(item["id"] == delia["id"] for item in state("list-rows"))
        expect("newly_revealed_delete_cannot_take_the_entry_click", present)
        if not present:
            send("undo")
            time.sleep(0.4)

        send("folder a0-inbox")
        send("reader-pref showRowActionButton on")
        send("pane off")
        hana = mail("-m3")
        assert hana["w"] > 900, hana
        send("hover 1275 64")
        point(hana, "click", x=hana["x"] + hana["w"] - 31)
        time.sleep(0.25)
        shot("PR65-11", "-persistent")
        menu_open = state("shell")["menu"]
        expect("persistent_more_opens_from_its_idle_position", menu_open)
        if menu_open:
            send("key Escape")

        send("pane right")
        send("reader-pref showRowActionButton off")
        hana = mail("-m3")
        # Older comparison builds lack the geometry probe and use the original overflow slot.
        controls = app.send(f"list-controls {hana['id']}")
        overflow_x = (next(button["x"] for button in json.loads(controls)["buttons"] if button["action"] == "More")
                      if controls.startswith("{") else hana["x"] + 89)
        point(hana, "hover")
        point(hana, "hover", x=overflow_x)
        control = out / f"menu-control-{theme}.png"
        send(f"screenshot {control}")
        point(hana, "click", x=overflow_x)
        time.sleep(0.25)
        menu = shot("PR65-11", "-overflow")
        # The left-side popup should cover the rows directly beneath its button.
        left = int(hana["x"])
        top = int(hana["y"] + hana["h"])
        region = (left + 10, top + 40, left + 155, top + 110)
        with Image.open(control) as first, Image.open(menu) as second:
            diff = ImageChops.difference(first.crop(region).convert("RGB"), second.crop(region).convert("RGB")).convert("L")
            expect("overflow_menu_anchors_beside_left_more",
                   state("shell")["menu"] and sum(diff.histogram()[16:]) > 500)
        if state("shell")["menu"]:
            send("key Escape")
        delia = mail("-m2")
        point(delia, "hover", x=delia["x"] + 33)
        time.sleep(0.35)
        point(delia, "click", x=delia["x"] + 33)
        time.sleep(0.35)
        expect("painted_left_delete_still_works",
               all(item["id"] != delia["id"] for item in state("list-rows")))
        return failures

    try:
        resize(1280, 800)
        send(f"theme {theme}")
        if round_three:
            return pr65_round_three()
        if follow_up:
            return pr65()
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
    parser.add_argument("--follow-up", action="store_true", help="Run the PR #65 re-review checks.")
    parser.add_argument("--round-three", action="store_true", help="Run the PR #65 third-review checks.")
    args = parser.parse_args()
    failures = [name for theme in ("light", "dark")
                for name in run(args.exe.resolve(), args.out.resolve(), theme, args.phase, args.follow_up, args.round_three)]
    raise SystemExit(bool(failures))

"""Run the mail search review regressions on a private desktop and capture their states."""

import argparse
import json
from pathlib import Path
import re

from mockshot import App, free_port
from PIL import Image, ImageChops


class Review:
    def __init__(self, app):
        self.app = app

    def send(self, command):
        result = self.app.send(command)
        assert not result.startswith(("usage", "error", "refused", "no ", "timeout")), (command, result)
        return result

    def click(self, x, y):
        self.send(f"click {x} {y}")

    def shell(self):
        return json.loads(self.send("shell"))

    def tree(self, name):
        return next(r for r in json.loads(self.send("tree")) if r["label"] == name)

    def folder(self, name):
        row = self.tree(name)
        self.click(row["x"] + 44, row["y"] + row["h"] / 2)

    def shot(self, name):
        self.send("sleep 0.25")
        w, h = map(int, self.shell()["size"])
        result = self.send(f"screenshot {self.app.out / (name + '.png')}")
        assert result.endswith(f" {w}x{h}"), result

    def tag_opens_its_mail(self):
        inbox = self.shell()["list_total"]
        self.send("wheel 160 670 0 -650")
        self.send("sleep 0.4")
        self.folder("Blue")
        self.shot("MAIL-1")
        total = self.shell()["list_total"]
        assert 50 < total < inbox, (total, inbox)
        self.send("scroll-list 10000")
        assert self.shell()["list_loaded"] > 50
        self.send("folder a0-inbox")
        self.send("resize 1280 1020")
        self.send("fold on")
        self.send("sleep 0.25")
        self.click(75, 818)
        self.shot("MAIL-1-folded")
        assert self.shell()["list_total"] == total

    def unified_marks_unloaded_mail(self):
        self.send("settings open")
        self.send("settings tab account")
        self.send("settings set enableUnifiedMailbox on")
        self.send("settings close")
        self.send("folder __unified")
        assert self.shell()["list_total"] > self.shell()["list_loaded"]
        # the demo's own unread count (it changes with the fixtures), not a number written here
        unread = self.shell()["accounts"][0]["unread"]
        self.click(643, 61)
        self.send("sleep 0.25")
        self.click(515, 135)
        ask = json.loads(self.send("drag-state"))["ask_title"]
        if ask is not None:
            assert ask == f"Mark {unread} messages as read?", (ask, unread)
            self.send("fask yes")
        self.shot("MAIL-3")
        state = self.shell()
        assert re.search(r"Marked [0-9]+ as read", state["status"]), state
        assert state["accounts"][0]["unread"] == 0, state["accounts"]
        self.click(444, 61)
        assert self.shell()["list_total"] == 0

    def chip_and_panel_edits_keep_archive(self):
        self.send("search invoice has:attachment")
        self.folder("Archive")
        self.shot("MAIL-4-scoped")
        scoped = self.shell()["list_total"]
        self.click(383, 91)
        self.shot("MAIL-4")
        state = self.shell()
        assert state["searching"] == "invoice", state["searching"]
        rows = json.loads(self.send("list-rows"))
        assert rows and all(r["id"].startswith("a0-archive-m") for r in rows), rows
        assert state["list_total"] >= scoped
        self.send("filters")
        self.send("sleep 0.25")
        self.click(212, 459)
        self.click(580, 560)
        state = self.shell()
        assert state["searching"] == "invoice has:attachment", state["searching"]
        assert state["list_total"] == scoped, (scoped, state["list_total"])

    def no_tags_chip_removes_only_its_aliases(self):
        errors = []
        for term, suffix in [("is:untagged", ""), ("has:notag", "-alias")]:
            self.send(f"search {term} is:starred")
            self.send("sleep 0.25")
            self.click(431, 91)
            self.shot(f"MAIL-5{suffix}")
            result = self.shell()["searching"]
            if result != "is:starred":
                errors.append((term, result))
        assert not errors, errors

    def invalid_filters_keep_entries_and_focus(self):
        self.send("search invoice")
        self.send("filters")
        self.send("sleep 0.25")
        self.click(258, 402)
        self.send("type bad-date")
        self.click(370, 402)
        self.send("type too-large")
        self.shot("MAIL-8-entry")
        self.send("key Enter")
        self.shot("MAIL-8")
        self.send("key Ctrl+A")
        self.send("type 2025-12-01")
        self.click(240, 560)
        self.shot("MAIL-8-size")
        self.send("key Ctrl+A")
        self.send("type 10")
        self.send("key Enter")
        result = self.shell()["searching"]
        assert result == "invoice before:2025-12-01 larger:10", result

    def short_filters_scroll_with_a_pinned_footer(self):
        self.send("resize 760 410")
        self.send("search invoice")
        self.send("filters")
        self.shot("MAIL-10")
        self.send("wheel 200 270 0 -400")
        self.shot("MAIL-10-scrolled")
        self.click(190, 330)
        self.send("type Review search")
        self.send("key Enter")
        state = self.shell()
        assert "Saved searches" in state["status"], state["status"]
        self.click(100, 92)
        self.send("key Ctrl+A")
        self.send("type budget")
        self.click(402, 372)
        assert self.shell()["searching"] == "budget"

    def date_opens_choices_before_changing(self):
        self.send("search invoice")
        self.send("filters")
        self.shot("MAIL-15-closed")
        self.click(380, 342)
        self.shot("MAIL-15")
        def menu_area(name):
            with Image.open(self.app.out / f"{name}.png") as shot:
                return shot.convert("RGB").crop((200, 359, 394, 427))
        assert ImageChops.difference(menu_area("MAIL-15-closed"), menu_area("MAIL-15")).getbbox(), "No menu appeared below Date"
        self.send("key Escape")
        self.send("key Enter")
        assert self.shell()["searching"] == "invoice"
        self.send("filters")
        self.send("sleep 0.25")
        self.click(380, 342)
        self.send("key Down")
        self.send("key Down")
        self.send("key Enter")
        self.send("key Enter")
        assert " after:" in self.shell()["searching"], self.shell()

    def selection_shows_the_loaded_hint(self):
        self.send("select 0")
        self.send("key Ctrl+A")
        self.shot("MAIL-16")
        state = self.shell()
        # every row is selected: a similar-emails group is one row for its messages
        assert len(state["selected"]) == state["list_rows"] and state["list_loaded"] < state["list_total"], state


CASES = (
    Review.tag_opens_its_mail,
    Review.unified_marks_unloaded_mail,
    Review.chip_and_panel_edits_keep_archive,
    Review.no_tags_chip_removes_only_its_aliases,
    Review.invalid_filters_keep_entries_and_focus,
    Review.short_filters_scroll_with_a_pinned_footer,
    Review.date_opens_choices_before_changing,
    Review.selection_shows_the_loaded_hint,
)


def main(cases=CASES):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--case", choices=[case.__name__ for case in cases])
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    failures = 0
    for case in cases:
        if args.case and args.case != case.__name__:
            continue
        app = App(args.exe.resolve(), out, free_port(9020), "mail-search-review", private_desktop=True)
        try:
            review = Review(app)
            review.send("resize 1280 800")
            review.send("theme light")
            assert review.shell()["background"] and review.shell()["scale"] == 1
            case(review)
        except AssertionError as error:
            failures += 1
            print(f"FAIL {case.__name__}: {error}", flush=True)
        else:
            print(f"PASS {case.__name__}", flush=True)
        finally:
            app.close()
        assert not app.foreground, app.foreground
    return bool(failures)


if __name__ == "__main__":
    raise SystemExit(main())

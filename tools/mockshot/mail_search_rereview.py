"""PR #64 re-review probes, using the same isolated background demo as the original review."""

import json

from PIL import Image

from mail_search_review import main


def blue(review):
    review.send("wheel 160 670 0 -760")
    review.send("sleep 0.4")
    review.folder("Blue")
    review.send("sleep 0.25")


def unified_trash_scope(review):
    review.send("settings open")
    review.send("settings tab account")
    review.send("settings set enableUnifiedMailbox on")
    review.send("settings close")
    review.send("folder __unified")
    review.send("search in:trash")
    review.send("sleep 0.25")
    review.click(643, 61)
    review.shot("PR64-1")
    rows = json.loads(review.send("list-rows"))
    assert rows and all(row["id"].startswith("a0-trash-") for row in rows)
    unread = review.shell()["accounts"][0]["unread"]
    review.send("menu-pick Mark all as read")
    assert review.shell()["accounts"][0]["unread"] == unread


def untag_removes_a_row_and_undo_restores_it(review):
    blue(review)
    before = review.shell()["list_total"]
    review.send("open 0")
    first = review.shell()["reader_id"]
    review.send("act untag:blue")
    review.shot("PR64-2")
    state = review.shell()
    assert state["list_total"] == before - 1 and first not in state["selected"], state["list_total"]
    review.send("undo toast")
    review.shot("PR64-2-undo")
    assert review.shell()["list_total"] == before
    assert json.loads(review.send("list-rows"))[0]["id"] == first


def tagged_archive_keeps_its_action(review):
    review.send("folder a0-archive")
    review.send("open 0")
    archived = review.shell()["reader_id"]
    review.send("act tag:blue")
    blue(review)
    review.send("sleep 0.25")
    rows = json.loads(review.send("list-rows"))
    archived_row = next((row for row in rows if row["id"] == archived), None)
    if archived_row:
        review.send(f"open {archived_row['r']}")
        review.send(f"rclick 394 {archived_row['y'] + 28}")
    else:
        review.send("open 0")
        review.send("rclick 394 143")
    review.shot("PR64-3")
    assert archived_row and "Move to Inbox" in json.loads(review.send("reader"))["menu"]


def retained_query_follows_the_tag(review):
    review.send("search invoice")
    review.folder("Archive")
    blue(review)
    review.shot("PR64-4")
    state = review.shell()
    assert state["searching"] == "invoice" and 0 < state["list_total"] < 100, state["searching"]


def trash_and_tag_label(review):
    blue(review)
    review.send("search in:trash")
    review.shot("PR64-5")
    assert review.shell()["list_total"] == 0


def date_reopens_with_the_preset_or_a_checked_custom_entry(review):
    review.send("search invoice")
    review.send("filters")
    review.send("sleep 0.25")
    review.click(380, 342)
    review.send("menu-pick Past month")
    review.send("key Enter")
    review.send("filters")
    review.send("sleep 0.25")
    review.click(380, 342)
    review.shot("PR64-6")
    with Image.open(review.app.out / "PR64-6.png") as shot:
        check = shot.convert("RGB").crop((215, 432, 232, 452))
        assert any(r - b > 60 for r, _, b in check.getdata()), "Past month has no check"
    review.send("key Escape")
    review.send("key Escape")
    review.send("search invoice after:2024-03-02")
    review.send("filters")
    review.send("sleep 0.25")
    review.click(380, 342)
    review.shot("PR64-6-custom")
    assert "After 2024-03-02" in json.loads(review.send("reader"))["menu"]


def short_filter_scrollbar_drags(review):
    review.send("resize 760 410")
    review.send("search invoice")
    review.send("filters")
    review.send("sleep 0.25")
    review.send("down 439 95")
    review.send("hover 439 308")
    review.send("up 439 308")
    review.shot("PR64-7")
    review.click(190, 330)
    review.send("type Review search")
    review.send("key Enter")
    assert "Saved searches" in review.shell()["status"]


def filtered_empty_tab(review):
    blue(review)
    review.click(643, 61)
    review.send("menu-pick Mark all as read")
    ask = json.loads(review.send("drag-state"))["ask_title"]
    if ask is not None:
        assert ask.startswith("Mark ") and ask.endswith(" as read?"), ask
        review.send("fask yes")
    review.click(400, 61)
    review.shot("PR64-9")
    assert review.shell()["list_total"] == 0


def checkbox_tip_follows_pagination_and_selection(review):
    review.click(319, 136)
    review.send("hover 307 61")
    review.send("sleep 0.9")
    review.shot("PR64-10")
    assert review.shell()["tip"] == "Select all loaded", review.shell()["tip"]
    review.click(307, 61)
    review.send("hover 400 60")
    review.send("hover 307 61")
    review.send("sleep 0.9")
    review.shot("PR64-10-clear")
    assert review.shell()["tip"] == "Clear selection"


if __name__ == "__main__":
    raise SystemExit(main((
        unified_trash_scope, untag_removes_a_row_and_undo_restores_it, tagged_archive_keeps_its_action,
        retained_query_follows_the_tag, trash_and_tag_label, date_reopens_with_the_preset_or_a_checked_custom_entry,
        short_filter_scrollbar_drags, filtered_empty_tab, checkbox_tip_follows_pagination_and_selection,
    )))

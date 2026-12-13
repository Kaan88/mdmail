"""Capture the round 3 regressions with an isolated demo profile per finding."""

import json
import os

from mail_search_rereview import blue
from mail_search_review import main


def unified(review, cross=False):
    review.send("settings open")
    review.send("settings tab account")
    review.send("settings set enableUnifiedMailbox on")
    if cross:
        review.send("settings set unifiedCrossAccount on")
    review.send("settings close")
    review.send("folder __unified")


def rows(review):
    return json.loads(review.send("list-rows"))


def mark_all(review):
    review.click(643, 61)
    review.send("menu-pick Mark all as read")


def restricted_account(review):
    unified(review, cross=True)
    review.send("search account:r.ashgrove@example.org in:spam is:unread")
    review.shot("PR64-12")
    result = rows(review)
    account = "a0" if os.environ.get("MDMAIL_REVIEW_BEFORE") else "a1"
    assert result and all(row["id"].startswith(f"{account}-junk-") for row in result), result[:2]
    if account == "a1":
        mark_all(review)
        assert not rows(review)
        review.send("search in:spam is:unread")
        personal = {row["id"] for row in rows(review)}
        assert personal and all(id.startswith("a0-junk-") for id in personal), personal
        review.send("search account:unknown in:spam is:unread")
        assert not rows(review)
        review.click(643, 61)
        assert review.app.send("menu-pick Mark all as read") == "no item Mark all as read"
        review.send("search in:spam is:unread")
        assert {row["id"] for row in rows(review)} == personal


def untagged_excludes_custom_tag(review):
    review.send("search in:spam is:unread")
    review.send("open 0")
    tagged = review.shell()["reader_id"]
    review.send("tagnew open")
    review.send("tagnew name Review project")
    review.send("tagnew create")
    unified(review)
    review.send("search in:spam is:unread is:untagged")
    review.shot("PR64-13")
    shown = any(row["id"] == tagged for row in rows(review))
    assert shown == bool(os.environ.get("MDMAIL_REVIEW_BEFORE")), (tagged, shown)
    if not shown:
        mark_all(review)
        assert not rows(review)
        review.send("search in:spam is:unread")
        assert [row["id"] for row in rows(review)] == [tagged]


def undo_after_narrowing(review):
    blue(review)
    review.send("open 0")
    tagged = review.shell()["reader_id"]
    review.send("act untag:blue")
    review.send("search subject:qzxnevermatches")
    result = review.send("undo")
    assert result.startswith("ok tag:blue"), result
    review.shot("PR64-15")
    expected = 1 if os.environ.get("MDMAIL_REVIEW_BEFORE") else 0
    assert review.shell()["list_total"] == expected
    if not expected:
        review.send("key Escape")
        review.send("search is:anything")
        assert any(row["id"] == tagged for row in rows(review)), tagged


def move_preserves_tag_membership(review):
    review.send("folder a0-archive")
    review.send("open 0")
    archived = review.shell()["reader_id"]
    review.send("act tag:orange")
    review.send("wheel 160 670 0 -760")
    review.send("sleep 0.4")
    review.folder("Orange")
    row = next(row for row in rows(review) if row["id"] == archived)
    review.send(f"open {row['r']}")
    review.send(f"rclick 394 {row['y'] + 28}")
    review.send("menu-pick Move to Inbox")
    review.shot("PR64-16")
    shown = any(row["id"] == archived for row in rows(review))
    assert shown != bool(os.environ.get("MDMAIL_REVIEW_BEFORE")), (archived, shown)
    if shown:
        review.click(607, 61)
        row = next(row for row in rows(review) if row["id"] == archived)
        review.send(f"rclick 394 {row['y'] + 28}")
        menu = json.loads(review.send("reader"))["menu"]
        assert "Archive" in menu and "Move to Inbox" not in menu, menu


if __name__ == "__main__":
    raise SystemExit(main((restricted_account, untagged_excludes_custom_tag, undo_after_narrowing,
                           move_preserves_tag_membership)))

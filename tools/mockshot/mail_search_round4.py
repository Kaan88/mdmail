"""Capture round 4 search and bulk action states in disposable demo profiles."""

import json
import os

from mail_search_review import main
from mail_search_round3 import mark_all, rows, unified


BEFORE = bool(os.environ.get("MDMAIL_REVIEW_BEFORE"))


def assert_mark_all_disabled(review):
    review.click(643, 61)
    assert review.app.send("menu-pick Mark all as read") == "no item Mark all as read"
    review.send("key Escape")


def non_mail(review):
    unified(review)
    review.send("search in:calendar is:unread")
    review.shot("PR64-19")
    assert bool(rows(review)) == BEFORE
    if not BEFORE:
        assert_mark_all_disabled(review)


def imported_tag(review):
    review.send("search in:spam is:unread")
    review.send("open 0")
    tagged = review.shell()["reader_id"]
    review.send("act tag:imported-review")
    unified(review)
    review.send("search in:spam is:unread is:untagged")
    review.shot("PR64-21")
    assert any(row["id"] == tagged for row in rows(review)) == BEFORE


def conflicting_accounts(review):
    unified(review, cross=True)
    review.send("search account:unknown account:r.ashgrove@example.org in:spam is:unread")
    review.shot("PR64-22")
    assert bool(rows(review)) == BEFORE
    if not BEFORE:
        assert_mark_all_disabled(review)


def archive_tag(review):
    review.send("folder a0-archive")
    review.send("open 0")
    tagged = review.shell()["reader_id"]
    review.send("act tag:orange")
    review.send("wheel 160 670 0 -760")
    review.send("sleep 0.4")
    review.folder("Orange")

    def choose(label):
        row = next(row for row in rows(review) if row["id"] == tagged)
        review.send(f"open {row['r']}")
        review.send(f"rclick 394 {row['y'] + 28}")
        review.send(f"menu-pick {label}")

    choose("Move to Inbox")
    choose("Archive")
    review.shot("PR64-23")
    assert any(row["id"] == tagged for row in rows(review)) != BEFORE


def overflow(review):
    unified(review)
    review.send("resize 760 410")
    review.send("theme dark")
    review.send("search account:robin@example.com in:spam is:unread has:attachment is:untagged invoice")
    review.shot("PR64-30")
    if not BEFORE:
        for x in (336, 320, 304, 288, 272):
            review.click(x, 91)
            labels = json.loads(review.send("reader"))["menu"]
            if "No tags" in labels:
                assert "In: Spam" in labels, labels
                break
        else:
            raise AssertionError("Filter overflow menu not found")
        review.shot("PR64-30-menu")


def confirmation(review):
    unified(review)
    before = review.shell()["accounts"][0]["unread"]
    assert before > 0
    mark_all(review)
    review.shot("PR64-confirmation")
    if BEFORE:
        assert review.shell()["accounts"][0]["unread"] == 0
        return
    state = json.loads(review.send("drag-state"))
    assert state["ask_title"] == f"Mark {before} messages in All inboxes as read?", state
    assert review.shell()["accounts"][0]["unread"] == before
    review.send("fask no")
    assert review.shell()["accounts"][0]["unread"] == before
    mark_all(review)
    review.send("fask yes")
    assert review.shell()["accounts"][0]["unread"] == 0
    review.send("search in:spam is:unread")
    mark_all(review)
    assert json.loads(review.send("drag-state"))["ask_title"] is None
    assert not rows(review)


if __name__ == "__main__":
    raise SystemExit(main((non_mail, imported_tag, conflicting_accounts, archive_tag, overflow, confirmation)))

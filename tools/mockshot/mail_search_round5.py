"""Round 5 captures on private demo desktops."""

import json
import os

from mail_search_review import main
from mail_search_round3 import mark_all, rows, unified


BEFORE = bool(os.environ.get("MDMAIL_REVIEW_BEFORE"))


def ask(review):
    return json.loads(review.send("drag-state"))["ask_title"]


def repeated_predicates(review):
    unified(review)
    review.send("search in:spam is:read is:unread")
    review.shot("PR64-32")
    assert bool(rows(review)) == BEFORE
    if not BEFORE:
        review.click(643, 61)
        assert review.app.send("menu-pick Mark all as read") == "no item Mark all as read"
        review.send("key Escape")
        review.send("search in:spam subject:neverfindthis999 subject:invoice")
        assert not rows(review)


def sidebar_confirmation(review):
    unified(review)
    review.send("folder a0-inbox")
    row = review.tree("Inbox")

    def mark_inbox():
        review.send(f"rclick {row['x'] + 70} {row['y'] + row['h'] / 2}")
        review.send("menu-pick Mark all as read")

    mark_inbox()
    review.send("sleep 0.7")
    review.shot("PR64-36")
    if BEFORE:
        assert ask(review) is None
    else:
        assert ask(review) == "Mark 23 messages as read?", ask(review)
        review.send("fask no")
        mark_inbox()
        review.send("fask yes")
    review.send("search is:unread")
    inbox = [row for row in rows(review) if row["id"].startswith("a0-inbox-")]
    assert bool(inbox) == BEFORE, inbox[:3]


def confirmation_scope(review):
    unified(review)
    review.send("theme dark")
    review.send("search account:robin@example.com is:untagged")
    mark_all(review)
    review.send("sleep 0.7")
    review.shot("PR64-40")
    title = ask(review)
    assert title and ("robin@example.com" in title if BEFORE else title.endswith("messages as read?")), title
    review.send("fask no")


if __name__ == "__main__":
    raise SystemExit(main((repeated_predicates, sidebar_confirmation, confirmation_scope)))

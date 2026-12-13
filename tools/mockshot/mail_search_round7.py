"""Replay the round 7 search and imported-tag findings on private demo desktops."""

import os

from mail_search_review import main
from mail_search_round3 import rows


BEFORE = bool(os.environ.get("MDMAIL_REVIEW_BEFORE"))
PHASE = "before" if BEFORE else "after"


def pending_filters(review):
    review.send("search in:spam is:unread")
    review.click(455, 20)
    review.send("key Ctrl+A")
    review.send("type in:spam is:unread subject:no-such-phrase")
    review.send("filters")
    review.shot(f"PR64-49-editor-{PHASE}")
    review.send("key Enter")
    review.shot(f"PR64-49-{PHASE}")
    assert ("subject:no-such-phrase" in review.shell()["searching"]) != BEFORE
    assert bool(rows(review)) == BEFORE


def pasted_subject(review):
    review.send("search in:spam is:unread")
    review.send("filters")
    review.send("sleep 0.2")
    review.click(264, 222)
    review.send('type Your "invoice" for November')
    review.send("key Enter")
    review.shot(f"PR64-50-{PHASE}")
    query = review.shell()["searching"]
    assert query and (r'subject:"Your \"invoice\" for November"' in query) != BEFORE, query


def scheduled_scope(review):
    review.send("folder __scheduled")
    review.send("search is:unread")
    direct = review.shell()["list_total"]
    review.shot(f"PR64-51-direct-{PHASE}")
    review.send("key Escape")
    review.send("folder a0-inbox")
    review.send("search is:unread")
    review.folder("Scheduled")
    review.shot(f"PR64-51-retained-{PHASE}")
    assert review.shell()["searching"] == "is:unread"
    assert review.shell()["list_total"] == direct


def fast_folder_switch(review):
    row = review.tree("Archive")
    review.click(455, 20)
    review.send("type invoice")
    review.click(row["x"] + 44, row["y"] + row["h"] / 2)
    review.shot(f"PR64-52-{PHASE}")
    assert bool(review.shell()["searching"]) != BEFORE


def imported_tag(review):
    review.send("settings open")
    review.send("settings tab message_list")
    review.send("settings set disableThreading off")
    review.send("settings close")
    review.send("folder a0-archive")
    review.send("open 0")
    result = review.send("act tag-color:blue")
    assert result.startswith("ok tag-color:blue"), result
    review.shot(f"PR64-54-{PHASE}")


def clear_restrictions(review):
    review.send("search in:spam tag:Blue is:unread")
    review.send("filters")
    review.send("sleep 0.2")
    review.click(590, 107)
    review.shot(f"PR64-55-editor-{PHASE}")
    review.send("key Enter")
    review.shot(f"PR64-55-{PHASE}")
    assert (review.shell()["searching"] == "in:spam tag:Blue") == BEFORE


if __name__ == "__main__":
    raise SystemExit(main((pending_filters, pasted_subject, scheduled_scope, fast_folder_switch,
                           imported_tag, clear_restrictions)))

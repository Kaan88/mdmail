"""Capture the round 6 search fixes on private demo desktops."""

import os

from mail_search_review import main
from mail_search_round3 import rows, unified


BEFORE = bool(os.environ.get("MDMAIL_REVIEW_BEFORE"))
PHASE = "before" if BEFORE else "after"


def repeated_subjects(review):
    review.send("search in:spam is:unread subject:absentfirst subject:absentsecond")
    review.send("filters")
    review.click(264, 222)
    review.send("key Ctrl+A")
    review.send("type invoice")
    review.shot(f"PR64-42-{PHASE}")
    review.send("key Enter")
    state = review.shell()
    assert "subject:invoice" in state["searching"], state
    assert ("subject:absentsecond" in state["searching"]) != BEFORE, state
    assert bool(rows(review)) == BEFORE
    review.shot(f"PR64-42-submitted-{PHASE}")


def opening_unified_views(review):
    unified(review)
    review.send("settings open")
    review.send("settings tab account")
    review.send("settings set showUnifiedUnread on")
    review.send("settings set showUnifiedStarred on")
    review.send("settings close")
    for view in ("unread", "starred"):
        review.send(f"folder __unified_{view}")
        review.shot(f"PR64-43-{view}-{PHASE}")
        assert not review.shell()["searching"]
        assert rows(review), view


def starred_choices(review):
    review.send("search is:unstarred")
    review.send("filters")
    review.shot(f"PR64-48-{PHASE}")
    review.click(350 if BEFORE else 408, 459)
    review.send("key Enter")
    state = review.shell()
    assert state["searching"] == ("is:unstarred is:starred" if BEFORE else "is:starred"), state
    assert bool(rows(review)) != BEFORE
    review.shot(f"PR64-48-submitted-{PHASE}")


if __name__ == "__main__":
    raise SystemExit(main((repeated_subjects, opening_unified_views, starred_choices)))

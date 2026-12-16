"""The reader's action scope with a similar-emails group open (PR #120, review round 3).

Each scenario drives the demo window through its real paths (pointer clicks on the toolbar, the
More menu, keys, the New tag card, a tag's view) and checks that an action takes exactly what
the scope label said when the gesture began. The demo Inbox's Payment edited run is m6, m7 and
m8, newest first; pin and unpin m6 change the group while a gesture is under way.

    python tools/mockshot/group_similar_scope_probe.py --exe target/debug/mdmail.exe --out docs/reviews/group-similar/round3

Every scenario runs on its own fresh profile in a scratch folder (--work), MDMAIL_AUTOMATION=1
MDMAIL_DEMO=1, as a background window (`mockshot.App`): never the real profile. Exit code 1 when a
check fails. Pictures of the states are copied to --out.
"""
import argparse
import json
from pathlib import Path
import shutil
import sys
import tempfile
import time
import traceback

from catchup_probe import wait_for
from mockshot import App, free_port

M6, M7, M8 = "a0-inbox-m6", "a0-inbox-m7", "a0-inbox-m8"
GROUP = M6


class Run:
    def __init__(self, exe, out, work, name, theme="light"):
        self.out, self.name, self.theme = out, name, theme
        self.work = work / name
        self.work.mkdir(parents=True, exist_ok=True)
        self.app = App(exe, self.work, free_port(8893), "group-scope", "1")

    def send(self, command):
        result = self.app.send(command)
        assert not result.startswith(("usage", "error", "timeout")), (command, result)
        return result

    def shell(self):
        return json.loads(self.send("shell"))

    def reader(self):
        return json.loads(self.send("reader"))

    def keywords(self, id):
        return json.loads(self.send(f"keywords {id}"))

    def shot(self, label):
        time.sleep(0.5)
        png = self.work / f"{self.name}-{label}-{self.theme}.png"
        self.send(f"screenshot {png}")
        shutil.copyfile(png, self.out / png.name)

    def start(self, size=(1280, 800)):
        self.send(f"resize {size[0]} {size[1]}")
        self.send(f"theme {self.theme}")
        wait_for(self.shell, lambda s: s["list_loaded"] > 0 and s["list_similar"], timeout=25)

    def stack(self, n):
        wait_for(lambda: self.reader().get("conv"), lambda c: c and len(c["cards"]) == n, timeout=15)
        # laid out with the next frame (the screenshot makes one): its viewport and card places
        self.send(f"screenshot {self.work / 'frame.png'}")
        return wait_for(lambda: self.reader().get("conv"), lambda c: c and len(c["cards"]) == n and c["viewport"][2] > 0, timeout=15)

    def tool_at(self, tool):
        # drawn with the next frame: the screenshot makes one
        self.send(f"screenshot {self.work / 'frame.png'}")
        return wait_for(lambda: self.reader()["tools"], lambda t: tool in t)[tool]

    def click_tool(self, tool):
        x, y = self.tool_at(tool)
        self.send(f"click {x} {y}")

    def close(self):
        assert not self.app.foreground, "mdmail came to the front"
        self.app.close()


def ring_click(r):
    """High 1: Archive clicked under "This message" takes the ring's card, not the group."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    r.send("key p")
    ring = json.loads(r.send("thread ring"))
    assert ring["on"] and ring["card"] == 1, ring
    assert r.reader()["scope"] == "This message"
    r.shot("ring-on-m7")
    r.click_tool("Archive")
    last = r.reader()["last"]
    assert M7 in last and M6 not in last and M8 not in last, last
    r.shot("ring-click-archived-m7")
    # and on the open message's own card: that one message
    r.send("undo")
    wait_for(r.shell, lambda s: [GROUP, 3] in s["list_similar"])
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    assert r.reader()["scope"] == "This message"
    r.click_tool("Archive")
    last = r.reader()["last"]
    assert M6 in last and M7 not in last and M8 not in last, last


def more_frozen(r):
    """High 2: the More menu acts on the group as it was when it opened, and on all of it."""
    r.start((520, 480))
    r.send("act pin " + M6)
    wait_for(r.shell, lambda s: [M7, 2] in s["list_similar"])
    r.send(f"open {M7}")
    r.stack(2)
    assert r.reader()["scope"] == "All 2", r.reader()["scope"]
    r.click_tool("More")
    r.shot("more-all-2")
    r.send("act unpin " + M6)
    wait_for(r.shell, lambda s: [M6, 3] in s["list_similar"])
    res = r.send("menu-pick Report spam")
    assert "refused" in res, res
    assert r.shell()["status"].startswith("The list changed"), r.shell()["status"]
    assert "$junk" not in r.keywords(M6) and "$junk" not in r.keywords(M7)
    r.shot("more-refused")


def more_whole(r):
    """High 2: with an unchanged "All 3", More's rows act on all three (narrow: Mark as unread is in More)."""
    r.start((520, 480))
    r.send(f"open {GROUP}")
    r.stack(3)
    assert r.reader()["scope"] == "All 3"
    # opening read the newest (the only unread one): the group is read, More offers Mark as unread
    wait_for(lambda: r.keywords(M6).get("$seen"), lambda v: v is True)
    r.click_tool("More")
    r.shot("more-all-3")
    res = r.send("menu-pick Mark as unread")
    assert res.startswith("ok"), res
    for id in (M6, M7, M8):
        assert r.keywords(id).get("$seen") is not True, (id, r.keywords(id))


def twostep(r):
    """Medium 3: the selection stays on the group the reader shows across a join and a split."""
    r.start()
    r.send("act pin " + M6)
    wait_for(r.shell, lambda s: [M7, 2] in s["list_similar"])
    r.send(f"select {M7}")
    r.stack(2)
    r.send("act unpin " + M6)
    wait_for(r.shell, lambda s: [M6, 3] in s["list_similar"])
    r.send("act pin " + M6)
    s = wait_for(r.shell, lambda s: [M7, 2] in s["list_similar"])
    assert s["selected"] == [M7], s["selected"]
    r.send("key e")
    last = r.reader()["last"]
    assert M7 in last and M8 in last and M6 not in last, last


def new_tag(r):
    """Medium 4: New tag puts the tag on the messages the card came up for, or on none."""
    r.start()
    r.send("act pin " + M6)
    wait_for(r.shell, lambda s: [M7, 2] in s["list_similar"])
    r.send(f"select {M6}")
    r.send("key l")
    r.send("menu-pick New tag…")
    assert r.reader()["tag_new"], r.reader()
    r.send("act unpin " + M6)
    wait_for(r.shell, lambda s: [M6, 3] in s["list_similar"])
    r.send("tagnew name Trial")
    status = r.send("tagnew create")
    assert status.startswith("The list changed"), status
    for id in (M6, M7, M8):
        assert not any("trial" in k for k in r.keywords(id)), (id, r.keywords(id))


def tag_view(r):
    """Medium 5: a group in Trash seen from its tag stacks all its messages, labelled."""
    r.start()
    r.send(f"select {GROUP}")
    r.send("key l")
    r.send("menu-pick New tag…")
    r.send("tagnew name Trial")
    r.send("tagnew create")
    r.send("wheel 160 670 0 -850")

    def tree_click(label):
        rows = [row for row in json.loads(r.send("tree")) if row["label"] == label]
        assert rows, label
        row = rows[0]
        r.send(f"click {row['x'] + 44} {row['y'] + row['h'] / 2}")
        time.sleep(0.6)

    tree_click("Trial")
    wait_for(r.shell, lambda s: [GROUP, 3] in s["list_similar"])
    r.send(f"select {GROUP}")
    r.send(f"act-row move:a0-trash {GROUP}")
    tree_click("Blue")
    tree_click("Trial")
    wait_for(r.shell, lambda s: [GROUP, 3] in s["list_similar"])
    r.send(f"select {GROUP}")
    conv = r.stack(3)
    assert r.reader()["scope"] == "All 3", r.reader()["scope"]
    assert len(conv["cards"]) == 3
    r.shot("tag-view-all-3")


def star_display(r):
    """Medium 6: the toolbar's Star says what it does to the group (only m8 starred: Unstar)."""
    r.start()
    r.send("act star " + M8)
    r.send(f"select {GROUP}")
    r.stack(3)
    x, y = r.tool_at("Star")
    r.send(f"hover {x} {y}")
    tip = wait_for(lambda: r.shell()["tip"], lambda t: t, timeout=6)
    assert tip.startswith("Unstar"), tip
    r.shot("star-tip")


def keys(r):
    """Medium 7: Enter goes into the cards in split and narrow alike, E takes that card, the
    keyboard comes back to the list, and Up / Down step between the cards."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    assert json.loads(r.send("thread ring"))["on"]
    r.send("key Up")
    assert json.loads(r.send("thread ring"))["card"] == 1, "Up: the card above"
    r.send("key Down")
    assert json.loads(r.send("thread ring"))["card"] is None, "Down: the open message's card again"
    r.send("key e")
    last = r.reader()["last"]
    assert M6 in last and M7 not in last, last
    # the open message went with its card: the keyboard is back on the list, not on an empty reader
    wait_for(r.shell, lambda s: s["focus"] == "List", timeout=8)
    r.send("key Down")
    assert r.shell()["selected"] != [M6]
    r.shot("split-enter-e")


def keys_narrow(r):
    r.start((520, 480))
    r.send(f"select {GROUP}")
    r.send("key Enter")
    r.stack(3)
    wait_for(lambda: json.loads(r.send("thread ring")), lambda g: g["on"])
    assert r.reader()["scope"] == "This message"
    r.shot("narrow-enter")
    r.send("key e")
    last = r.reader()["last"]
    assert M6 in last and M7 not in last and M8 not in last, last


def preview_enter(r):
    """Low 8: Enter on a stack shown as a layout preview turns its read marks on."""
    r.start((520, 480))
    r.send("act read! " + M6)
    r.send("act unread! " + M8)
    r.send(f"select {GROUP}")
    r.send("resize 1280 800")
    r.stack(3)
    time.sleep(1.5)
    assert r.keywords(M8).get("$seen") is not True, "a passive preview reads nothing"
    r.send("key Enter")
    wait_for(lambda: r.keywords(M8).get("$seen"), lambda v: v is True, timeout=8)


def forward_card(r):
    """Round 4 High 1: More on the ring's card forwards that card's message, never the open one."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    assert json.loads(r.send("thread ring"))["card"] == 1
    r.click_tool("More")
    menu = r.reader()["menu"]
    # the card's own one-message rows (round 5: View source and the rest, on the card)
    assert "Forward as attachment" in menu and "View source" in menu, menu
    r.shot("card-more")
    r.send("menu-pick Forward as attachment")
    names = wait_for(lambda: (r.shell().get("composer") or {}).get("attachment_names"), lambda n: n)
    want = r.send(f"forward-name {M7}")
    assert names == [want] and want != r.send(f"forward-name {M6}"), (names, want)
    r.shot("card-forward")


def row_hold(r):
    """Round 4 High 2: a row's "Archive all 2" held while a member comes back archives nothing."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("thread act 0 archive")
    wait_for(r.shell, lambda s: [GROUP, 2] in s["list_similar"])
    buttons = {b["action"]: (b["x"], b["y"]) for b in json.loads(r.send(f"list-controls {GROUP}"))["buttons"]}
    x, y = buttons["Archive"]
    r.send(f"hover {x - 40} {y}")
    r.send(f"hover {x} {y}")
    time.sleep(0.6)
    r.send(f"down {x} {y}")
    r.send("undo")
    wait_for(r.shell, lambda s: [GROUP, 3] in s["list_similar"])
    r.send(f"up {x} {y}")
    assert r.shell()["status"].startswith("The list changed"), r.shell()["status"]
    assert [GROUP, 3] in r.shell()["list_similar"], "nothing was archived"
    r.shot("row-hold-refused")


def card_restore(r):
    """Round 4 Medium 3: Restore on the ring's card in Trash restores that card, not Archive."""
    tag_view(r)
    r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    x, y = r.tool_at("Archive")
    r.send(f"hover {x} {y}")
    tip = wait_for(lambda: r.shell()["tip"], lambda t: t, timeout=6)
    assert tip.startswith("Restore"), tip
    r.send(f"click {x} {y}")
    last = r.reader()["last"]
    assert last.startswith("move:") and M7 in last and M6 not in last and M8 not in last, last
    r.shot("card-restored")


def held_star(r):
    """Round 4 Medium 4: a held toolbar press keeps the ring, the label and the button's place."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    x, y = r.tool_at("Star")
    r.send(f"down {x} {y}")
    r.shot("held-star")
    assert r.reader()["scope"] == "This message", r.reader()["scope"]
    assert r.tool_at("Star") == [x, y], "the button stays under the pointer"
    time.sleep(0.1)
    r.send(f"up {x} {y}")
    assert r.keywords(M7).get("$flagged") is True
    assert r.keywords(M6).get("$flagged") is not True and r.keywords(M8).get("$flagged") is not True


def held_more_narrow(r):
    r.start((520, 480))
    r.send(f"select {GROUP}")
    r.send("key Enter")
    r.stack(3)
    r.send("key Up")
    x, y = r.tool_at("More")
    before = r.reader()["tools"]
    r.send(f"down {x} {y}")
    r.shot("held-more")
    r.send(f"up {x} {y}")
    assert r.reader()["tools"] == before
    menu = r.reader()["menu"]
    assert "Delete" in menu and "Star" in menu, menu
    r.send("menu-pick Star")
    assert r.keywords(M7).get("$flagged") is True and r.keywords(M6).get("$flagged") is not True


def f6_close(r):
    """Round 4 Medium 5: closing the reader from its toolbar gives the keyboard back to the list."""
    r.start()
    for row in (GROUP, "a0-inbox-m3"):
        r.send(f"select {row}")
        wait_for(r.reader, lambda v: v["shown"] == "ready")
        time.sleep(1.0)
        for _ in range(12):
            r.send("key F6")
            if r.shell()["focus"].startswith("ReaderTool"):
                break
        focus = r.shell()["focus"]
        assert focus.startswith("ReaderTool"), (row, focus)
        r.send("key e")
        wait_for(r.shell, lambda s: s["focus"] == "List", timeout=8)
    r.shot("f6-closed")


def divider(r):
    """Round 4 Medium 6: the ring on a folded divider acts on the whole group, labelled so."""
    run5 = "a0-inbox-m9"
    r.start()
    assert [run5, 5] in r.shell()["list_similar"], r.shell()["list_similar"]
    r.send(f"select {run5}")
    r.stack(5)
    r.send("key Enter")
    r.send("key Up")
    r.send("key Up")
    ring = json.loads(r.send("thread ring"))
    assert ring["on"] and ring["card"] is None, ring
    assert r.reader()["scope"] == "All 5", r.reader()["scope"]
    r.shot("divider-all-5")
    r.send("key e")
    last = r.reader()["last"]
    assert all(f"a0-inbox-m{k}" in last for k in range(9, 14)), last


RUN5 = [f"a0-inbox-m{k}" for k in range(9, 14)]


def avatar(r, id):
    row = next(row for row in json.loads(r.send("list-rows")) if row["id"] == id)
    r.send(f"click {row['x'] + 36} {row['y'] + 27}")


def palette(r, query):
    r.send("key Ctrl+K")
    r.send(f"type {query}")
    time.sleep(0.3)
    r.send("key Enter")


def palette_checked(r):
    """Round 5 High 1: with the list's keyboard on a checked row, the palette and the Ctrl chords
    take that row (as E does), not the group open in the reader."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    avatar(r, RUN5[0])
    s = r.shell()
    assert s["focus"] == "List" and s["checks"], (s["focus"], s["checks"])
    r.shot("checked-bank-row")
    r.send("key Ctrl+U")
    assert all(r.keywords(id).get("$seen") is not True for id in RUN5), "Ctrl+U marked the checked row's five"
    assert r.keywords(M6).get("$seen") is True, "not the open payments"
    palette(r, "Archive")
    last = r.reader()["last"]
    assert all(id in last for id in RUN5) and M6 not in last, last


def compose_card(r, how):
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    assert json.loads(r.send("thread ring"))["card"] == 1
    if how == "palette":
        palette(r, "Forward")
    else:
        r.send(f"key {how}")
    body = wait_for(lambda: json.loads(r.send("composer state")), lambda c: c.get("open") is not False and c.get("body"), timeout=10)["body"]
    # the answer quotes m7: its time (from its file name, HH.MM.SS) in the quoted header, not m6's
    def hhmm(id):
        import re
        h, m = re.search(r"(\d\d)\.(\d\d)\.\d\d", r.send(f"forward-name {id}")).groups()
        return f"{h}:{m}"
    assert hhmm(M7) in body and hhmm(M6) not in body, (hhmm(M7), hhmm(M6), body[:300])
    r.shot(f"compose-{how.replace('+', '-').lower()}")


def compose_palette_forward(r):
    """Round 5 High 2: the palette's Forward answers the ring's card (m7, payment 5997219)."""
    compose_card(r, "palette")


def compose_ctrl_r(r):
    """Round 5 High 2: Ctrl+R replies to the ring's card."""
    compose_card(r, "Ctrl+R")


def compose_ctrl_shift_g(r):
    """Round 5 High 2: Ctrl+Shift+G forwards the ring's card."""
    compose_card(r, "Ctrl+Shift+G")


def header_right_click(r):
    """Round 5 High 3: a right-click on a card's header opens that card's menu."""
    r.start()
    r.send(f"select {GROUP}")
    conv = r.stack(3)
    x0, y0, w, h = conv["viewport"]
    top, head = conv["cards"][1]["screen"]
    r.send(f"rclick {x0 + 120} {(top + head) / 2}")
    menu = r.reader()["menu"]
    assert menu and "Star" in menu, menu
    r.shot("header-menu")
    r.send("menu-pick Star")
    assert r.keywords(M7).get("$flagged") is True and r.keywords(M6).get("$flagged") is not True


def selection_bar_hold(r):
    """Round 5 High 4: the selection bar's Archive held while a member comes back archives nothing."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("thread act 0 archive")
    wait_for(r.shell, lambda s: [GROUP, 2] in s["list_similar"])
    avatar(r, GROUP)
    assert r.shell()["checks"]
    r.send("hover 413 62")
    time.sleep(0.4)
    r.send("down 413 62")
    r.send("undo")
    wait_for(r.shell, lambda s: [GROUP, 3] in s["list_similar"])
    r.send("up 413 62")
    assert r.shell()["status"].startswith("The list changed"), r.shell()["status"]
    assert [GROUP, 3] in r.shell()["list_similar"]
    r.shot("bar-hold-refused")


def conversation_ring(r):
    """Round 5 Medium 5: in an ordinary conversation the toolbar acts on the ringed card, as the
    keys do (Star, then More's Forward as attachment)."""
    conv_row = "a0-inbox-m3"
    r.start()
    r.send(f"select {conv_row}")
    conv = r.stack(3)
    x0, y0, w, h = conv["viewport"]
    # the keyboard into the reader, then p twice: the ring on the first card
    r.send(f"click {x0 + 20} {y0 + 10}")
    r.send("key p")
    r.send("key p")
    ring = json.loads(r.send("thread ring"))
    assert ring["on"] and ring["card"] == 0, ring
    card = r.reader()["conv"]["cards"][0]["id"]
    main = r.reader()["id"]
    before = {id: r.keywords(id).get("$flagged") is True for id in (card, main)}
    r.click_tool("Star")
    after = {id: r.keywords(id).get("$flagged") is True for id in (card, main)}
    assert after[card] != before[card] and after[main] == before[main], (card, main, before, after)
    assert json.loads(r.send("thread ring"))["on"], "the ring stays on the card it acted on"
    r.click_tool("More")
    r.send("menu-pick Forward as attachment")
    names = wait_for(lambda: (r.shell().get("composer") or {}).get("attachment_names"), lambda n: n)
    assert names == [r.send(f"forward-name {card}")], names
    r.shot("conversation-ring")


def restore_key(r):
    """Round 5 Medium 6: E on the ring's card in Trash restores it, as its button says."""
    tag_view(r)
    r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    r.send("key e")
    last = r.reader()["last"]
    assert last.startswith("move:") and M7 in last and M6 not in last, last


def palette_star_label(r):
    """Round 5 Medium 7: the palette's Star says Unstar when the group it acts on has a star."""
    r.start()
    r.send("act star " + M8)
    r.send(f"open {GROUP}")
    r.stack(3)
    r.send("key Ctrl+K")
    r.send("type unstar")
    time.sleep(0.4)
    r.shot("palette-unstar")
    r.send("key Enter")
    for id in (M6, M7, M8):
        assert r.keywords(id).get("$flagged") is not True, (id, "the label said Unstar and so it did")


def card_files(r):
    """The ring's card's More offers its own one-message rows: Save as .eml and View source of m7."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    r.click_tool("More")
    menu = r.reader()["menu"]
    for row in ("View source", "Forward as attachment", "Save as .eml…"):
        assert row in menu, (row, menu)
    r.send("menu-pick View source")
    wait_for(r.reader, lambda v: v["id"] == M7 and "5997219" in (r.shell().get("reader_body") or ""), timeout=10)
    r.shot("card-source")


# ---------------- round 6 ----------------

THREE_SENDERS = [
    ("a0-inbox-m1", "2026-11-01T10:00:00Z", "Jane Doe", "jane@example.net"),
    ("a0-inbox-m2", "2026-11-02T10:00:00Z", "Ken Reed", "ken@example.net"),
    ("a0-inbox-m0", "2026-11-03T10:00:00Z", "Ana Bell", "ana@example.net"),
]


def three_senders(r):
    """An ordinary conversation of three senders (Jane, Ken, Ana; Ana's open), the ring on Jane."""
    fixture = r.work / "three.json"
    fixture.write_text(json.dumps([{
        "id": id, "threadId": "review", "receivedAt": at, "keywords": {}, "mailboxIds": {"a0-inbox": True},
        "subject": "Three senders", "from": [{"name": name, "email": email}], "to": [{"email": "robin@example.com"}],
        "preview": f"Notes from {name}.", "textBody": [{"partId": "b", "type": "text/plain"}],
        "bodyValues": {"b": {"value": f"Notes from {name}."}},
    } for id, at, name, email in THREE_SENDERS]), encoding="utf-8")
    r.start()
    r.send(f"reader-pref thread-from {fixture}")
    r.send("select 0")
    conv = r.stack(3)
    x0, y0, w, h = conv["viewport"]
    r.send(f"click {x0 + 20} {y0 + 10}")
    for _ in range(3):
        ring = json.loads(r.send("thread ring"))
        if ring["on"] and ring["card"] == 0:
            break
        r.send("key p")
    assert json.loads(r.send("thread ring"))["card"] == 0, r.send("thread ring")


def keymenu_card(r):
    """Round 6 High 1: Shift+F10 on a ringed collapsed card opens that card's menu (Archive: m7)."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    assert json.loads(r.send("thread ring"))["card"] == 1
    r.send("key Shift+F10")
    r.shot("keymenu-card")
    res = r.send("menu-pick Archive")
    last = r.reader()["last"]
    assert M7 in last and M6 not in last and M8 not in last, (res, last)


def keymenu_group(r):
    """Round 6 High 1: under "All 3", Shift+F10 opens the group's menu (Pin takes all three)."""
    r.start()
    r.send(f"select {GROUP}")
    conv = r.stack(3)
    x0, y0, w, h = conv["viewport"]
    r.send(f"click {x0 + 20} {y0 + 10}")
    assert r.reader()["scope"] == "All 3", r.reader()["scope"]
    r.send("key Shift+F10")
    r.shot("keymenu-group")
    res = r.send("menu-pick Pin")
    assert res.startswith("ok"), res
    for id in (M6, M7, M8):
        assert r.keywords(id).get("$pinned") is True, (id, r.keywords(id))


def sender_filter(r):
    """Round 6 High 2: More → Filter from this message on Jane's card makes Jane's filter."""
    three_senders(r)
    r.click_tool("More")
    r.send("menu-pick Filter from this message…")
    r.send("menu-pick Always mark as read")
    status = r.shell()["status"].lower()
    assert "jane" in status and "ana" not in status, status


def sender_block(r):
    """Round 6 High 2: More → Block sender on Jane's card asks about Jane."""
    three_senders(r)
    r.click_tool("More")
    r.send("menu-pick Block sender…")
    title = json.loads(r.send("drag-state"))["ask_title"]
    assert title and "jane" in title.lower() and "ana" not in title.lower(), title
    r.shot("block-jane")


def sender_contact(r):
    """Round 6 High 2: More → Add sender to contacts on Jane's card starts Jane's contact."""
    three_senders(r)
    r.click_tool("More")
    r.send("menu-pick Add sender to contacts")
    state = wait_for(lambda: r.send("contacts state"), lambda v: "editing=true" in v, timeout=8)
    assert "jane@example.net" in state and "ana@example.net" not in state, state


def scroll_ring(r):
    """Round 6 High 3: End scrolls the ringed card out of view: the ring goes, Delete takes the
    open message, never the hidden card."""
    conv_row = "a0-inbox-m3"
    r.start((1280, 480))
    r.send(f"select {conv_row}")
    conv = r.stack(3)
    x0, y0, w, h = conv["viewport"]
    r.send(f"click {x0 + 20} {y0 + 10}")
    r.send("key p")
    r.send("key p")
    assert json.loads(r.send("thread ring"))["card"] == 0
    hidden = r.reader()["conv"]["cards"][0]["id"]
    r.send("key End")
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert not json.loads(r.send("thread ring"))["on"], "the ring goes with its card out of view"
    r.click_tool("Delete")
    last = r.reader()["last"]
    assert hidden not in last and conv_row in last, (hidden, last)


def group_answers_newest(r):
    """Round 6 High 4: under "All 3" Forward answers the newest (m6), even after m7 was opened
    for its source, and says so."""
    r.start()
    r.send(f"select {GROUP}")
    conv = r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    r.click_tool("More")
    r.send("menu-pick View source")
    wait_for(r.reader, lambda v: v["id"] == M7, timeout=10)
    r.send("key Escape")
    x0, y0, w, h = r.stack(3)["viewport"]
    r.send(f"click {x0 + 20} {y0 + 10}")
    assert r.reader()["scope"] == "All 3", r.reader()["scope"]
    r.send("key Ctrl+Shift+G")
    body = wait_for(lambda: json.loads(r.send("composer state")), lambda c: c.get("open") is not False and c.get("body"), timeout=10)["body"]
    import re
    def hhmm(id):
        h, m = re.search(r"(\d\d)\.(\d\d)\.\d\d", r.send(f"forward-name {id}")).groups()
        return f"{h}:{m}"
    assert hhmm(M6) in body and hhmm(M7) not in body, (hhmm(M6), hhmm(M7), body[:300])


def undo_unread(r):
    """Round 6 Medium 5: an unread card archived and brought back by Undo stays unread and one line."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("act unread! " + M8)
    r.send("key Enter")
    for _ in range(4):
        if json.loads(r.send("thread ring"))["card"] == 0:
            break
        r.send("key Up")
    assert json.loads(r.send("thread ring"))["card"] == 0
    r.send("key e")
    wait_for(r.shell, lambda s: [GROUP, 2] in s["list_similar"])
    r.send("key Ctrl+Z")
    wait_for(r.shell, lambda s: [GROUP, 3] in s["list_similar"])
    conv = r.stack(3)
    time.sleep(2.0)
    assert r.keywords(M8).get("$seen") is not True, r.keywords(M8)
    card = next(c for c in r.reader()["conv"]["cards"] if c["id"] == M8)
    assert not card["open"], card
    r.shot("undo-unread")


def undo_unread_conversation(r):
    """Round 6 Medium 5 (ordinary conversation): a deleted unread card comes back unread."""
    conv_row = "a0-inbox-m3"
    r.start()
    r.send(f"select {conv_row}")
    conv = r.stack(3)
    first = conv["cards"][0]["id"]
    r.send(f"act unread! {first}")
    r.send("thread act 0 delete")
    wait_for(lambda: r.reader()["conv"], lambda c: c and len(c["cards"]) == 2)
    r.send("undo")
    wait_for(lambda: r.reader()["conv"], lambda c: c and len(c["cards"]) == 3, timeout=10)
    time.sleep(2.0)
    assert r.keywords(first).get("$seen") is not True, r.keywords(first)


def undo_unread_unified(r):
    """Round 6 Medium 5 (unified Inbox): an unread member archived from its card and undone stays unread."""
    r.start()
    r.send("settings open")
    r.send("settings tab account")
    r.send("settings set enableUnifiedMailbox on")
    r.send("settings close")
    r.send("folder __unified")
    s = wait_for(r.shell, lambda s: s["list_similar"], timeout=20)
    row, n = s["list_similar"][0]
    r.send(f"select {row}")
    conv = r.stack(n)
    oldest = conv["cards"][0]["id"]
    r.send(f"act unread! {oldest}")
    r.send("key Enter")
    for _ in range(6):
        if json.loads(r.send("thread ring"))["card"] == 0:
            break
        r.send("key Up")
    assert json.loads(r.send("thread ring"))["card"] == 0
    r.send("key e")
    wait_for(r.shell, lambda s: [row, n - 1] in s["list_similar"] or n == 2)
    r.send("key Ctrl+Z")
    wait_for(r.shell, lambda s: [row, n] in s["list_similar"], timeout=10)
    r.stack(n)
    time.sleep(2.0)
    assert r.keywords(oldest).get("$seen") is not True, r.keywords(oldest)


def source_keeps_view(r):
    """Round 6 Medium 6: View source on the ringed card and back keeps "This message"; Star then
    takes m7 alone."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    assert r.reader()["scope"] == "This message"
    r.click_tool("More")
    r.send("menu-pick View source")
    wait_for(r.reader, lambda v: v["id"] == M7, timeout=10)
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert r.reader()["scope"] == "This message", r.reader()["scope"]
    r.send("key Escape")
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert r.reader()["scope"] == "This message", r.reader()["scope"]
    r.shot("source-back")
    r.click_tool("Star")
    assert r.keywords(M7).get("$flagged") is True
    assert r.keywords(M6).get("$flagged") is not True and r.keywords(M8).get("$flagged") is not True


def summary_counts_emails(r):
    """Round 6 Low 7: two groups of three and five checked: the summary counts 8 emails."""
    r.start()
    avatar(r, GROUP)
    avatar(r, RUN5[0])
    s = wait_for(r.shell, lambda s: s["reader"] == "2 selected")
    assert s.get("reader_emails") == 8, s.get("reader_emails")
    r.shot("summary-8")


def demo_undo_card(r):
    """Round 6 Low 8: a card deleted from an ordinary conversation and undone is there on reopening."""
    conv_row = "a0-inbox-m3"
    r.start()
    r.send(f"select {conv_row}")
    conv = r.stack(3)
    first = conv["cards"][0]["id"]
    r.send("thread act 0 delete")
    wait_for(lambda: r.reader()["conv"], lambda c: c and len(c["cards"]) == 2)
    r.send("undo")
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send(f"select {conv_row}")
    conv = r.stack(3)
    assert first in [c["id"] for c in conv["cards"]]


def forwarded_times(r):
    """The quoted body of the composer that opened, and each Payment edited member's time in it."""
    import re
    body = wait_for(lambda: json.loads(r.send("composer state")), lambda c: c.get("open") is not False and c.get("body"), timeout=10)["body"]
    def hhmm(id):
        h, m = re.search(r"(\d\d)\.(\d\d)\.\d\d", r.send(f"forward-name {id}")).groups()
        return f"{h}:{m}"
    return body, {id: hhmm(id) in body for id in (M6, M7, M8)}


def resize_ring(r):
    """Round 7 High 1: a smaller window takes the ringed m7 out of view: the toolbar says All 3,
    and S stars the whole group and F forwards the newest, never the hidden m7."""
    r.start((520, 800))
    r.send(f"select {GROUP}")
    r.send("key Enter")
    r.stack(3)
    wait_for(lambda: json.loads(r.send("thread ring")), lambda g: g["on"])
    for _ in range(4):
        if json.loads(r.send("thread ring"))["card"] == 0:
            break
        r.send("key Up")
    r.send("key Enter")
    r.send("key Down")
    r.send("key Home")
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert json.loads(r.send("thread ring"))["card"] == 1, r.send("thread ring")
    assert r.reader()["scope"] == "This message", r.reader()["scope"]
    r.shot("resize-ring-big")
    r.send("resize 520 480")
    time.sleep(0.6)
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert r.reader()["scope"] == "All 3", r.reader()["scope"]
    r.shot("resize-ring-small")
    r.send("key s")
    wait_for(lambda: r.keywords(M6), lambda k: k.get("$flagged") is True, timeout=5)
    assert all(r.keywords(id).get("$flagged") is True for id in (M6, M7, M8)), [r.keywords(id) for id in (M6, M7, M8)]
    r.send("key f")
    body, times = forwarded_times(r)
    assert times[M6] and not times[M7], (times, body[:300])


def undo_singleton(r):
    """Round 7 Medium 2: archive one of three, mark the older one left unread, archive it (the group
    breaks to one message), Undo: it comes back one line and still unread."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    for _ in range(4):
        if json.loads(r.send("thread ring"))["card"] == 0:
            break
        r.send("key Up")
    assert json.loads(r.send("thread ring"))["card"] == 0
    r.send("key e")
    wait_for(r.shell, lambda s: [GROUP, 2] in s["list_similar"])
    r.stack(2)
    for _ in range(4):
        if json.loads(r.send("thread ring"))["card"] == 0:
            break
        r.send("key Up")
    ring = json.loads(r.send("thread ring"))
    assert ring["on"] and ring["card"] == 0, ring
    r.send("key Ctrl+U")
    wait_for(lambda: r.keywords(M7), lambda k: k.get("$seen") is not True, timeout=5)
    r.shot("singleton-unread")
    r.send("key e")
    wait_for(r.shell, lambda s: not any(g[0] == GROUP for g in s["list_similar"]))
    r.send("key Ctrl+Z")
    wait_for(r.shell, lambda s: [GROUP, 2] in s["list_similar"], timeout=10)
    r.stack(2)
    time.sleep(2.0)
    assert r.keywords(M7).get("$seen") is not True, r.keywords(M7)
    card = next(c for c in r.reader()["conv"]["cards"] if c["id"] == M7)
    assert not card["open"], card
    r.shot("singleton-undone")


def source_banner_close(r):
    """Round 7 Nonblocking 3: View source on the ringed m7, then a click on the banner's Close:
    "This message" stays and Star takes m7 alone, as Escape and Back to message do."""
    r.start()
    r.send(f"select {GROUP}")
    r.stack(3)
    r.send("key Enter")
    r.send("key Up")
    assert r.reader()["scope"] == "This message"
    r.click_tool("More")
    r.send("menu-pick View source")
    wait_for(r.reader, lambda v: v["id"] == M7, timeout=10)
    r.send(f"screenshot {r.work / 'frame.png'}")
    def close_rect(s):
        for b in s.get("reader_banners") or []:
            for a in b["actions"]:
                if a["id"] == "close" and a["rect"]:
                    return a["rect"]
    x, y, w, h = wait_for(lambda: close_rect(r.shell()), lambda c: c, timeout=10)
    r.send(f"click {x + w / 2} {y + h / 2}")
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert not close_rect(r.shell()), "the source banner closed"
    assert r.reader()["scope"] == "This message", r.reader()["scope"]
    r.shot("banner-closed")
    r.click_tool("Star")
    assert r.keywords(M7).get("$flagged") is True
    assert r.keywords(M6).get("$flagged") is not True and r.keywords(M8).get("$flagged") is not True


def summary_mixed(r):
    """Round 7 Nonblocking 4: a group of three and an ordinary conversation of three checked: the
    summary counts 6 emails, as the Delete confirmation does."""
    r.start()
    avatar(r, GROUP)
    avatar(r, "a0-inbox-m3")
    s = wait_for(r.shell, lambda s: s["reader"] == "2 selected")
    assert s.get("reader_emails") == 6, s.get("reader_emails")
    r.shot("summary-6")


def list_menu_newest(r):
    """Round 7 Nonblocking 5: a group row's menu says Reply to newest, Reply all to newest and
    Forward newest, and Forward newest quotes m6."""
    r.start()
    row = next(row for row in json.loads(r.send("list-rows")) if row["id"] == GROUP)
    r.send(f"rclick {row['x'] + 160} {row['y'] + 27}")
    menu = wait_for(lambda: r.reader()["menu"], lambda m: m, timeout=5)
    assert menu[:3] == ["Reply to newest", "Reply all to newest", "Forward newest"], menu
    r.shot("list-menu-newest")
    res = r.send("menu-pick Forward newest")
    assert res.startswith("ok"), res
    body, times = forwarded_times(r)
    assert times[M6] and not times[M7] and not times[M8], (times, body[:300])


ROUND7 = [resize_ring, undo_singleton, source_banner_close, summary_mixed, list_menu_newest]


# ---------------- round 8 ----------------

def plain_thread(r, name, messages):
    """A plain-text thread for the demo's next open (`reader-pref thread-from`): native text cards."""
    fixture = r.work / f"{name}.json"
    fixture.write_text(json.dumps([{
        "id": id, "threadId": thread, "receivedAt": at, "keywords": {"$seen": True} if similar else {},
        "mailboxIds": {"a0-inbox": True}, "subject": subject, "from": [{"name": who, "email": email}],
        "to": [{"email": "robin@example.com"}], "preview": subject, "textBody": [{"partId": "b", "type": "text/plain"}],
        "bodyValues": {"b": {"value": "\n".join(f"{who} {n}, item {k} for the meeting." for k in range(1, 11))}},
        **({"__similar": True} if similar else {}),
    } for id, thread, at, subject, who, email, n, similar in messages]), encoding="utf-8")
    r.send(f"reader-pref thread-from {fixture}")


def text_point(r, i):
    """A point in card `i`'s text (below its header), on screen."""
    conv = r.reader()["conv"]
    x0, y0, w, h = conv["viewport"]
    top, head = conv["cards"][i]["screen"]
    return x0 + 120, head + 30


def ring_to(r, card):
    for _ in range(10):
        if json.loads(r.send("thread ring"))["card"] == card:
            return
        r.send("key Up")
    assert json.loads(r.send("thread ring"))["card"] == card


def text_menu_scrolled(r):
    """Round 8 High: a click in m8's text, then End takes m8 out of view: "All 3", and Shift+F10
    opens the group's menu (the reader's scope, as the toolbar): its Star stars all three, never m8
    alone. (The review's Delete took m8 alone; Star shows the same target without a dialog.)"""
    r.start((520, 480))
    plain_thread(r, "native", [(id, f"distinct-{k}", f"2026-11-0{k + 1}T10:00:00Z", "Payment edited", "no.reply",
                                "no.reply@pay.example.net", 8 - k, True) for k, id in enumerate((M8, M7, M6))])
    r.send(f"select {GROUP}")
    r.send("key Enter")
    r.stack(3)
    ring_to(r, 0)
    r.send("key Enter")
    r.send("key Home")
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert r.reader()["conv"]["cards"][0]["open"], r.reader()["conv"]["cards"][0]
    x, y = text_point(r, 0)
    r.send(f"click {x} {y}")
    r.send("key End")
    r.send(f"screenshot {r.work / 'frame.png'}")
    conv = r.reader()["conv"]
    assert conv["cards"][0]["screen"][1] < conv["viewport"][1], conv["cards"][0]
    assert r.reader()["scope"] == "All 3", r.reader()["scope"]
    r.send("key Shift+F10")
    r.shot("text-menu-scrolled")
    res = r.send("menu-pick Star")
    assert res.startswith("ok"), res
    time.sleep(0.5)
    flagged = [id for id in (M6, M7, M8) if r.keywords(id).get("$flagged") is True]
    assert flagged == [M6, M7, M8], (res, flagged)


def text_click_then_ring(r):
    """Round 8 High: in a nine-message conversation, a click in Sender 0's text, then N three times
    rings Sender 3: Shift+F10's Delete trashes Sender 3, never Sender 0."""
    ids = [f"a0-inbox-m{20 + k}" for k in range(8)] + ["a0-inbox-m0"]
    r.start((1280, 480))
    plain_thread(r, "long", [(id, "longtest", f"2026-11-0{k + 1}T10:00:00Z", f"Agenda {k}", f"Sender {k}",
                              f"person{k}@example.net", k, False) for k, id in enumerate(ids)])
    r.send("select 0")
    conv = r.stack(9)
    x0, y0, w, h = conv["viewport"]
    r.send(f"click {x0 + 20} {y0 + 10}")
    for _ in range(12):
        if json.loads(r.send("thread ring"))["card"] == 0:
            break
        r.send("key p")
    r.send(f"screenshot {r.work / 'frame.png'}")
    x, y = text_point(r, 0)
    r.send(f"click {x} {y}")
    for _ in range(3):
        r.send("key n")
    r.send(f"screenshot {r.work / 'frame.png'}")
    ring = json.loads(r.send("thread ring"))
    assert ring["on"] and ring["card"] == 3, ring
    r.send("key Shift+F10")
    r.shot("text-click-then-ring")
    res = r.send("menu-pick Delete")
    assert ids[3] in res and ids[0] not in res, res


def more_tab_then_p(r):
    """Round 8 Low: Shift+Tab to More, then P: the keyboard comes back to the cards and the ring
    shows on m8 ("This message"); S stars m8 alone."""
    r.start()
    r.send(f"select {GROUP}")
    r.send("key Enter")
    r.stack(3)
    r.send("key Up")
    for _ in range(8):
        if r.shell()["focus"] == "ReaderTool(More)":
            break
        r.send("key Shift+Tab")
    assert r.shell()["focus"] == "ReaderTool(More)", r.shell()["focus"]
    r.send("key p")
    r.send(f"screenshot {r.work / 'frame.png'}")
    ring = json.loads(r.send("thread ring"))
    assert ring["on"] and ring["card"] == 0, ring
    assert r.reader()["scope"] == "This message", r.reader()["scope"]
    r.shot("more-tab-p")
    r.send("key s")
    assert r.keywords(M8).get("$flagged") is True
    assert r.keywords(M6).get("$flagged") is not True and r.keywords(M7).get("$flagged") is not True


ROUND8 = [text_menu_scrolled, text_click_then_ring, more_tab_then_p]


# ---------------- round 9 ----------------

def header_point(r, i):
    """A point on card `i`'s header line (its sender), on screen."""
    conv = r.reader()["conv"]
    x0, y0, w, h = conv["viewport"]
    top, head = conv["cards"][i]["screen"]
    return x0 + w * 0.55, (top + head) / 2


def collapse_then_open(r, text_click):
    """At 450×480 with plain text: expand m8, (click once in its text,) collapse m8 by its header,
    expand m7 by its header. "All 3", and Shift+F10 is the group's menu: its Delete moves nothing
    by itself and asks about all three; confirmed, all three go."""
    r.start((450, 480))
    plain_thread(r, "native", [(id, f"distinct-{k}", f"2026-11-0{k + 1}T10:00:00Z", "Payment edited", "no.reply",
                                "no.reply@pay.example.net", 8 - k, True) for k, id in enumerate((M8, M7, M6))])
    r.send(f"select {GROUP}")
    r.send("key Enter")
    r.stack(3)
    ring_to(r, 0)
    r.send("key Enter")
    r.send("key Home")
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert r.reader()["conv"]["cards"][0]["open"], r.reader()["conv"]["cards"][0]
    if text_click:
        x, y = text_point(r, 0)
        r.send(f"click {x} {y}")
    # (each click a moment after the last: never read as a double click)
    time.sleep(0.8)
    x, y = header_point(r, 0)
    r.send(f"click {x} {y}")
    r.send(f"screenshot {r.work / 'frame.png'}")
    wait_for(lambda: r.reader()["conv"]["cards"], lambda c: not c[0]["open"], timeout=5)
    time.sleep(0.8)
    x, y = header_point(r, 1)
    r.send(f"click {x} {y}")
    r.send(f"screenshot {r.work / 'frame.png'}")
    cards = wait_for(lambda: r.reader()["conv"]["cards"], lambda c: c[1]["open"] and not c[0]["open"], timeout=5)
    assert r.reader()["scope"] == "All 3", r.reader()["scope"]
    assert not json.loads(r.send("thread ring"))["on"]
    r.send("key Shift+F10")
    menu = wait_for(lambda: r.reader()["menu"], lambda m: m, timeout=5)
    r.shot("menu-click" if text_click else "menu-control")
    assert "Pin" in menu and "Select all" not in menu, menu
    res = r.send("menu-pick Delete")
    assert res.startswith("ok"), res
    time.sleep(0.5)
    gone = [id for id in (M6, M7, M8) if r.send(f"keywords {id}").startswith("no message")]
    assert gone == [], (res, gone)
    # the three-message question is up: confirmed, it moves the whole group, m6, m7 and m8
    r.shot("question-click" if text_click else "question-control")
    answer = r.send("fask yes")
    assert answer.startswith("ok"), answer
    time.sleep(0.5)
    gone = [id for id in (M6, M7, M8) if r.send(f"keywords {id}").startswith("no message")]
    assert gone == [M6, M7, M8], (answer, gone)


def collapse_then_open_after_text_click(r):
    """Round 9 High: an earlier click in m8's text no longer makes m8 the keyboard menu's target
    once m8 is collapsed and m7 opened by their headers."""
    collapse_then_open(r, True)


def collapse_then_open_control(r):
    """Round 9 High (control): the same pixels without the earlier click: the group's menu."""
    collapse_then_open(r, False)


ROUND9 = [collapse_then_open_after_text_click, collapse_then_open_control]


# ---------------- round 10 ----------------

def expanded_m8(r):
    """450×480, plain text: the group open by Enter, its oldest card m8 expanded, the view at the top."""
    r.start((450, 480))
    plain_thread(r, "native", [(id, f"distinct-{k}", f"2026-11-0{k + 1}T10:00:00Z", "Payment edited", "no.reply",
                                "no.reply@pay.example.net", 8 - k, True) for k, id in enumerate((M8, M7, M6))])
    r.send(f"select {GROUP}")
    r.send("key Enter")
    r.stack(3)
    ring_to(r, 0)
    r.send("key Enter")
    r.send("key Home")
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert r.reader()["conv"]["cards"][0]["open"], r.reader()["conv"]["cards"][0]


def blank_point(r):
    """Blank space at the top of the reader's view (the subject line)."""
    x0, y0, w, h = r.reader()["conv"]["viewport"]
    return x0 + 20, y0 + 10


def command_then_menu(r, text_click, how):
    """Click once in m8's text (or blank space), run a command by the palette or a chord: it acts on
    "All 3". Shift+F10 is then the group's menu, never m8's: its Delete asks about all three."""
    expanded_m8(r)
    x, y = text_point(r, 0) if text_click else blank_point(r)
    r.send(f"click {x} {y}")
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert r.reader()["scope"] == "All 3", r.reader()["scope"]
    assert not json.loads(r.send("thread ring"))["on"]
    if how == "palette":
        palette(r, "star")
        wait_for(lambda: [r.keywords(id).get("$flagged") for id in (M6, M7, M8)], lambda f: f == [True] * 3, timeout=5)
    else:
        r.send("key Ctrl+U")
        wait_for(lambda: r.keywords(M6), lambda k: k.get("$seen") is not True, timeout=5)
    time.sleep(0.8)
    r.send("key Shift+F10")
    menu = wait_for(lambda: r.reader()["menu"], lambda m: m, timeout=5)
    r.shot(f"{how}-menu-{'click' if text_click else 'control'}")
    assert "Pin" in menu and "Select all" not in menu, menu
    res = r.send("menu-pick Delete")
    assert res.startswith("ok"), res
    time.sleep(0.5)
    gone = [id for id in (M6, M7, M8) if r.send(f"keywords {id}").startswith("no message")]
    assert gone == [], (res, gone)
    answer = r.send("fask yes")
    assert answer.startswith("ok"), answer
    time.sleep(0.5)
    gone = [id for id in (M6, M7, M8) if r.send(f"keywords {id}").startswith("no message")]
    assert gone == [M6, M7, M8], (answer, gone)


def palette_star_after_text_click(r):
    """Round 10 High: a click in m8's text, then Ctrl+K "star" Enter: Shift+F10 is the group's menu."""
    command_then_menu(r, True, "palette")


def palette_star_control(r):
    """Round 10 High (control): the same after a click in blank space."""
    command_then_menu(r, False, "palette")


def ctrl_u_after_text_click(r):
    """Round 10 High: a click in m8's text, then Ctrl+U: Shift+F10 is the group's menu."""
    command_then_menu(r, True, "ctrl-u")


def ctrl_u_control(r):
    """Round 10 High (control): the same after a click in blank space."""
    command_then_menu(r, False, "ctrl-u")


def unread_sticks_on_shown_card(r):
    """Round 10 Medium: "All 3", Ctrl+U with m8 expanded in view: m8 stays unread (no automatic
    mark while it shows), then collapsing and opening it again reads it as usual."""
    expanded_m8(r)
    x, y = blank_point(r)
    r.send(f"click {x} {y}")
    assert r.reader()["scope"] == "All 3", r.reader()["scope"]
    r.send("key Ctrl+U")
    wait_for(lambda: r.keywords(M6), lambda k: k.get("$seen") is not True, timeout=5)
    time.sleep(3.5)
    r.send(f"screenshot {r.work / 'frame.png'}")
    assert r.reader()["conv"]["cards"][0]["open"]
    assert r.keywords(M8).get("$seen") is not True, r.keywords(M8)
    r.shot("unread-kept")


ROUND10 = [palette_star_after_text_click, palette_star_control, ctrl_u_after_text_click, ctrl_u_control, unread_sticks_on_shown_card]


ROUND6 = [keymenu_card, keymenu_group, sender_filter, sender_block, sender_contact, scroll_ring, group_answers_newest,
          undo_unread, undo_unread_conversation, undo_unread_unified, source_keeps_view, summary_counts_emails, demo_undo_card]


SCENARIOS = ROUND10 + ROUND9 + ROUND8 + ROUND7 + ROUND6 + [palette_checked, compose_palette_forward, compose_ctrl_r, compose_ctrl_shift_g, header_right_click,
             selection_bar_hold, conversation_ring, restore_key, palette_star_label, card_files,
             forward_card, row_hold, card_restore, held_star, held_more_narrow, f6_close, divider,
             ring_click, more_frozen, more_whole, twostep, new_tag, tag_view, star_display, keys, keys_narrow, preview_enter]


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--work", type=Path)
    parser.add_argument("--only", action="append")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    work = (args.work or Path(tempfile.mkdtemp(prefix="mdmail-group-scope-"))).resolve()
    failed = []
    for scenario in SCENARIOS:
        if args.only and scenario.__name__ not in args.only:
            continue
        run = Run(args.exe.resolve(), out, work, scenario.__name__)
        try:
            scenario(run)
            print(f"ok   {scenario.__name__}")
        except Exception:
            failed.append(scenario.__name__)
            print(f"FAIL {scenario.__name__}\n{traceback.format_exc()}")
        finally:
            run.app.close()
    sys.exit(1 if failed else 0)

"""Group similar emails (docs/mockups/fx-group-similar.html, option A) in the demo.

The demo Inbox has a run of three "Payment edited" notices from no.reply@pay.example.net right
under the "Photos from the offsite" conversation (`ui/demo.rs` SIMILAR_RUN). This renders the
list with the collapsed group, the group open in the reading pane, a 520 x 480 window (the list,
then the group full width with Back) and Settings > Message list, in light and dark, and checks
that the row folds three messages and that opening it stacks three cards.

    python tools/mockshot/group_similar_probe.py --exe target/debug/mdmail.exe --out docs/reviews/group-similar

The app runs with MDMAIL_AUTOMATION=1 MDMAIL_DEMO=1 on a fresh profile in a scratch folder (--work,
a new temporary one by default), as a background window (`mockshot.App`): never the real profile.
The pictures are copied to --out.
"""
import argparse
import json
from pathlib import Path
import shutil
import tempfile
import time

from catchup_probe import wait_for
from mockshot import App, free_port

GROUP = "a0-inbox-m6"


def run(exe, out, work, theme, private_desktop):
    work = work / theme
    work.mkdir(parents=True, exist_ok=True)
    app = App(exe, work, free_port(8893), "group-similar", "1", private_desktop=private_desktop)

    def send(command):
        result = app.send(command)
        assert not result.startswith(("usage", "error", "refused", "no ", "timeout")), (command, result)
        return result

    def shell():
        return json.loads(send("shell"))

    def shot(name):
        png = work / f"{name}-{theme}.png"
        send(f"screenshot {png}")
        shutil.copyfile(png, out / png.name)

    try:
        send("resize 1280 800")
        send(f"theme {theme}")
        state = wait_for(shell, lambda s: s["list_loaded"] > 0 and s["list_similar"], timeout=20)
        assert [GROUP, 3] in state["list_similar"], state["list_similar"]
        time.sleep(0.5)
        shot("list")

        send(f"select {GROUP}")
        send(f"open {GROUP}")
        conv = wait_for(lambda: json.loads(send("reader")).get("conv"), lambda c: c and len(c["cards"]) == 3, timeout=20)
        assert [k["open"] for k in conv["cards"]] == [False, False, True], conv
        time.sleep(1.0)
        # the toolbar acts on the whole group while the list row has the keyboard: "All 3"
        shot("open")

        # Enter goes into the cards: the toolbar and keys act on that message ("This message")
        send("key Enter")
        ring = wait_for(lambda: json.loads(send("thread ring")), lambda r: r["on"], timeout=10)
        assert ring["on"], ring
        time.sleep(0.5)
        shot("enter-this-message")
        # Escape goes back to the row, the group still open ("All 3" again)
        send("key Escape")
        wait_for(lambda: json.loads(send("thread ring")), lambda r: not r["on"], timeout=10)

        # a card archived on its own: it leaves the row and the stack together
        send("thread act 0 archive")
        wait_for(shell, lambda s: [GROUP, 2] in s["list_similar"], timeout=10)
        conv = wait_for(lambda: json.loads(send("reader")).get("conv"), lambda c: c and len(c["cards"]) == 2, timeout=10)
        time.sleep(0.6)
        shot("card-archived")
        # and Undo brings it back to both
        send("undo")
        wait_for(shell, lambda s: [GROUP, 3] in s["list_similar"], timeout=10)
        wait_for(lambda: json.loads(send("reader")).get("conv"), lambda c: c and len(c["cards"]) == 3, timeout=10)
        time.sleep(0.6)
        shot("card-undone")

        # a narrow window: the list alone; the group opens full width with Back, as a conversation
        send("back")
        send("resize 520 480")
        send(f"select {GROUP}")
        send("scroll-list 300")
        time.sleep(0.6)
        shot("narrow-list")
        send(f"open {GROUP}")
        wait_for(shell, lambda s: s["reading"], timeout=10)
        time.sleep(1.0)
        shot("narrow-open")
        send("back")

        send("resize 1280 800")
        send("settings open")
        send("settings tab message_list")
        time.sleep(0.8)
        shot("settings")
        send("settings close")
        s = shell()
        assert s["background"] and not app.foreground, s
    finally:
        app.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    parser.add_argument("--work", type=Path, help="scratch folder for the profile and the raw pictures")
    parser.add_argument("--private-desktop", action="store_true")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    work = (args.work or Path(tempfile.mkdtemp(prefix="mdmail-group-similar-"))).resolve()
    for theme in args.theme or ("light", "dark"):
        run(args.exe.resolve(), out, work, theme, args.private_desktop)
        print(f"{theme}: a group of three, stacked when opened")

"""swap_measure: what a content swap looked like in a `flicker.py ... swap` recording.

  python tools/flicker/swap_measure.py OUT/<theme>/swap [--min 0.002]

Reads the app recording (`app/frames.csv`, `app/events.csv`, `app/fNNNNN.png`). Each `rec mark
step-N what` opens a step that runs to the next mark. For every step it reports the frames the
window drew, the first frame's delay after the input, the frames that changed more than 0.5% of the window (a swap is one; a
glide of a 3 px indicator is not), and the MIXED frames: a frame that differs from the picture before the step and from the
picture the step settled on by more than `--min` of the window's pixels. A swap in one frame has
none; a cross-fade has one per frame of the fade. A `rec mark gap` ends the step before it (set-up that is not measured). The `idle-start` mark's tail (after 0.6 s) must
have no frames at all.
"""
import argparse, csv, json
from pathlib import Path

import numpy as np
from PIL import Image

ap = argparse.ArgumentParser()
ap.add_argument("case")
ap.add_argument("--min", type=float, default=0.002)
a = ap.parse_args()
d = Path(a.case)
meta = json.loads((d / "meta.json").read_text())
qpf = meta["qpf"]
fr = [dict(r) for r in csv.DictReader(open(d / "app" / "frames.csv"))]
ev = [r for r in csv.DictReader(open(d / "app" / "events.csv"))]
marks = [(int(e["qpc"]), e["what"][len("cmd rec mark "):] if e["what"].startswith("cmd rec mark ") else None) for e in ev]
marks = [(q, w) for q, w in marks if w]
ms = lambda q0, q1: (q1 - q0) * 1000 / qpf
end = int(fr[-1]["qpc"]) + 1 if fr else 0

def px(i):
    return np.asarray(Image.open(d / "app" / f"f{int(fr[i]['idx']):05d}.png").convert("RGB"), dtype=np.int16)

rows = ["| step | frames | frames changing >0.5% of the window | first frame ms | span ms | mixed frames |", "|---|---|---|---|---|---|"]
tot_mixed = 0
for k, (q, what) in enumerate(marks):
    q1 = marks[k + 1][0] if k + 1 < len(marks) else end
    idx = [i for i, f in enumerate(fr) if q <= int(f["qpc"]) < q1]
    if what == "gap": continue
    if what == "idle-start":
        tail = [i for i in idx if ms(q, int(fr[i]["qpc"])) > 600]
        rows.append(f"| idle tail (after 0.6 s) | {len(tail)} | | | | |")
        continue
    if not idx:
        rows.append(f"| {what} | 0 | | | | |"); continue
    before = px(idx[0] - 1) if idx[0] > 0 else None
    after = px(idx[-1])
    h, w = after.shape[:2]
    mixed = 0
    wide = 0
    prev = before
    for i in idx:
        f = px(i)
        if prev is not None and (np.abs(f - prev).max(axis=2) > 24).sum() > 0.005 * w * h: wide += 1
        prev = f
    for i in idx[:-1]:
        f = px(i)
        thr = a.min * w * h
        db = (np.abs(f - before).max(axis=2) > 24).sum() if before is not None else 0
        da = (np.abs(f - after).max(axis=2) > 24).sum()
        if db > thr and da > thr: mixed += 1
    tot_mixed += mixed
    rows.append(f"| {what} | {len(idx)} | {wide} | {ms(q, int(fr[idx[0]]['qpc'])):.1f} | {ms(int(fr[idx[0]]['qpc']), int(fr[idx[-1]]['qpc'])):.1f} | {mixed} |")
rows.append(f"| **total mixed** | | | | | **{tot_mixed}** |")
out = "\n".join(rows)
(d / "swap.md").write_text(out + "\n", encoding="utf-8")
print(out)

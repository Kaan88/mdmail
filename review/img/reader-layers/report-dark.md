| S | check | result | detail |
|---|---|---|---|
| setup | pages are layers | pass | {"mode": "layers", "reader_layered": true, "pages": [{"page": "Reader", "slot": [727.0, 324.25, 529.0, 320.0]}], "over": null, "held": null, "covered_somewhere": false, "frames": {"committed": 3, "whole": 0}, "ground": "#202020"} |
| S10 | cold open to revealed | pass | 501 ms |
| S4 | first HTML message: no light block in the slot | pass | slot [727.0, 324.25, 529.0, 320.0] |
| S1 | row menu over the page: page live (Shown, no still, no capture) | pass | place Shown still False captures 0 |
| S2 | page gets the pointer beside an open menu | pass | moves 1 |
| S2 | page keeps animating under an open menu | pass | 72 animation frames in 0.5 s |
| S1 | right-click in the page opens the body menu over it | pass | place Shown |
| S1 | palette over the page: page live | pass | place Shown |
| S1 | no cover capture in the whole run | pass | captures 0 |
| reset | layers rebuilt: the page shows again in its slot | pass | rebuild ok, mean difference in the slot 0.0, mode layers |
| S6 | a click in the page is the page's | pass | over Reader held None |
| S7 | the wheel over the page scrolls it | pass | wheel events 1, scrollY 0 -> 83 |
| S3 | resize: the page never draws past its slot's edge (composed frames) | pass | 130 frames (130 with the page), past the edge: [] |
| S3 | resize: frames where the page lags its growing slot (its ground shows at the edge) | pass | 60 of 130 (informational: the ground is the page's own background on a real page); host: 49 layer commits, 48 with the whole frame |
| S4 | messages in a row: no light frame in the slot | pass | 85 frames, light [] |
| S5 | conversation pages are cut to the reader's view | pass | 1 pages at the top, 1 after the scroll, outside the view []; view [667.0, 85.0, 613.0, 715.0] |
| S10 | warm open to revealed | pass | 274 ms (cold 501 ms) |
| S4 | file preview (PDF) shown | pass | {"key":"ff-1","name":"Quarterly report.pdf","web":true,"web_error":null,"web_started":true,"views":1,"scroll":0.0,"scroll_limit":0.0,"text_draw_us":0,"placement":"Shown","slot_bottom":786.0,"covered_s |

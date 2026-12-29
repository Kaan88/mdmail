# Design

- The **approved boards** (2026-11-16) are the `.dc.html` files here: plain HTML with inline styles. Values come from `renderVals()`: `t` is
  the palette, `I` holds the icon paths. `{{ x }}` inserts, `sc-for` repeats, `dc-import` embeds another board.
- The **screens mdmail is checked against** are in `docs/mockups/`, with [tools/mockshot](../tools/mockshot/README.md). Where they differ from
  the boards, the mockups win.
- **Motion** has its own rules: [MOTION.md](MOTION.md).

What the boards settle:

- One palette, dark first, and four tints with a meaning: rose is today, mint is waiting or done, sky is travel or work, amber needs
  attention.
- A context panel beside the content: the sender in mail, guests in the calendar, the assistant when writing.
- Line icons of 1.6 to 1.8 px and Segoe UI text.

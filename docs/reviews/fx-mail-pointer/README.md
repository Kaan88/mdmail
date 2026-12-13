# Mail pointer review, round 1

The captures use the Windows demo on a private desktop, with a fresh profile per theme. The before build is `23f4a78f`. The [mail pointer probe](../../../tools/mockshot/mail_pointer_probe.py) drives the same interactions in both themes.

| Finding | Screen | Light | Dark |
| --- | --- | --- | --- |
| MAIL-2 | Holding the unread invitation over Archive | [Before](MAIL-2-before-light.png) · [After](MAIL-2-after-light.png) | [Before](MAIL-2-before-dark.png) · [After](MAIL-2-after-dark.png) |
| MAIL-6 | Spam and phishing warnings at 840 × 620 | [Before](MAIL-6-before-light.png) · [After](MAIL-6-after-light.png) | [Before](MAIL-6-before-dark.png) · [After](MAIL-6-after-dark.png) |
| MAIL-7 | Hana’s 26 px row at a 382 px list width | [Before](MAIL-7-before-light.png) · [After](MAIL-7-after-light.png) | [Before](MAIL-7-before-dark.png) · [After](MAIL-7-after-dark.png) |
| MAIL-9 | The first expanded conversation card | [Before](MAIL-9-before-light.png) · [After](MAIL-9-after-light.png) | [Before](MAIL-9-before-dark.png) · [After](MAIL-9-after-dark.png) |
| MAIL-11 | Holding over Projects long enough to reveal its children | [Before](MAIL-11-before-light-parent.png) · [After](MAIL-11-after-light-parent.png) | [Before](MAIL-11-before-dark-parent.png) · [After](MAIL-11-after-dark-parent.png) |
| MAIL-11 | Holding the drag at the bottom of the folder tree | [Before](MAIL-11-before-light-edge.png) · [After](MAIL-11-after-light-edge.png) | [Before](MAIL-11-before-dark-edge.png) · [After](MAIL-11-after-dark-edge.png) |
| MAIL-12 | Wheeling to the bottom of the icon strip at 540 × 580 | [Before](MAIL-12-before-light.png) · [After](MAIL-12-after-light.png) | [Before](MAIL-12-before-dark.png) · [After](MAIL-12-after-dark.png) |
| MAIL-13 | Combined folders and the Unread tooltip | [Before](MAIL-13-before-light.png) · [After](MAIL-13-after-light.png) | [Before](MAIL-13-before-dark.png) · [After](MAIL-13-after-dark.png) |
| MAIL-14 | Hovering over the clipped spreadsheet filename | [Before](MAIL-14-before-light.png) · [After](MAIL-14-after-light.png) | [Before](MAIL-14-before-dark.png) · [After](MAIL-14-after-dark.png) |

## PR #65 re-review

These captures use the Windows demo with the same disposable profiles and private desktops. The follow-up baseline is `f0eee0e3`. Run the probe with `--follow-up` to exercise these interactions.

| Finding | Screen | Light | Dark |
| --- | --- | --- | --- |
| PR65-1 | Clicking Delia’s checked avatar leaves one message checked | [Before](PR65-1-before-light-one-check.png) · [After](PR65-1-after-light-one-check.png) | [Before](PR65-1-before-dark-one-check.png) · [After](PR65-1-after-dark-one-check.png) |
| PR65-1 | Clicking the last checked avatar restores the open reader | [Before](PR65-1-before-light-last-check.png) · [After](PR65-1-after-light-last-check.png) | [Before](PR65-1-before-dark-last-check.png) · [After](PR65-1-after-dark-last-check.png) |
| PR65-1 | Archive leaves the unchecked message in Inbox | [Before](PR65-1-before-light-archive.png) · [After](PR65-1-after-light-archive.png) | [Before](PR65-1-before-dark-archive.png) · [After](PR65-1-after-dark-archive.png) |
| PR65-2 | Book club named while dragging over the folded strip | [Before](PR65-2-before-light.png) · [After](PR65-2-after-light.png) | [Before](PR65-2-before-dark.png) · [After](PR65-2-after-dark.png) |
| PR65-2 | The destination changes to Newsletters after scrolling | [Before](PR65-2-before-light-scrolled.png) · [After](PR65-2-after-light-scrolled.png) | [Before](PR65-2-before-dark-scrolled.png) · [After](PR65-2-after-dark-scrolled.png) |
| PR65-3 | Archive and Mark as read on a wide compact row | [Before](PR65-3-before-light.png) · [After](PR65-3-after-light.png) | [Before](PR65-3-before-dark.png) · [After](PR65-3-after-dark.png) |
| PR65-4 | Stacked glyphs for the folded combined views | [Before](PR65-4-before-light.png) · [After](PR65-4-after-light.png) | [Before](PR65-4-before-dark.png) · [After](PR65-4-after-dark.png) |
| PR65-5 | Top-left floating controls in a compact row | [Before](PR65-5-before-light.png) · [After](PR65-5-after-light.png) | [Before](PR65-5-before-dark.png) · [After](PR65-5-after-dark.png) |
| PR65-6 | The drag card leaves Q3 report visible after Projects opens | [Before](PR65-6-before-light.png) · [After](PR65-6-after-light.png) | [Before](PR65-6-before-dark.png) · [After](PR65-6-after-dark.png) |

## PR #65 third review

These captures use the Windows demo at scale 1 on a private desktop. The baseline is `d0dadf53`. Run the probe with `--round-three` to exercise the third-review cases.

| Finding | Screen | Light | Dark |
| --- | --- | --- | --- |
| PR65-8 | The sender at rest | [Before](PR65-8-before-light-idle.png) · [After](PR65-8-after-light-idle.png) | [Before](PR65-8-before-dark-idle.png) · [After](PR65-8-after-dark-idle.png) |
| PR65-8 | Direct click on the sender | [Before](PR65-8-before-light.png) · [After](PR65-8-after-light.png) | [Before](PR65-8-before-dark.png) · [After](PR65-8-after-dark.png) |
| PR65-10 | One checked row after removing the second check | [Before](PR65-10-before-light.png) · [After](PR65-10-after-light.png) | [Before](PR65-10-before-dark.png) · [After](PR65-10-after-dark.png) |
| PR65-11 | Clicking persistent More in its resting position | [Before](PR65-11-before-light-persistent.png) · [After](PR65-11-after-light-persistent.png) | [Before](PR65-11-before-dark-persistent.png) · [After](PR65-11-after-dark-persistent.png) |
| PR65-11 | Opening the compact left-side overflow menu | [Before](PR65-11-before-light-overflow.png) · [After](PR65-11-after-light-overflow.png) | [Before](PR65-11-before-dark-overflow.png) · [After](PR65-11-after-dark-overflow.png) |

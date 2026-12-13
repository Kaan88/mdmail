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

## PR #65 fourth review

The captures use the Windows demo at 1280 × 800 with disposable profiles on private desktops. The PR65-13 images show the result of the same direct click on each build. In PR65-15, the Example Digest stays checked while the conversation returns with the details panel open at the same scroll offset.

| Finding | Captured state | Light | Dark |
| --- | --- | --- | --- |
| PR65-13 | Comfortable · first click on the avatar | [Before](round-four/PR65-13-comfortable-avatar-before-light.png) · [After](round-four/PR65-13-comfortable-avatar-after-light.png) | [Before](round-four/PR65-13-comfortable-avatar-before-dark.png) · [After](round-four/PR65-13-comfortable-avatar-after-dark.png) |
| PR65-13 | Comfortable · first click on the sender | [Before](round-four/PR65-13-comfortable-sender-before-light.png) · [After](round-four/PR65-13-comfortable-sender-after-light.png) | [Before](round-four/PR65-13-comfortable-sender-before-dark.png) · [After](round-four/PR65-13-comfortable-sender-after-dark.png) |
| PR65-13 | Regular · first click on the avatar | [Before](round-four/PR65-13-regular-avatar-before-light.png) · [After](round-four/PR65-13-regular-avatar-after-light.png) | [Before](round-four/PR65-13-regular-avatar-before-dark.png) · [After](round-four/PR65-13-regular-avatar-after-dark.png) |
| PR65-13 | Compact · first click on the status area with top-right actions | [Before](round-four/PR65-13-compact-right-before-light.png) · [After](round-four/PR65-13-compact-right-after-light.png) | [Before](round-four/PR65-13-compact-right-before-dark.png) · [After](round-four/PR65-13-compact-right-after-dark.png) |
| PR65-13 | Extra compact · first click on the status area with inline actions | [Before](round-four/PR65-13-extra-compact-inline-before-light.png) · [After](round-four/PR65-13-extra-compact-inline-after-light.png) | [Before](round-four/PR65-13-extra-compact-inline-before-dark.png) · [After](round-four/PR65-13-extra-compact-inline-after-dark.png) |
| PR65-14 | Compact · idle rows | [Before](round-four/PR65-14-compact-left-idle-before-light.png) · [After](round-four/PR65-14-compact-left-idle-after-light.png) | [Before](round-four/PR65-14-compact-left-idle-before-dark.png) · [After](round-four/PR65-14-compact-left-idle-after-dark.png) |
| PR65-14 | Compact · hovered row | [Before](round-four/PR65-14-compact-left-hover-before-light.png) · [After](round-four/PR65-14-compact-left-hover-after-light.png) | [Before](round-four/PR65-14-compact-left-hover-before-dark.png) · [After](round-four/PR65-14-compact-left-hover-after-dark.png) |
| PR65-14 | Extra compact · idle rows | [Before](round-four/PR65-14-extra-compact-left-idle-before-light.png) · [After](round-four/PR65-14-extra-compact-left-idle-after-light.png) | [Before](round-four/PR65-14-extra-compact-left-idle-before-dark.png) · [After](round-four/PR65-14-extra-compact-left-idle-after-dark.png) |
| PR65-14 | Extra compact · hovered row | [Before](round-four/PR65-14-extra-compact-left-hover-before-light.png) · [After](round-four/PR65-14-extra-compact-left-hover-after-light.png) | [Before](round-four/PR65-14-extra-compact-left-hover-before-dark.png) · [After](round-four/PR65-14-extra-compact-left-hover-after-dark.png) |
| PR65-15 | One check before showing the summary | [Before](round-four/PR65-15-one-check-before-light.png) · [After](round-four/PR65-15-one-check-after-light.png) | [Before](round-four/PR65-15-one-check-before-dark.png) · [After](round-four/PR65-15-one-check-after-dark.png) |
| PR65-15 | Reader after returning to one check | [Before](round-four/PR65-15-restored-before-light.png) · [After](round-four/PR65-15-restored-after-light.png) | [Before](round-four/PR65-15-restored-before-dark.png) · [After](round-four/PR65-15-restored-after-dark.png) |
| PR65-16 | Delete visible from keyboard focus | [Before](round-four/PR65-16-keyboard-focus-before-light.png) · [After](round-four/PR65-16-keyboard-focus-after-light.png) | [Before](round-four/PR65-16-keyboard-focus-before-dark.png) · [After](round-four/PR65-16-keyboard-focus-after-dark.png) |
| PR65-16 | Result of the first pointer click | [Before](round-four/PR65-16-keyboard-click-before-light.png) · [After](round-four/PR65-16-keyboard-click-after-light.png) | [Before](round-four/PR65-16-keyboard-click-before-dark.png) · [After](round-four/PR65-16-keyboard-click-after-dark.png) |

## PR #65 fifth review

The Windows demo ran at 1280 × 800 on private desktops with disposable profiles. The timed sequence shows the same sender click opening the invitation at 40 ms and intentionally moving it to Trash at 380 ms. The Rust tests use a controlled clock for the exact 300 ms boundary.

| Finding | Captured state | Light | Dark |
| --- | --- | --- | --- |
| PR65-17 | Idle sender before pointer entry | [Before](round-five/PR65-17-idle-before-light.png) · [After](round-five/PR65-17-idle-after-light.png) | [Before](round-five/PR65-17-idle-before-dark.png) · [After](round-five/PR65-17-idle-after-dark.png) |
| PR65-17 | Delete revealed beneath the pointer | [Before](round-five/PR65-17-revealed-before-light.png) · [After](round-five/PR65-17-revealed-after-light.png) | [Before](round-five/PR65-17-revealed-before-dark.png) · [After](round-five/PR65-17-revealed-after-dark.png) |
| PR65-17 | Click after a 40 ms approach | [Before](round-five/PR65-17-click-40ms-before-light.png) · [After](round-five/PR65-17-click-40ms-after-light.png) | [Before](round-five/PR65-17-click-40ms-before-dark.png) · [After](round-five/PR65-17-click-40ms-after-dark.png) |
| PR65-17 | Click after a 380 ms approach | [Before](round-five/PR65-17-click-380ms-before-light.png) · [After](round-five/PR65-17-click-380ms-after-light.png) | [Before](round-five/PR65-17-click-380ms-before-dark.png) · [After](round-five/PR65-17-click-380ms-after-dark.png) |
| PR65-18 | 50 checks before the click | [Before](round-five/PR65-18-50-checks-before-light.png) · [After](round-five/PR65-18-50-checks-after-light.png) | [Before](round-five/PR65-18-50-checks-before-dark.png) · [After](round-five/PR65-18-50-checks-after-dark.png) |
| PR65-18 | Click on Delia’s checkmark | [Before](round-five/PR65-18-uncheck-before-light.png) · [After](round-five/PR65-18-uncheck-after-light.png) | [Before](round-five/PR65-18-uncheck-before-dark.png) · [After](round-five/PR65-18-uncheck-after-dark.png) |
| PR65-19 | Idle rows with persistent More | [Before](round-five/PR65-19-idle-status-before-light.png) · [After](round-five/PR65-19-idle-status-after-light.png) | [Before](round-five/PR65-19-idle-status-before-dark.png) · [After](round-five/PR65-19-idle-status-after-dark.png) |
| PR65-20 | Tag button in the wide left-floating row | [Before](round-five/PR65-20-tag-button-before-light.png) · [After](round-five/PR65-20-tag-button-after-light.png) | [Before](round-five/PR65-20-tag-button-before-dark.png) · [After](round-five/PR65-20-tag-button-after-dark.png) |
| PR65-20 | Picker after clicking Tag | [Before](round-five/PR65-20-tag-picker-before-light.png) · [After](round-five/PR65-20-tag-picker-after-light.png) | [Before](round-five/PR65-20-tag-picker-before-dark.png) · [After](round-five/PR65-20-tag-picker-after-dark.png) |

## PR #65 sixth review

The Windows demo ran at 1280 × 800 on private desktops with disposable profiles. The fade captures use the demo clock to hold each elapsed time exactly. The second check hit and the 40 ms sender click use the normal pointer handlers.

| Finding | Captured state | Light | Dark |
| --- | --- | --- | --- |
| PR65-21 | First hover frame | [Before](round-six/PR65-21-0ms-before-light.png) · [After](round-six/PR65-21-0ms-after-light.png) | [Before](round-six/PR65-21-0ms-before-dark.png) · [After](round-six/PR65-21-0ms-after-dark.png) |
| PR65-21 | Hover at 120 ms | [Before](round-six/PR65-21-120ms-before-light.png) · [After](round-six/PR65-21-120ms-after-light.png) | [Before](round-six/PR65-21-120ms-before-dark.png) · [After](round-six/PR65-21-120ms-after-dark.png) |
| PR65-21 | Hover at 299 ms | [Before](round-six/PR65-21-299ms-before-light.png) · [After](round-six/PR65-21-299ms-after-light.png) | [Before](round-six/PR65-21-299ms-before-dark.png) · [After](round-six/PR65-21-299ms-after-dark.png) |
| PR65-21 | Hover at 300 ms | [Before](round-six/PR65-21-300ms-before-light.png) · [After](round-six/PR65-21-300ms-after-light.png) | [Before](round-six/PR65-21-300ms-before-dark.png) · [After](round-six/PR65-21-300ms-after-dark.png) |
| PR65-21 | Settled hover at 500 ms | [Before](round-six/PR65-21-500ms-before-light.png) · [After](round-six/PR65-21-500ms-after-light.png) | [Before](round-six/PR65-21-500ms-before-dark.png) · [After](round-six/PR65-21-500ms-after-dark.png) |
| PR65-22 | 49 checks after removing Delia | [Before](round-six/PR65-22-after-uncheck-before-light.png) · [After](round-six/PR65-22-after-uncheck-after-light.png) | [Before](round-six/PR65-22-after-uncheck-before-dark.png) · [After](round-six/PR65-22-after-uncheck-after-dark.png) |
| PR65-22 | Second click in the same check area | [Before](round-six/PR65-22-click-again-before-light.png) · [After](round-six/PR65-22-click-again-after-light.png) | [Before](round-six/PR65-22-click-again-before-dark.png) · [After](round-six/PR65-22-click-again-after-dark.png) |
| PR65-23 | Click on the sender after a 40 ms approach | [Before](round-six/PR65-23-click-40ms-before-light.png) · [After](round-six/PR65-23-click-40ms-after-light.png) | [Before](round-six/PR65-23-click-40ms-before-dark.png) · [After](round-six/PR65-23-click-40ms-after-dark.png) |

## PR #65 seventh review

The Windows demo ran at 1280 × 800 on private desktops with disposable profiles. The Star and Mark unread captures show the first click after 240 ms. The action clock holds each Delete frame at the indicated time with Reduce motion on and off.

| Finding | Captured state | Light | Dark |
| --- | --- | --- | --- |
| PR65-24 | Aiming at Star after 240 ms | [Before](round-seven/PR65-24-Star-aim-before-light.png) · [After](round-seven/PR65-24-Star-aim-after-light.png) | [Before](round-seven/PR65-24-Star-aim-before-dark.png) · [After](round-seven/PR65-24-Star-aim-after-dark.png) |
| PR65-24 | Star click result | [Before](round-seven/PR65-24-Star-result-before-light.png) · [After](round-seven/PR65-24-Star-result-after-light.png) | [Before](round-seven/PR65-24-Star-result-before-dark.png) · [After](round-seven/PR65-24-Star-result-after-dark.png) |
| PR65-24 | Aiming at Mark unread after 240 ms | [Before](round-seven/PR65-24-Mark-unread-aim-before-light.png) · [After](round-seven/PR65-24-Mark-unread-aim-after-light.png) | [Before](round-seven/PR65-24-Mark-unread-aim-before-dark.png) · [After](round-seven/PR65-24-Mark-unread-aim-after-dark.png) |
| PR65-24 | Mark unread click result | [Before](round-seven/PR65-24-Mark-unread-result-before-light.png) · [After](round-seven/PR65-24-Mark-unread-result-after-light.png) | [Before](round-seven/PR65-24-Mark-unread-result-before-dark.png) · [After](round-seven/PR65-24-Mark-unread-result-after-dark.png) |
| PR65-25 | Reduce motion on · 0 ms | [Before](round-seven/PR65-25-reduce-motion-0ms-before-light.png) · [After](round-seven/PR65-25-reduce-motion-0ms-after-light.png) | [Before](round-seven/PR65-25-reduce-motion-0ms-before-dark.png) · [After](round-seven/PR65-25-reduce-motion-0ms-after-dark.png) |
| PR65-25 | Reduce motion on · 120 ms | [Before](round-seven/PR65-25-reduce-motion-120ms-before-light.png) · [After](round-seven/PR65-25-reduce-motion-120ms-after-light.png) | [Before](round-seven/PR65-25-reduce-motion-120ms-before-dark.png) · [After](round-seven/PR65-25-reduce-motion-120ms-after-dark.png) |
| PR65-25 | Reduce motion on · 240 ms | [Before](round-seven/PR65-25-reduce-motion-240ms-before-light.png) · [After](round-seven/PR65-25-reduce-motion-240ms-after-light.png) | [Before](round-seven/PR65-25-reduce-motion-240ms-before-dark.png) · [After](round-seven/PR65-25-reduce-motion-240ms-after-dark.png) |
| PR65-25 | Reduce motion on · 300 ms | [Before](round-seven/PR65-25-reduce-motion-300ms-before-light.png) · [After](round-seven/PR65-25-reduce-motion-300ms-after-light.png) | [Before](round-seven/PR65-25-reduce-motion-300ms-before-dark.png) · [After](round-seven/PR65-25-reduce-motion-300ms-after-dark.png) |
| PR65-25 | Reduce motion off · 0 ms | [Before](round-seven/PR65-25-standard-motion-0ms-before-light.png) · [After](round-seven/PR65-25-standard-motion-0ms-after-light.png) | [Before](round-seven/PR65-25-standard-motion-0ms-before-dark.png) · [After](round-seven/PR65-25-standard-motion-0ms-after-dark.png) |
| PR65-25 | Reduce motion off · 120 ms | [Before](round-seven/PR65-25-standard-motion-120ms-before-light.png) · [After](round-seven/PR65-25-standard-motion-120ms-after-light.png) | [Before](round-seven/PR65-25-standard-motion-120ms-before-dark.png) · [After](round-seven/PR65-25-standard-motion-120ms-after-dark.png) |
| PR65-25 | Reduce motion off · 240 ms | [Before](round-seven/PR65-25-standard-motion-240ms-before-light.png) · [After](round-seven/PR65-25-standard-motion-240ms-after-light.png) | [Before](round-seven/PR65-25-standard-motion-240ms-before-dark.png) · [After](round-seven/PR65-25-standard-motion-240ms-after-dark.png) |
| PR65-25 | Reduce motion off · 300 ms | [Before](round-seven/PR65-25-standard-motion-300ms-before-light.png) · [After](round-seven/PR65-25-standard-motion-300ms-after-light.png) | [Before](round-seven/PR65-25-standard-motion-300ms-before-dark.png) · [After](round-seven/PR65-25-standard-motion-300ms-after-dark.png) |

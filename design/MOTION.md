# mdmail motion

Smooth and modern, but **never in the way**: nobody waits for an animation. Motion only
decorates a change that has already happened, and **content never cross-fades**: the new folder,
message, view, layout or Settings page is on screen in the first frame after the input, exactly
as with Settings > Accessibility > Reduce motion. This file is the inventory of what ships; the
code is `src/ui/fx.rs` (durations, `Slot`), `src/ui/window/motion.rs` and
`src/ui/window/motion_settings.rs` (finding the changes), over the toolkit's animator
(`mdshared_ui::anim`).

## Rules

1. **Input is never gated by animation.** Selection, open/close, navigation and data changes
   apply instantly in the model. Never delay an action, focus or content until an animation
   ends. A second click or key during an animation acts at once: animations retarget from where
   they are, they never queue.
2. **No whole-region blends of content.** A blend from a snapshot of the last frame's pixels
   prints the old and the new screen over each other and cannot include an HTML page (a native
   child window, not in the app's bitmap). It is not used for the list, the reader, a view, a
   layout change (sidebar fold, panes, composer opening) or a page of Settings, Contacts, Files or
   the Calendar. Do not animate layout around a live HTML page: move it once.
3. **Motion is local.** What may move is a control's own state or something that comes and goes
   over the content (the inventory below). A blend of saved pixels is allowed only for those, on
   the smallest rectangle that changes.
4. **Durations.** One table, `fx::TABLE`, read by the test in `fx.rs`: feedback 60-120 ms,
   popups, heads and checks up to 200 ms, nothing over 250 ms (the new-mail slide, the longest).
   Controls and menus use the toolkit's own Fluent times (83 and 167 ms). A change of theme is one
   frame, for the window and its pages together.
   Ease-out (the Fluent "decelerate" curve) for everything that arrives. No bounce.
5. **Lists.** Never animate every row on a refresh. Another folder, a refreshed list or the
   skeleton giving way to the rows swaps in one frame. Only rows taken out close their gap, and
   a scroll is never animated (the rows moved but are the same ones).
6. **Reduce motion.** Settings > Accessibility > Reduce motion, or Windows "Animation effects"
   off while that setting is on "System": the animator's policy is `Never` and nothing here
   begins. The window then draws every change in one frame, as it now does for all content.
7. **Nothing continuous** except a skeleton, a spinner or a caret on screen. Skeletons show only
   after `skeleton::SHOW_AFTER` (a fast load never shows one), tick at `skeleton::PULSE_MS` as a
   wake-up, and an idle window presents no frames at all.
8. **Performance.** An animation names the rectangle it moves (`cx.animating(rect)`), not the
   window. No blocking work on the UI thread.

## What ships

| What | Duration | Mechanism | Where |
|---|---|---|---|
| Hover and press of a control | 83 ms, toolkit `FADE` | each control mixes its two states | `src/ui/kit/mod.rs` `hover_press` |
| Menu coming or going, also over an HTML page | 167 ms, toolkit `ENTER` and `EXIT` | the menu draws itself faded and moved | `src/ui/kit/menu.rs` |
| Dialog or a text box's edit menu coming or going | 120 ms | blend of the window | `Fx::popup` |
| Admin dashboard tip moving to another bar or card | 120 ms | the same popup slot | `motion.rs` |
| List head swapping to the selection bar and back | 120 ms | blend of the head's rectangle | `Fx::head` |
| Settings dropdown menu opening or closing | 120 ms | blend of the page body | `motion_settings.rs` `menu` |
| Row avatar turning into its check (check mode) | 160 ms | per-row value | `motion_checks` |
| Rows closing the gap under an archived or deleted row | toolkit `MOVE` | per-row layout value | `Fx::gaps` |
| Tab underline gliding to the picked tab | toolkit `MOVE` | two values | `Fx::tab_ul` |
| New mail sliding in above a list at its top | 220 ms | the list's scroll value | `motion_slide` |
| Skeleton pulse (list, reader, pages) | `skeleton::PULSE` | a wake-up per step | `skeleton_phase` |
| Settings knobs, segments, hover fills, nav indicator | toolkit `MOVE` | `Form::draw_animated` | `settings_page.rs` |
| Thread cards opening and closing, rows a divider lets out | toolkit `MOVE` | per-card value | `thread_web.rs` |
| Toasts, spinners | toolkit | toolkit painters | `toasts.rs` |

Every blend slot is cancelled in the frame its region's content swaps (a view, layout, folder,
message or scroll change), so a head or dialog fade never prints old pixels over new ones.

## Not here yet

- The HTML page's own reveal fade (`MailWeb::reveal`), and its change to a still while a popup is open.
- Smaller redraw areas for toasts, toggles and pointer moves.

## Measuring

`tools/flicker/` records every frame of the window as presented (`rec start`) and, outside, what
the compositor shows (Windows Graphics Capture), on one clock. The `swap` case drives a folder,
message, view and Settings page switch and a rapid Mail, Calendar, Mail; `swap_measure.py` counts
per step the frames drawn, the delay of the first one, and the **mixed frames** (a frame that
differs both from the picture before the step and from the one it settled on: a cross-fade makes
one per frame of the fade, a one-frame swap none), and checks that an idle tail draws no frames.

    python tools/flicker/flicker.py target/release/mdmail.exe OUT swap
    python tools/flicker/swap_measure.py OUT/light/swap

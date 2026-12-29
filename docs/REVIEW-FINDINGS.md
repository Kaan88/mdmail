# Review findings left for later

Low or unlikely findings from reviews of 0.9 to 0.23. None blocked a merge. The code nearby has changed
since, so **check that a finding still holds before fixing it**, and delete it here when it is gone. Faults
people are likely to meet are in [GAPS.md](../GAPS.md).

Numbers such as #128 are the pull requests the finding came from.

## Reader

**Switching messages (#128)**
- A configured "mark as read" delay can still mark a message that was set to unread from its list row while it
  waited for its page.
- Ignore on a read receipt can be overridden when the page took too long: `held_activation` still sends the
  automatic receipt.
- If the waiting message leaves the body cache first, a late report of the old page can count for the new one.
- An account change or sign-out drops a held open only when it finishes, not when it starts.
- A held open can activate while the reader is hidden, after a change of view or when the composer opens.
- Kept pages are limited by HTML size, not by decoded pictures. An animated mail that is kept keeps the GPU busy.
- Changing a reading preference leaves up to four stale kept pages until the next open.
- Servo's held-frame report carries no switch number, so a late frame could count for the next switch.
- No test covers explicit unread before the page is confirmed on screen.
- The keyboard's Menu key acts on the message on screen, not on the one that waits.

**Servo**
- Start and stop (#73, #101): the 15 s start limit can switch Servo off just as a slow start succeeds; if Servo needs
  more than 3 s to stop, mdmail exits through its C++ destructors; the last `join()` has no time limit.
- Memory (#83): a "no free context" error on Linux is kept as permanent; quarantined contexts stay quarantined
  (at most 8); on Linux glibc keeps about 300 MiB of freed memory; the macOS memory sampler returns 0.
- A parked main message loses Ctrl+C.
- Scrollbars (#158): a box inside a message that scrolls by itself shows no bar; holding the button on the track moves
  one page only; the wheel in a conversation uses device pixels on a scaled display.
- Pointer (#158): a button held while the view is loaded again stays "down" until its next press.
- Colour emoji (#146): above about 445 px they fall back to one colour.

**Dark and light pages (#127)**
- Linux and macOS set no colour scheme on the engine, so an allowed external stylesheet still sees the desktop's.
- After a Files HTML preview, WebView2's profile can stay light until the next message.
- Mail that writes the name of its `color-scheme` setting with character codes is not recognised.

**Conversations and layout**
- After marking unread, collapsing and reopening a card in the same reading, it can stay unread (#120).
- An earlier card with a wide message stays in the text column, 28 px narrower than the open one (#131).
- Home and End reset a sideways-scrolled wide email to its left edge (#131).
- A reopened conversation can apply a stale read mark to a card from another folder (#76).
- Space on the quoted-text button scrolls the page in conversation mode (#139).
- Shift+Right from an empty caret starts no selection; the wheel inside selected text drops its keyboard menu.
- In a very narrow conversation an open light card re-wraps once (#176).
- Compact attachment cards take the full width (#105).
- On tiled Linux windows the 8 px resize edge lies over a scrollbar at the window's side (#107).

**Details and safety**
- "Not run on this message" is also shown for older AI report formats that may hold a verdict.
- An SMTP host under another registered domain than the JMAP address is not recognised as the account's own (#35).

## Mail list, search and organising

- Reloads that run at the same time land in any order, so an older answer can replace newer rows
  (`reload_landed` in `src/mail.rs`, #57).
- Mark all as read can still mark a message that just left the folder, if its folder's role changes during the check
  (#64).
- A quick click aimed at the sender can hit the Star button that appears on hover. Accepted.
- "You replied" can show for a scheduled reply or one still in Undo, and may match a forward (#176).
- "Mark earlier messages read" on reply also covers unread mail in Trash and Junk (#176).
- The unread count of a message outside the loaded page can drop twice until the next refresh (#176).
- An old saved All mail selection may point at a login that this computer cannot identify (#176).
- The demo differs from the live app in search: recipient, body and size conditions, `is:anything`, unified views and
  tag errors (#64).

## Composer and sending

- Undoing a template, then typing and deleting, lets Ctrl+Y bring the template back (#67).
- Another install rescheduling the same message makes this one drop or keep polling its filing plan (#67).
- At 520 × 480 the note about a bad Bcc address can be cut off; a long send warning can be approved without its middle
  having been on screen (#67).
- A forward whose two HTML parts share one Content-ID sends both pictures as ordinary files (#67).
- With two parked drafts, the discard questions do not name the draft (#69).
- Select all, delete, then Ctrl+Z brings a quote back as plain text.
- A reply sent without typing starts with two blank lines; one reopened from Drafts loses the gap above the quote; the
  plain-text composer shows no placeholder on a reply (#31).
- In plain text, the HTML signature of a reopened draft does not follow a change of From (#143).
- Tables (#143, #157, #176): one row from Google Sheets may paste as lines; a partial row copied in Firefox becomes a
  table; the caret can enter a covered slot of a merged cell.
- Address hints (#176): none for an ending that does not exist (`gmail.con`); a typo saved in a reopened reply loses its
  hint; Cc and Bcc hints come after the To field in the Tab order.
- A damaged `drafts.json` or `saved-drafts.json` reads as empty, but every later save of a recovery copy fails, so each send asks
  whether to go on without one. The file is not moved aside (`src/recovery.rs`).
- After a send, the move to Sent is not checked. If the Sent folder changed in the last 5 minutes, the sent copy can stay a draft
  (`src/jmap.rs`).
- When the answer to a read receipt is lost, it counts as not sent, so a second one can go out (`src/mdn.rs`).
- Learned completion (#42, #43): counts from two devices overwrite each other; a cached copy can count twice; Quit
  Anyway skips learning; a removed login's files can come back during a sync. Ghost text in centred or styled text
  is unchecked.
- The writing language and AI model lists filter by the text they opened with.

## Calendar and tasks

- Which reminders apply is not verified against Stalwart when an event uses its calendar's defaults and the server holds
  a stored copy.
- Moving or duplicating an event in the repeated hour at the end of daylight saving time can shift it.
- Duplicate on a recurring event with unsaved changes: check which occurrence supplies the copy.
- Splitting a series does not move one-off guest changes along; guest names keep surrounding spaces.
- Adding a link while another edit adds one can give both the same attachment id.
- The search window for early reminders has no upper limit; cancelled series with active exceptions are not handled.
- Movement within one agenda row is ignored. Deleting the same occurrence from the preview and the editor mixes up the
  completion.
- "Every 3 days" switched to weeks shows no weekday selected, though Done saves one (#66).
- At 620 × 360 the More menu draws below the window; it is not rebuilt when a resize hides the view tabs (#66).
- Saving is refused as a whole when the calendar's owner cannot be identified (#176).
- `zone_to_local` mixes our time zone rules with the system's, which can be stale for Vancouver, Edmonton and
  Winnipeg (#176).

## Contacts and files

- A contact that changes while the merge question is open can pass the last check (#68). Unlikely, high impact.
- Two photos of the same person, one stored and one linked, may both stay after a merge (#68).
- A related contact that is linked by its id shows as "(contact)" (#68).
- vCard import keeps every `X-` property, also large picture blobs (#176).
- At 520 × 480 a very long file name pushes the end of the path out of Details (#68).
- Markdown preview (#34): dead anchors still show a hand cursor; a very large block can stall the window; the scroll
  position jumps when the width changes; absolute local picture paths are read from disk.
- `winmail.dat` names are decoded by guessing, not by the code page the file states (#176).
- Turning a photo upright can double its memory for a moment (#176).
- Linux and macOS: opened attachments lie in the temporary folder with default permissions until sign-out
  (`fresh_open_dir` in `src/platform/mod.rs`).
- `files::open_external` has no caller and skips the checks for risky files. Delete it.
- Mail export checks a message's size only after downloading it (`src/mailexport.rs`), and mbox import has no limit for one message
  (`src/mailimport.rs`).
- A crash between write and rename can leave a `.tmp` file behind (#176).
- Files: the text of a risky link in an HTML preview, and a "0 rows" note on some CSV files (#139).
- Hover states of a closed Files or Contacts view may be kept (`kit::end_frame`).

## Assistant

- Reminders and tasks (#145): all-day events with default reminders, clearing a due date on a series without a start,
  and an email reminder that becomes a display one after re-adding the due date.
- Writing (#147): an edited revision recovered after a crash comes back as a copy; a reply draft reopened by the
  assistant loses its link to the message.
- Organising (#148, #149): saving a message as a template accepts a forged own From; an identity can be deleted between
  building and sending; notes about signatures miss some addresses.
- Contacts (#152): the import card mentions a photo without showing it; U+2028 in a note shows raw; the "and N more"
  line does not count toward the card's size.
- "This and following" cannot be edited (#154); the assistant points to the event editor.
- A JMAP request that already runs cannot be cancelled by Stop.
- An approval card for Claude on this computer can outlive the 1-hour limit of its call and still run (`src/assistant/bridge.rs`).
- `open_message` still offers the model a choice of tab or window, which does nothing (`src/assistant/tools/jmap.rs`).
- A tool that times out tells the model "no answer from Thunderbird" (`src/assistant/tools/mod.rs`).
- Ctrl+K and Ctrl+1 to 4 while the assistant has the keyboard are unchecked.

## Settings

**Saving and leaving**
- Text typed into a new masked address while it is being created is lost (#118).
- While a Security job runs, unsaved forms on that page count as unchanged, so leaving drops them without asking (#134).
- Keep editing after an account switch returns to Password & sign-in without loading it again; an active search can stop
  the page from opening (#134).
- A stale template session can hold a later quit once (#134).
- Saving forwarding and a filter together refuses the filter; its text stays in the draft.
- A form whose only change is in the field being typed in is cleared by the first Escape without a question.
- A half-typed folder or tag name is dropped when Settings closes or the account changes (#60).
- A failed category rename keeps its text but has no Retry (#62).
- Re-reading Out of office replaces a typed, unsaved forwarding address. By design.

**Filters, folders and calendars**
- A filter list that reloads during a drag or a save can snap back (#59).
- The If/Then summary of an imported size condition with several values loses its threshold (#59).
- Hand-written blocks move behind mdmail's rules on a save.
- Search results list Move and New subfolder for every folder (#60).
- Deleting a calendar that another app just made the default uses a cached check (#63).
- A new folder whose chosen parent is deleted meanwhile is not checked again.
- Choosing Custom colour without a valid value saves the previous colour (#63).

**Layout**
- At 200 % text in the smallest window: an account's address wraps to a few letters a line, six button captions are
  wider than their row, a hidden calendar's status is covered on hover, and some captions are clipped.
- A long choice widens every drop-down on its page. Buttons do not wrap their caption, and a stacked control starts at the
  right; both need the toolkit.
- With DejaVu Sans, Cancel beside a commit button is 3 to 10 px short of its padding.
- The New calendar button moves under its heading when the title is long.
- AI Assistant: its tabs stay 968 px wide where the forms are 744; connection names in the wide list are cut; Chat history
  is left out when its list cannot be read.
- Backup & sync: with advanced settings off, the passphrase rows and the switch that explains them are both hidden.
- Message list: an invalid retention value disappears when Show advanced settings is turned off.

**Code**
- Advanced sections are found by their heading text; `decorate`, `more_menu_rect` and `Page::load` keep branches per page.
- Calendar working hours, Trash and Spam retention and the account's display name are kept by mdmail, though Stalwart has
  settings for them.
- Links between pages keep their own search handling; there is no history to return to a query and scroll position.

## Sign-in and device sync

- A repair keeps a duplicate account made by 0.14.0. Remove the extra entry by hand (#57).
- Trust is looked up in the active account, also in the unified mailbox. Turning Sync with address book off copies the
  book into a list for the whole device, and can miss senders that are just being filed.
- A running mdmail can pair a new refresh token with an old client secret.
- Sign-in errors show the provider's own text.
- Signing in without "remember" still fails when the system's key store cannot be read (`src/app.rs`).
- Browser sign-in (`src/oauth.rs`): an error answer is accepted before its `state` is checked; when registering the client fails,
  mdmail goes on with a fixed name and the browser can stop there; a lost answer to a token renewal is not asked for again.
- Linux and macOS: the settings folder, the hand-off token and lock files have default permissions (`src/settings.rs`,
  `src/instance.rs`).
- The scrollbar on the sign-in card is only drawn; it cannot be dragged.
- 0.13.0 and older beside newer versions: "Tell accounts apart", All mail and connected tools can revert until every device
  is updated.

## Tests

- Colour checks in the Settings window tests allow 40 levels, so a miss can pass on Windows and Linux and fail only on
  macOS. Keep the checked band inside the control.
- The save-order test checks only the order of collecting; the filter repaint test presses Edit, not Delete (#129).
- The Send later test accepts a row lit by the pointer (#137).
- `tools/stalwart-live-run.sh` passes when its list of tests is empty.
- No test covers: two accounts with different trust lists, records from a 0.13.0 peer, sign-in with a password code and a
  client secret, a folder role changing while its question is open, or the wait timer and diagonal wheel in Servo.
- Alt+L and Alt+R are untested on macOS, where Option can change the character.
- CodeQL on `main` has open alerts for test passwords, a log line in `device_sync/worker.rs` and a plain-HTTP address in
  `reader.rs`. Fix them or dismiss them with a reason.
- Two sessions that submit the same command to the shared local CI queue can get each other's result. Add a harmless flag.

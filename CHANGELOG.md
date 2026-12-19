# Changelog

Each release of mdmail (called Barbican until this rename) is listed here, newest first. The section for a version is the text of its
GitHub release, its first line is the note Hub shows, and a release is refused when the version
has no section here. Before tagging, rename "Unreleased" to the version and the date, for
example "## 0.1.0 — 2026-12-01", and start a new "Unreleased" above it.

## Unreleased

Attachments open in mdmail's own preview: PDFs, pictures, text and code, CSV tables, contacts and calendar files, without leaving the reader.

- Reader: clicking an attachment previews it in mdmail, in the same preview Files uses, when Settings > Reading > Attachment click action is "Preview when possible" (the default). PDFs, pictures (now TIFF too), text, source code, Markdown, HTML files and forwarded messages show as they do in Files, with the same size limits: nothing in them runs and nothing loads from the web, whatever your remote content setting, and their links are as safe as the message's (a link whose text names another address asks first; none work in a message marked as phishing). A CSV or TSV file shows as a table (its first 1,000 rows and 50 columns), a .vcf file lists its contacts and an .ics file its events. Escape or × closes the preview; Download saves the file and "Open in another app" hands it to the system's app as before (asking first about a file that can run a program). Word, Excel and PowerPoint files, archives, audio, video, SVG and files too large to preview still open in another app. The attachment's ⋯ menu has Preview and "Open in another app", and a conversation card's attachments preview too instead of being saved at once.
- Contacts: a birthday that came from a .vcf file (a date without a time) now shows in the contact's details and is kept when you edit the contact, instead of showing nothing and being dropped on save.
- AI assistant: it can now give a task a reminder, change it or take it off, when adding the task or later, and it sees the reminders a task has. As in the task editor, a task's reminder is a set time before it is due (when due, 15 minutes, a day…), so it needs a due date; without one the assistant says so instead of guessing, and clearing a task's due date takes the reminders before it off (one at a set time stays). Events work the same way: the assistant can set, change and remove an event's reminders (minutes before its start) and sees them, the calendar's default reminders included. Reminders it can't express in minutes (at a set time, by email) are kept when it changes or removes the others, and the card you approve says so.
- AI assistant: tasks can do what the task editor does. The assistant can set a task's start, priority (low, normal, high), status (not started, in progress, completed, cancelled), repeat (daily, weekly, monthly or yearly, every N), steps and parent task, both when adding it and later. It can add a subtask under a task (in that task's list) and lift a subtask back to the top level, and it refuses a loop of subtasks. Ticking off a repeating task completes its next occurrence, as the Tasks list does, not the whole series, and the card names that occurrence; a repeating task is listed by its next open occurrence, and its start moves with its due date when they were the same. Listing tasks shows all of these, and can be narrowed to one list, a range of due dates, words in the title, notes or steps, or the subtasks of one task.
- AI assistant: moving an event or task to another calendar or task list is now its own instruction (in the same account), and the card says where it goes; an event in two calendars keeps the other one. The calendar named to find an item never moves it. A change that names a field the item does not have, such as a place on a task or a due date on an event, is refused with a message instead of being left out quietly, so the card you approve always matches what is written.
- Mail (Windows): a slow first start of the HTML view, as after booting with a slow disk or a virus scan, no longer leaves every mail as plain text until mdmail restarts. Messages show as text while it starts, the status line says it is slow to start, and the open message switches to its formatted view as soon as it is ready. A start that never finishes (two minutes) is tried again when you open the next message; only after three such starts does mdmail stay with plain text for the session.
- Compose window: a menu opened in a popped-out compose window keeps the row you lit with the arrow keys when another window opens or closes under a resting pointer, so Enter chooses it. Windows reports a pointer move then without the pointer moving, and the compose window now ignores such repeats, as the main window already did.
- Reader: an Outlook message is no longer folded whole behind "Show quoted text". A message whose own text sits in Outlook's reply block with no From:/Sent: header, or that has only Outlook's style before it, shows all of it; a reply folds only its quoted history, from Outlook's rule or its line above the header block.
- Reader: the "••• Show quoted text" toggle of an HTML message reads "Hide quoted text" once open, lights up under the pointer, and a second click folds the quote again, as the toggle in a conversation's cards already did.
- Markdown: an empty list item in rendered Markdown, as in an AI Assistant reply (a "3." on its own, or a "-" with nothing after it), now takes the line its number or bullet sits on, so the marker is no longer cut off at the bottom of the reply.

## 0.18.1 — 2026-12-18

Switching between messages you've opened no longer flashes an empty body; every Settings page now looks and works the same way, from New and Edit to deleting and saving; mail stays light in the light theme; and wide mails stay inside their card.

- Settings: deleting anything asks the same way on every page: one question that names the item and says what else goes, with Cancel first and selected and a red Delete (Remove for a contact category, which only leaves your contacts). Folders, tags, calendars, address books, filters, sender addresses, masked addresses, app passwords, API keys and public keys no longer turn their row into a question, ask for a second click or make you open the menu again. Changing a folder's role and turning encryption at rest on or off ask a question too, instead of a second click.
- Settings: one press of Create makes an app password, an API key, a public key or a masked address, as it does a folder or an address book.
- Settings: Ctrl+S saves the form you are in on every page (a new folder, tag, address book or calendar, an address, a template, a new app password), and Enter in a field no longer saves an unfinished form: a new address book is created with Create or Ctrl+S.
- Settings: email templates open in their own editor, like filters, with a close button and Escape to go back; Delete stays in the template's ⋯ menu. Closing the template or filter editor brings you back to the template or filter you opened, instead of the top of the page.
- Settings: your filters sit in one white box with a line between them, like the other lists; dragging and Alt+Up/Down work as before.
- Settings: New template, Add address, New calendar and New filter are the first row of their list, as New folder and New address book are. Calendars, filters and tags show Edit and a ⋯ menu on every row without needing the pointer over them, and in every row's menu Delete is red and last; a calendar's menu always lists Move up and Move down, greyed where they can't apply, as a filter's does.
- Settings: every form ends the same way, with Cancel and then Save (or Create) together at its bottom right: new and renamed folders, tags, address books and calendars, addresses, templates, filters, app passwords, API keys, masked addresses, the password and two-step sign-in forms and encryption at rest. There is no small Cancel tag or separate Cancel row any more, and in a narrow window a long caption shortens to its verb ("Create", "Save") instead of being cut. AI Assistant's Save sits at the right under its settings, with its message to the left of it.
- Settings: Escape or Cancel on a new app password or API key you typed in asks Cancel / Discard / Save first, as a new masked address does. On the password change, the two-step sign-in form and turning on encryption at rest it asks Discard or Keep editing instead (Keep editing first), and never offers Save: leaving Settings, quitting, switching accounts or signing out asks the same, so a password is never changed and encryption never turned on by a general Save. A new app password or API key you typed in is asked about the same way there (Discard or Keep editing): it is created only by its own Create or its own question's Save, so its secret shows on the page you are on.
- Settings: an email template keeps what you type while its save finishes, in its fields and in the body's own editor; it closes after saving only when nothing was typed meanwhile. A failed template save is shown on the template you saved, and in the status line when you have opened another one since.
- Settings: in Out of office, Use template (or Ctrl+S in the template picker) asks before it replaces a message you changed and have not saved, with Cancel first. When you leave Settings with the message typed and the reply turned on or off, the list says so ("Out-of-office message and turning the reply on").
- Settings: the same words everywhere: Set as default, Retry, and empty lists such as "No address books yet." General and Troubleshooting say what they are for under their title. Restoring an item says "Restore requested.", Load more says "Loading more…", and copying a masked address no longer says "Saved.". A custom accent colour that is not a colour is refused beside the field.
- Mail: switching to a message you opened before, or one already fetched ahead, no longer shows its header over an empty body (in measurements, 15 of 15 switches showed one before, none after). The message on screen stays until the next one is laid out; then its page shows and its header follows: with Servo on Windows in the same frame, with WebView2 usually one frame later, and with Servo on Linux and macOS not yet held back to one frame. With WebView2 the last few messages you left and the ones next to the open message are kept ready (at most four; one not opened yet only when it loads nothing from the web), so going back to one shows it at once, pictures included; Servo keeps only the neighbours made ahead, and makes a message you left again, out of view, when you go back. Between a wide and a narrow message the page can still take a frame or two to fit its new width.
- Settings: every page has the same measurements, the mockups': one column at the same left edge (AI Assistant's tab strip and connection list are wider, the same on all its tabs); rows at least 48 px high with the same padding; names in 13 px semibold; 31 px drop-downs, fields and buttons; 34 × 18 switches; 210 px fields. A label too long for its row sits just above its control on every page, and every section heading has its icon before its title, on more lines when it is long. The "Advanced" tag looks the same everywhere: on the heading of an advanced section, or after the name of an advanced setting, and never dropped. Drop-downs on a page share one width rule, AI Assistant's choices too.
- Settings: the filter editor's close button (×) shows again; Backup & sync's status wraps instead of being cut to one line; the calendar description no longer disappears while it scrolls; a narrow API key's Show button follows Ctrl+Shift+U. In a narrow window the calendar heading's New calendar button goes under its title instead of over the description; a calendar or filter in a narrow window keeps its name, with its buttons (a filter's switch too) on a line of their own and a long filter name wrapped whole instead of cut; AI Assistant at 200% text keeps room for a setting above Save; Out of office keeps its Unsaved and Active/Off badges clear of its labels and help; a new app password's warning shows once.
- Settings: Calendar's calendars and "Use calendars in other apps (CalDAV)" share one box, and the calendar heading's description starts right under it. A wrapped help paragraph no longer leaves an empty row under it.
- Settings: at 200% text in the smallest window, AI Assistant opens with its title, an API key's Show button sits under its field so the key itself has room, a page header taller than the window no longer leaves a blank page under it, and an account card's details read across the card instead of breaking into one or two words a line.
- Mail: in the light theme a mail that has a dark version (Amazon order mails, for example) no longer shows dark when Windows is set to dark. The reader now tells the page and the engine which theme it is in, and a mail's own dark-mode rules follow it, not the system setting. The dark theme is unchanged.
- Reader: a mail wider than the message card (a fixed-width table, a long unbroken line) no longer draws over the card's border. In a conversation the page stays inside the card and scrolls sideways there, in both engines.

## 0.17.1 — 2026-12-17

Every Settings page in the new look, with its sections in white boxes; Settings always asks before unsaved work is dropped; and runs of similar notifications from one sender show as one row.

- Settings: unsaved work is never dropped without a question. Escape, Cancel or × on a changed editor (Trusted senders, signatures, template bodies, the filter script, folders, tags, address books, calendars, filters, addresses and templates) asks Cancel / Discard / Save with Cancel first, as Calendar did; an unchanged editor closes at once. Restart to update asks about unsaved Settings first, leaving Settings lists each unsaved draft with its page, and in a small window Back and Ctrl+Page Up/Down work with an editor open and keep its text.
- Settings: Recover deleted items' "Sign in again…" keeps your saved sign-in until the new one works. Sign out and Remove each appear once on Account and ask first, naming the account.
- Settings: deleting an assistant note or a saved chat asks first, naming it. Done closes a transcript; "Delete transcript…" sits apart from it.
- Settings: searching for tags or calendars shows them with the page's own Edit and New buttons (no second, editable copy) and returns to the results after the editor closes. AI Assistant's Device sync link reaches its switch even with advanced settings hidden, or the Sync between devices switch when sync is off.
- Settings: the template body, AI instructions and public key editors say Done and name the Save that stores them.
- Settings: a typed masked-address description, another address or template picked while one is changed, and leaving Settings with only a new folder, calendar or address book now ask Cancel / Discard / Save too. A refused save keeps what you typed, quitting or restarting to update waits for a Settings save still on its way, and Cancel puts the keyboard back in the draft. A masked-address change the server does not take is no longer reported as saved: its description stays, unsaved, until it is saved or discarded. New masked address's Cancel asks too when something is typed, and the question says whether mdmail quits, an editor closes or another one opens.
- Mail: notifications from one sender with one subject that arrive one after another, such as a run of "Payment edited" notices, now show as one row with a count ("no.reply 3"). Opening it stacks the messages in the reading pane like a conversation; the toolbar says what it acts on ("All 3", or "This message" once Enter takes the keyboard into the cards), and archive, delete, move, tags, star and read on the row act on all of them with Undo. Only neighbouring single messages join, never across accounts or folders, and never in search results, Drafts or Sent. Turn it off in Settings > Message list with "Also group similar emails from the same sender". A sender without a name now shows as the part before the @ in the list.
- Settings: Backup & sync is redesigned with one white box per section; the "This device only" switches are advanced settings, and the sync status shows the first line of the last sync note with a count of the rest. Passphrases and both confirmations work as before.
- Settings: Recover deleted items, Troubleshooting and About & updates are redesigned with white boxes; every empty or error state on Recover deleted items is a plain line in its box, and long item names wrap instead of ending in "…".
- Settings: Appearance, Accessibility and Files are redesigned with one white box per section; Shape, Menu shadow, "Smallest text in messages" and "Use my font and colours in messages" are advanced settings, and Mail layout is a simple choice.
- Settings: AI Assistant keeps its tabs and connection list in the new look: plain tabs, connections in one box, and help that wraps instead of being cut off. The Memory tab says where memory is kept once.
- Settings: Message list and Reading are redesigned: each section sits in one white box with its icon, Trash and Spam retention have their own Retention section, and Retention and Message engine are advanced settings. Choices show as buttons while they fit and as drop-downs in a narrow window.
- Settings: Composing is redesigned: templates, writing, proofreading, replying, signatures and sending checks each sit in one white box; Default reply mode, Received address matching and Signature position are drop-downs; Received address matching and Signature delimiter are advanced settings. Section headings on the redesigned pages no longer lose their icons or shift while a menu is open.
- Settings: Privacy & security, Notifications, General and Desktop app are redesigned like the other new pages: each section sits in one white box, long help wraps, Remote content and read-receipt answers are drop-downs, and "Show sender pictures in Spam" is an advanced setting.
- Settings: a choice shown as buttons, such as Reading width on Accessibility in a small window with large text on macOS, no longer runs past the edge of its box; when the buttons do not fit inside it, the choice is a drop-down.

## 0.16.1 — 2026-12-16

Compose in a window of its own with pictures and code in the body, Servo as an optional message engine, white section boxes on the redesigned Settings pages, a meeting card built around the next step, and layouts that fit small windows.

- Windows: messages can now be drawn by Servo, the independent web engine written in Rust, built into mdmail. Turn it on in Settings > Reading > Message engine; the system engine stays the default, and mdmail goes back to it by itself if Servo can't start or stops. The installer is about 120 MB larger because it carries the engine.
- Linux and macOS: Servo can draw messages too, chosen the same way in Settings > Reading > Message engine, with the system engine as the default and the fallback. mdmail stops Servo in an orderly way when you quit.
- Calendar: the event card puts the next step first: Join meeting and Copy link for online meetings, the room with Open in a map and Copy address for in-person ones. Accept, Maybe and Decline sit on the card with Undo, along with who organised it and who is coming; Edit, Duplicate and Delete move to a quiet row at the foot.
- Tasks: the Tasks workspace fits the window. When there is no room for the list and the task side by side, the task opens on its own with Back, and the list keeps your place and marks the task you had open.
- Mail: in a narrow window the open message stays open and takes the whole window, with Back to the list, instead of closing when the window gets too narrow for both.
- Mail: All inboxes, Unread, Starred and All mail sit together under "Across accounts" in the sidebar, each with its own icon, and the account you are in is shown above its folders. In a compact window the sidebar folds back after you pick a folder or tag, and the list title opens a folder menu.
- Mail: the pointer over the message's scrollbar is the arrow again, not the text cursor.
- Settings: the redesigned pages (Account, Password & sign-in, Folders & tags, Out of office, Calendar, Contacts and Filters) now sit at the same left edge as the other settings pages instead of in a centred column.
- Smallest window: Attach from Files keeps the file names visible, the search filter buttons stay inside the window, long addresses in People search results no longer run into the name, and the phishing warning is shown in full.
- Compose: a reply, forward or new message can move into a window of its own and back. Put back returns it under its original message, including one from a shared mailbox or All inboxes.
- Settings: on the redesigned pages (Account, Password & sign-in, Folders & tags, Out of office, Calendar, Contacts and Filters) each section sits in one white rounded box, as on Appearance. Long descriptions wrap instead of being cut off, and on Account the buttons say what they do ("Switch account…", "Add a name…") instead of repeating your address.
- Compose: pasted and dropped pictures appear in the body with Small, Medium, Full and Remove. Choose Code block from the style menu to keep indentation and line breaks in your draft and in the message you send.
- Compose at the smallest window size (520 × 480): the composer keeps room to write, the recipient you are typing stays in view, and "Draft saved" shows in full.
- Servo reader: memory no longer grows each time messages are opened and closed on Windows, and graphics memory is given back when a message closes.
- Windows: the main window can be resized from just outside its left, right and bottom edges, so the edges no longer get in the way of the scrollbars.
- Settings: each page says once, at the top, where its settings are stored: saved with your account, synced to your devices, or kept on this computer. Only settings stored somewhere else carry their own note.
- Settings in a narrow window or at large text: the Filters heading and its buttons, the date and first-day choices on General, and the Filters reorder hint no longer overlap or get squeezed.
- Assistant: in a narrow window, an action waiting for your approval opens where the message would, with the account, the full details and its own buttons, instead of being cut off. Back returns to your mail and keeps it waiting.
- Mail: the bubble that shows where a link goes waits a moment before it appears, is smaller and lighter, and shows only the site's name. When the link's text names a different site, or an address that can't be read for certain, it shows the full address in a warning colour.
- Contacts: vCard export and import keep every field: the link between a job title and its company, calendar and free/busy addresses, public keys, directory links, hobbies, interests and expertise, coordinates and time zones on each address, and nickname and organisation details. Cards from Apple Contacts and Thunderbird come through whole.

## 0.15.0 — 2026-12-14

Redesigned settings pages, safer mail row buttons, a Mark all as read that acts only on what you see and asks first, sending that matches what you see, contact merges that keep every detail, and many fixes across Calendar, Tasks, Files and Settings.

- Settings: Account, Password & sign-in, Folders & tags, Out of office, Calendar and Contacts are redesigned as one centred column, with editors that open in place and deletes that ask on the row. Nothing the old pages offered is gone.
- One "Show advanced settings" switch at the foot of the settings sidebar now covers every page. It stays on this computer, and settings search still finds the hidden rows.
- Settings pages leave room after the last box and keep the boxes clear of the scrollbar. The account you're editing stays in the page header. The storage chip at the top of each page is replaced by a short note on the rows stored somewhere other than the rest of the page, such as "Only on this computer". The settings icon is now a gear.
- Account: one card per signed-in account, addresses and signatures edited in place, and new unified Unread and Starred lists.
- Password & sign-in: app passwords and API keys open in place and show the new credential once with Copy; mail-app connection details can be copied.
- Folders & tags: move a folder from Settings, and find tags used in your mail that aren't in your tag list yet.
- Out of office: preview the automatic reply, and discard a half-typed forwarding address without losing the message.
- Calendar: default reminders for each calendar, and drag, the arrows or Alt+Up/Down to reorder calendars.
- Contacts: rename or remove contact categories across all your contacts, and a preview of the contact list order.
- Filters: a dragged filter lifts and follows the pointer, the others slide aside, and a faded slot shows where it will land. Conditions and actions read as one line of If/Then text, with the full text on hover.
- Sign in again with a different method for the same account to keep its settings and drafts.
- All mail and unified mailbox changes from device sync or Inbox settings sync now refresh the sidebar and any open All mail or All inboxes list.
- Mail list: a hover button that deletes, archives or marks spam fades in and only acts once it has been on screen for 300 ms, so a quick click on a row opens the message instead of removing it. Star and Mark as read still respond at once.
- Mail list: in compact rows the sender, subject and status marks keep their space beside the hover buttons, the floating buttons follow their saved corner, and More and Tag open next to their button.
- Checking messages: removing one check keeps the others, unchecking no longer marks the previous message read, and going back to one check restores the reader, its open cards and scroll position. Dragging and cancelling leaves unread mail unread.
- Dragging mail to the sidebar opens collapsed folders after a short pause, scrolls at the edges, and names the destination, also in the folded sidebar. Combined views have their own icons.
- Spam and phishing warnings wrap in narrow windows, each expanded message shows its own routing and authentication details, and long attachment names keep their extension.
- Mail search: sidebar tags open their mail, a search follows you into the folder or tag you open, and the header names everything that limits it, such as "Trash · Starred". Repeated filters combine instead of replacing each other, and a search that can't match anything says why.
- Mark all as read acts on exactly the search or folder on screen, in every account it covers, including mail not loaded yet. When it reaches past the loaded rows it shows the exact count and asks first, and it checks again before writing: if anything changed, nothing is written and it asks again. The sidebar's menus work the same way.
- Search filters keep your entries when one is invalid, keep their buttons in view in short windows, and offer the date presets from a menu. In narrow windows a "+N filters" menu shows the restrictions that don't fit. No tags also covers tags imported from other apps.
- Mail list: Ctrl+A and the checkbox say whether they select the loaded messages or all of them, empty Unread and Starred tabs name their filter, and paging through combined views reaches every message, even while new mail arrives.
- Contacts: merging duplicates shows each card's names, emails and phones, lets you leave cards out, and asks which name to keep when they differ (Sr. and Jr. always ask). The confirmation names the card that stays and each one deleted.
- A merge keeps every number, address, account, note and logo that differs, and combines entries that show the same thing, whatever their capitals, spacing, labels or preference. The preferred email is kept, and links from other contacts, such as a spouse, move to the merged card. Merge All only offers sets it can merge and says which merged and which were skipped.
- Contacts: Email uses the preferred address or asks which one when several have none, new contacts go to the address book you chose, categories can be picked, created and removed in the editor and match whatever their capitals, and the wheel scrolls the right way everywhere.
- Files: image previews zoom around the pointer, pan by dragging or with Shift+wheel, and keep Details open and the zoom as you step through images. Narrow windows tuck the folder path into a menu and drop optional columns, and documents with wide tables offer a Wide tables view.
- Settings: half-typed names, renames and colours in the calendar editor survive leaving the page, a chosen folder move destination is kept, switching editors asks before dropping changes, and resizing the window keeps what you're typing, with the field scrolled into view.
- Settings at large text sizes: labels, units such as "days" and dropdown choices wrap instead of being cut off, and the AI Instructions and Saved prompts editors keep Cancel and Done in reach at the smallest window size.
- Clicks on toasts, tooltips, transfer progress cards and file-drop notices no longer reach the mail or switches underneath, and a toast that appears while you hold the mouse button cancels the click below it.
- Sending: what you see is what's sent. The files that go out are exactly those in the attachment tray plus the pictures still in your text, so a deleted quote no longer sends its images, and each picture keeps its file whatever you edit around it. Two different files with the same content are both kept.
- Plain-text mode: pictures from a forward or reply show as ordinary attachments in the tray and only go away when you remove them there. Forwards of HTML-only mail turn the HTML into readable text, and an untouched reopened draft sends exactly what was saved.
- Templates: once you change a recipient, inserting, undoing or redoing a template never adds or moves anyone, so a Bcc recipient can't end up in To. Inserting the same template twice no longer doubles recipients, and "Still to fill in" only checks text you wrote yourself.
- Windows: opening the first message no longer freezes the window while the HTML view starts. The text shows at once and the full message appears when the view is ready.
- Composer: address suggestions stay inside the window and the wheel no longer changes the keyboard pick; recipient chips tell same-named people apart and show the full address on hover. Every attachment can be reached and removed, and Schedule send shows one consistent time.
- Composer: copy and paste keep formatting and pictures, including screenshots pasted from the clipboard. A picture that fails to upload stays in the draft with Retry and Remove, and the message only goes without it after you approve that.
- Sending: each send attempt lists every warning at once (empty subject, a promised attachment, pictures left out) and each needs its own approval. Undo Send brings back the full draft.
- Drafts: an untouched reply or forward no longer leaves a saved draft, restored drafts are kept when you switch between them, deleting a draft that holds only a picture asks first, and quitting with an unsaveable draft offers to keep it on this device.
- Calendar: saving an event explains a missing start, a missing end or an end before the start, monthly repeats such as "the last Thursday" are kept, a dragged event lands where its preview showed, and the location stays visible from hover to click.
- Tasks: search matches titles and notes, keeps its text and clear button in narrow windows, and focuses with /. Ticking a task off can be undone with Ctrl+Z.
- Calendar and Tasks search come back as you left them, and no longer show up in Mail's search box. Clicking into search closes any open menu or date picker first, and never throws away a half-set custom repeat.
- In Calendar and Tasks, the wheel over an open menu or date picker no longer scrolls what's underneath, and a menu's actions always apply to the item it was opened for. Clicks in the More menu no longer reach the task's Delete button underneath.

## 0.14.0 — 2026-12-13

Sign in with your password and authenticator code, a redesigned Filters page with drag to reorder, a tidier Show details, and fixes for trusted senders, settings sync and settings search.

- Sign in to Stalwart with your password and authenticator code, in the browser, or with an app password. You can use your own Stalwart sign-in client. Full permissions require the client to allow `urn:stalwart:oauth:scope:full`. With full permissions, app passwords and API keys can include AI and archive access.
- Reorder filters by dragging, with the arrows or with Alt+Up/Down. The editor previews matches in recent mail. A filter blocked by an earlier one is marked and offers Move above it. New filters get a suggested position and show which filters they would block. When AI asks to add a filter, its approval shows the position and any filters it would block.
- Show details, beside the recipients, opens a tidier view of message routing, authentication and spam analysis.
- Privacy: senders in your Trusted Senders address book are trusted again, and turning Sync with address book on or off moves your trusted senders as it says.
- Settings sync: Tell accounts apart, reply-only addresses and All mail now sync as the settings page shows, and a leftover hidden switch no longer turns the account dot off.
- Device sync now applies each "This device only" switch to every setting on the pages it names. Do not disturb, the calendar view and the Desktop app settings stay on each device. If Preferences was kept on this device before, Mail and Calendar are now kept on it too. The MCP server list is no longer part of device sync.
- Password & sign-in now shows "How you sign in" and offers "Sign in again…". You can copy the two-step setup's secret key and link. The server chooses the encryption-at-rest algorithm.
- Leaving Settings now asks about a half-typed email template or forwarding address instead of losing it.
- Settings search finds Email templates and Server rules, and no longer leads to settings mdmail doesn't have.

## 0.13.0 — 2026-12-12

Calendar event previews and a side-panel editor, task ticks with Undo and no flicker, completion that learns your own phrases, clearer spam details, and a fix for Hub updates getting stuck.

- Calendar: one click on an event opens a preview; a double click opens the editor in a side panel, which can switch to a full view without losing what you typed. The editor gains time zone, visibility, colour, the calendar's default reminders, attachments and Duplicate.
- Tasks: ticking a task strikes it through in place for a few seconds with Undo before it moves, and Calendar and Tasks no longer flicker when they refresh.
- Completion suggests the phrases and short replies you use often (Tab accepts, Esc dismisses). It learns only from your own sent text, never quotes, forwards or signatures, stays on this computer, and is backed up only through your own device sync. No AI is involved.
- Spell check no longer underlines the names of people you write to.
- Show details uses a two-column layout with selectable values; the spam chip in the header now appears only for spam, and Stalwart's new AI spam verdict is shown (for example "TRANSACTIONAL").
- Search results: Delete, Archive and shared-account permission checks use each message's own folder, including mixed selections.
- Windows: Hub and the installer can close mdmail for an update again, instead of waiting until it is ended by hand. A draft that fails to save still asks before quitting.
- The AI assistant button closes the panel in one click after you return to Mail.

## 0.12.0 — 2026-12-11

Clickable reader header with message details and the spam score, Not spam in the Spam folder, a task right-click menu, Markdown previews in Files, and AI fixes.

- Reader header: click the sender for a menu (Copy address, Add to contacts, Write to, Mails from this sender), and click "to me" for the full To and Cc lists with the message's details: routing, identifiers, size, authentication (SPF, DKIM, DMARC, reverse DNS) and spam analysis, including whether Stalwart's AI spam check reviewed it.
- The spam score chip ("Spam Score 1.3 · ham") reads only the spam headers your own server added, so a sender can't plant a clean verdict; current Stalwart's spam header format is now read too.
- In the Spam folder the reader, the selection bar and the command palette offer Not spam, and the ! key does Not spam there, also for search results from Spam.
- Tasks: a right-click menu on a task row (Open, Mark as complete or not, Add subtask…, Due date, Delete), and clicking a row's circle ticks the task.
- Files: .md files show rendered (headings, lists, tables, highlighted code, links through the usual link checks) instead of as plain text.
- Returning to a folder, or to Mail from another page, with new mail above where you were shows the list from the top, so the new message isn't hidden.
- A reply leaves a blank line between your text and the "On … wrote:" line.
- AI: long messages load again (the open-message read no longer gives up after 3 seconds), and a shortened body is sent with a note saying what was left out.
- AI: the assistant panel keeps its conversation when you visit Settings or another page, and shows it again when you return to Mail.
- Copy to names your other accounts as the sidebar does, instead of by an internal id.

## 0.11.0 — 2026-12-11

Windows draws messages inside the window, messages open quicker and cleanly, and fixes from an outside audit: web stylesheets, PDF links, dark logos, tooltips and more.

- Opening a message is quicker and cleaner: the message before no longer shows through and the next one appears in one cut, the loading bars only appear when a message takes longer than a moment, and the messages next to the open one (and the one under the pointer) are fetched ahead, so moving through the list shows each at once.
- Windows: HTML messages, conversation pages and file previews are now drawn inside the window instead of in a separate child window. Menus, tooltips, dialogs and notifications appear over the live message, which keeps running underneath, with no frozen picture or flicker when they open or close. While a screen reader is running, messages use the previous view so their text stays reachable.
- Windows: resizing the window keeps an HTML message in step with it (mostly without a strip of background at its edge while it grows), and a message's own mouse pointers now show.
- A light message that draws its own white boxes now gets a white page, instead of white boxes on the reader's cream.
- A message whose styling comes from a web stylesheet now shows the remote content banner, so you can load it.
- Links in a PDF preview now open (in your browser, or a new message for an email address).
- A message with a transparent background now sits on the reader's colour instead of a white page.
- Dark mode: dark logos and icons drawn in a message (inline SVG) are lightened so they stay visible.
- Reader toolbar tooltips say what a press does: Mark as read on an unread message, Unstar on a starred one, also from the keyboard.
- When the HTML view cannot start, the status line says why.
- macOS and Linux: messages use the system font instead of the engine's default.
- Blocked remote content: a picture with its own copy in the message still shows; only its sharper web copies wait.
- Esc in the side-by-side layout closes the open message and clears the selection, as the shortcut list says.
- Windows: each start clears the mail view's web data from the last session (cookies and storage of remote content you allowed), as macOS and Linux already do.

## 0.10.0 — 2026-12-09

Bulwark 1.22.2 parity: Settings and Admin reorganised, formatting toolbar by default, templates, invitations, task editing, new mail actions, favourites and more search terms, and many fixes.

- Mail actions: mark as read after replying or forwarding (on by default); in Trash, Archive becomes Restore (back to the folder the message came from); in Archive it becomes Move to Inbox; Edit as new on sent mail; "Archive after replying" (off by default) and a File in folder button in replies and forwards; Copy to another folder; Empty folder… and Run rules on a folder. A reply reopened from Drafts is still archived or filed when sent.
- Replies and forwards open with the formatting toolbar. The quoted original is one block you can remove (Backspace, selection or "Remove quoted text", with Undo); "Edit quoted text as plain text" lets you edit inside it; your signature stays editable.
- Templates: insert, save and Save as template on a message, keeping formatting and inline pictures. A template saved from a reply or forward leaves out the quoted original and its "On … wrote:" or forward header.
- Invitations: answer from the reader and the calendar, guests in the event editor; scheduling mail is sent only when you ask for it.
- Calendar: create an event from a message; event Status, Meeting link, an overlap warning and a default event length; export an event as .ics (repeat rule and exceptions included).
- Tasks: reminders, Status, custom repeat, per-occurrence completion with Undo, every occurrence on the calendar grid, and subtasks (Add subtask, Subtask of).
- Folders: Favourites at the top of the folder list (your pins became favourites), and a setting that hides unsubscribed folders from the list (they still appear in Move to and in search).
- Search: `body:`, `larger:` and `smaller:` (KB), and No tags, with fields in the Filters panel; saved searches in the search dropdown and the Filters panel, synced between devices.
- Reply-only addresses: keep an address out of the From list for new mail and still reply from it.
- Keyboard as in Bulwark: Ctrl+Shift+Enter opens Schedule send, Ctrl+S saves the draft, `n` opens the next unread message.
- Sender check: a warning for forged or unverified senders, with SPF, DKIM and DMARC details.
- Reader safety: a link shows its real destination before it opens, and asks when the text and the destination disagree; no remote content for forged or Junk senders even if trusted.
- Password & sign-in: a QR code for setting up two-step sign-in; a panel with your server's settings for other mail apps; export a whole account as EML or MBOX. Accounts with two-step sign-in are sent to single sign-on or an app password instead of a code field.
- Filters shows Stalwart's server-side rules (from Outlook or Stalwart's web app) read-only. Admin › Domains shows each domain's DNS records with Copy; Admin › Delivery queue shows why each recipient failed; Admin explains a missing licence.
- Files: cut, copy, paste and duplicate.
- Stalwart is now detected correctly, which turns on its 7-day scheduled-send limit, a full reload when the server's sync state goes backwards, and faster conversation lookups.
- Fixes: a send where every recipient is refused goes back to Drafts with the server's reason; auto-reply off keeps your other Sieve rules; "body does not contain" filters are no longer saved inverted; a lost cancel of a scheduled send is checked before rescheduling; a stale form or first sync no longer deletes a synced AI key; Recover deleted items loads more pages and labels item types.
- The reader's menus have "Delete conversation" under Delete (for a message whose conversation has more than one message in the list), as in Bulwark 1.22.1. It does what ticking the conversation's row and pressing Delete does: the same question, the same Undo, and your Delete action setting.
- In the composer, Ctrl+Shift+C shows and focuses Cc and Ctrl+Shift+B shows and focuses Bcc, in both the plain and the formatted composer; the shortcut list says so.
- Delivery notifications (DSN), as in Bulwark: the composer's new Options button (the sliders at the foot) has "Request read receipt" and, where your server offers DSN, "Delivery notification". Settings > Privacy & security > Read receipts has "Request delivery notifications by default" next to "Ask for a read receipt"; both now start the composer ticked and can be unticked for one message. A delivery notification asks the next servers for a report (RET=HDRS, NOTIFY=SUCCESS,FAILURE,DELAY); a server that does not offer DSN is sent nothing.
- Settings lists Notifications before General, as Bulwark does.
- Settings > Composing has a Proofreading section holding "Underline misspelled words" and "Writing language", out of Writing. Settings search still finds them as Writing, Spell check and Spelling.
- The composer has its formatting toolbar by default, as in Bulwark. Settings › Composing › "Plain text only" turns it off; a composer that is already open keeps the mode it opened with.
- Settings is reorganised to follow Bulwark's layout. Pages now are: Account (with your email addresses), Password & sign-in, Privacy & security, Notifications, General, Desktop app, Appearance, Accessibility, Message list, Reading, Composing, Folders & tags, Filters, Out of office, Recover deleted items, Calendar, Contacts, Files, AI Assistant, Backup & sync, Troubleshooting and About & updates. Some pages are new (Privacy & security, Desktop app, Out of office, Recover deleted items, Troubleshooting); Addresses are now part of Account (the signature switches and reply identity moved to Composing), and Deleting & retention is part of Message list. Text size, message text size, confirmations and similar settings are together on Accessibility. Your saved settings are unchanged; only where you find them moved.
- Existing page links and names still resolve, and Settings search finds a page or setting by its earlier name: Accounts, Account & addresses, Addresses & signatures, Security, Remote content, Default mail app, Startup, Link handling, Deleting & retention, Deleting & archiving, Rules, Rules & auto-reply, Filters & out of office, Sync & backup, Backup & import, Backup & reset and About & backup.
- Settings search now works as in Bulwark: each word you type must start a word, and all of them must be in the same setting. Short single words (under six letters) match names and not descriptions.
- Settings hides pages your server cannot use (Filters, Out of office, Calendar, Contacts, Files, Recover deleted items). If you open one from a search or a link, it says "Not available on this server" and why.
- Admin follows Bulwark's layout: a sidebar with Overview first, then Server (Accounts, Domains, Delivery queue, DMARC reports, Cluster), Operations (Tasks, Actions) and System (Monitoring, Logs), a search box over the pages, and a description under each page title. The ten monitoring pages are now chips on Monitoring. If the server refuses your admin key, an Admin key button opens Password & sign-in, where the key is kept.
- Linux (X11 and XWayland): with no saved size, the window now opens at its full size instead of about 70 px smaller (the room for its shadow was taken out of it).

## 0.9.0 — 2026-12-09

Linux window shadow and a working message view, no double send when you send again, AI connections that merge across devices, and Settings that no longer lose unsaved changes.

- Linux: the mail window has a soft shadow and rounded corners, drawn by mdmail itself (on Wayland, and under XWayland where the window manager supports it, as KDE's does). `MD_SHADOW=none` turns it off.
- Linux: HTML messages show again instead of a dark box, and right-click in a message opens its menu (before it did nothing, and under XWayland a click into the message could close mdmail). Messages are now drawn without the graphics card; `MDMAIL_WEBKIT_GPU=1` brings back WebKit's own choice.
- Sending again after mdmail could not confirm a send now first checks the server once more, a few seconds later, for the earlier send. If it went out after all, it counts as sent and no second copy goes; if the server cannot be checked, nothing is sent again.
- Signing in with the browser now also asks Stalwart to let mdmail manage app passwords, API keys, passkeys, your password and account settings, when the server offers it. If one of those is refused after an earlier browser sign-in, mdmail says to sign in again to allow it.
- Windows no longer offers the Mica and Acrylic window backdrop (Settings > Appearance > Window backdrop is gone): the title bar, rail and folder pane are a plain colour on every system. An old choice in your settings or a backup is ignored.
- Settings > Appearance no longer has Corner radius: it changed only parts of the mail window and nothing in Calendar, Contacts, Files, Admin or Settings. An old choice is ignored.
- A picture in a message that fails to load no longer shows the engine's bordered box with a question mark at the picture's full size. A web picture that could not be fetched takes no room (its alt text, if any, shows as plain text); an inline picture the message does not contain, or that was too large to show, draws as the same quiet box as a blocked picture.
- AI connections: saving them no longer deletes an API key that came in by device sync while Assistant sync is paused on this device.
- Settings > AI Assistant labels an API key "This device" until a sync passphrase exists and key sync can run, instead of "Synced" (it also shows right after start-up and offline, when a passphrase is already stored, and updates when key sync becomes ready).
- Settings > AI Assistant: typing an API key again, even the same one, to re-check which address it is for now counts as a change you can save or discard.
- Settings: leaving or quitting with an unsaved out-of-office message or address now asks first, and Save in that question really saves them to the server (before, an editor's Done kept the text on the page only, and it could be lost without a word). If the server refuses, Settings stays open with the reason.
- Settings: quitting or leaving while still typing in a field (for example an AI connection's name) asks about the unsaved change instead of losing it.
- Settings: removing the account you are signed in to asks about unsaved Settings changes before the removal starts, so cancelling the removal keeps them.
- Settings: a search that moves away from a field you typed in saves that field (or says it was not saved) at once, not at the next click.
- Scheduled: when the server does not answer a Reschedule, mdmail asks it whether the new time was set before doing anything else, instead of putting the message back at its old time or in Drafts, which could send it twice. If even that check fails, nothing more is changed; when the list is read again and the message is no longer scheduled, mdmail checks once more and, if the server has no send for it, offers Move to Drafts (it is in Sent until then).
- Scheduled: when Cancel send works but the message cannot be moved back to Drafts, mdmail now says the send is cancelled and the message is in Sent for now, with a Retry that moves it, instead of "Could not cancel the send".
- Sync between devices: AI connections now merge one by one. Editing different connections on two devices before they sync keeps both edits (before, one device's whole list replaced the other's); for the same connection the later change wins, and a removed connection takes its synced API key with it. Older mdmail versions still sync the list as a whole.
- Mail: a popup or dialog that opens while you drag the message list's or folder list's scrollbar (for example Ctrl+K) now ends the drag, and a held scrollbar track stops paging behind it.

## 0.8.0 — 2026-12-08

Rebuilt Settings (search everything, clearer pages, scope labels, three saving rules), AI connections side by side, and animated hover and draggable scrollbars across every view.

- Settings search finds headings, earlier names and controls on pages you have never opened, including app passwords and two-step sign-in.
- Dependent settings stay under their parent and explain when they are available. Turning a parent on or off keeps the rows in place.
- Settings groups account, app, mail and maintenance pages by what they control. Scope chips identify account, device and synced settings. Existing page links and names still resolve.
- Settings uses clearer labels and consistent spelling. Each tag takes one row, with its full path, colour menu and delete action.
- Settings shows the scope of each control on mixed pages, including preferences synced through Inbox or Files. Switching accounts from Settings reopens the same page. System notification settings leave in-app controls available, and calendar hours and forwarding options stay editable where they still apply.
- Calendar, Contacts, Files, Admin and the notification centre now use the shared hover and press animations. Their scrollbars and the reader’s scrollbar support dragging, track paging and Escape to cancel. Dragging to the end of Calendar’s Agenda loads more dates when Free scrolling is enabled.
- Settings commit changes in three ways only: toggles, choices and buttons apply at once; a one-line text applies when you leave it or press Enter; rows in a section with its own Save (AI Assistant, out of office, an address being edited, a new tag, calendar, address book, folder or masked address, a multi-line editor) wait for that Save. A wrong value in a field (retention days, the sub-address delimiter, a tag name) now shows an error under the field and keeps what you typed, instead of a passing message that put the old value back; retention days outside 0 to 3650 are refused instead of quietly capped. The multi-line editor inside a saved section says Done instead of Apply to draft.
- Design tokens, rest: the mail list, folder menu, reader, composer, notification centre, shortcuts and risky-action panels, empty and loading states now take their colours, type sizes, corner radii and button heights from the shared token module, and the lint test covers them. No visible change: the screens are pixel-identical in light and dark. Only names changed (star colour, warning fill, scrim, white-on-colour ink, the 28 px and 32 px buttons).
- Settings > AI Assistant shows the connection list beside the selected connection on wide windows. Smaller windows stack the list above the details. Use Up and Down to select a connection and Enter to move to its details.
- Settings > AI is now three tabs: Connections, Assistant, and Memory & history. Connections lists every service the assistant can use, with the default starred; add as many OpenAI-compatible connections as you like, each from a preset (OpenAI, OpenRouter, Ollama, LM Studio, Groq, Mistral) that fills the address, or Custom; Anthropic and Claude on this computer are types of connection. Each has its own key in the system key store (removing a connection deletes its key), Test connection, Make default, and its own models in the panel's menu. Your earlier settings move over on their own, keys included, and the assistant's Service menu lists the connections by name.
- Dialogs, second slice: the dialogs with a body of their own now draw through the same builder as the confirmations, so their card, scrim, button order, accent and keyboard start follow one rule: the scope, custom-repeat, event, import, URL-import and subscription dialogs in Calendar; Schedule send and Insert/Edit link in the composer (Remove link is red); the send warning (Back to editing is the default); Copy code (Cancel is the default, Copy a plain button); Open this attachment? (Cancel is the default); the Files upload conflict (Keep both is the default, Replace a plain button); New tag; and Admin's Run this action? (Cancel is the default, so one Enter no longer runs an action on the server), action forms (no Enter for half a second) and results. Not moved: the keyboard-shortcut sheet, the command palette and the Contacts import and editor, which are not question dialogs.
- Controls: the mail list's and the folder tree's scrollbars can now be dragged, and a click on the track pages (held, it repeats). Hover and press on the rail, the title-bar buttons, Compose, folder rows, list rows and the reader toolbar fade per control, so moving quickly across several no longer cuts a fade short. Menus open and close with the same drop-and-fade over an HTML message as over the rest of the window, and their rows' hover fades. An HTML message's scrollbar now looks like the window's: thin, no arrow buttons, the theme's colour.
- Dialogs: confirmations are no longer red unless they delete, discard, empty or remove. Ordinary questions (Copy, Create address, Choose file) put the accent and Enter on their action, after a short pause against stray keys; risky ones that delete nothing (Archive, Send another copy, Open this link, Turn on, Reset, Block sender) keep Cancel as the highlighted default. The sidebar's and Settings' confirmations fade in and out, and their buttons' hover fades. The scheduled-send question's buttons read "Keep scheduled" and "Cancel send". The list and folder scrollbars no longer respond under an open dialog.
- Small windows and first use: below 900 px wide every view folds its sidebar as Mail does (Calendar, Contacts, Files, Settings and Admin gave it 233 px and cut their titles and values; its button is in the strip). Below 760 px Settings and Contacts show one pane at a time (the list of pages or contacts, then the page or contact under a Back button), Admin's cards stack in one column, and Files' columns shrink to fit. A folded sidebar no longer draws its New event, New contact or Upload button over the title bar. An empty Files folder offers Upload and an empty address book offers New contact. Sign-in says "Works with Stalwart mail servers" instead of naming JMAP. The Files preview starts under the window's title row, follows the light theme, and the PDF viewer's own page counter is hidden so the preview's "1 of 2" is the only one. Blocked remote pictures in a message draw as a quiet box of their size instead of the engine's broken-image glyph, and in the light theme a message that only has a picture or table cell with a background sits on the reader's page colour, with no white box around it.

## 0.7.0 — 2026-12-08

Quieter account switching, scheduled-send controls, Undo for moves, one right-click rule, input methods everywhere and Settings that keep unsaved text.

- Switching accounts no longer flashes a "Switching to …" progress window with a Cancel button. The view stays as it was (not clickable) until the new account is ready, with the status line saying what is happening (it stays for the whole switch, and after 2 seconds adds "Press Esc to cancel"). Single sign-on keeps its own Cancel button.
- Input methods (Japanese, Chinese, Korean and others) now work in every text box, not only search, the composer and sign-in: Calendar, Contacts, Files, Settings, the search filters, the schedule dialog, the sender override, the new-tag card, the command palette and the shortcuts filter. The candidate window opens at the box (at the caret in multi-line notes). Password boxes still never get one.
- Reader: dragging a text selection past the top or bottom of a plain-text message or conversation now keeps scrolling and growing the selection while you hold the button; it stops when you let go or move back inside.
- Design tokens: Calendar, Admin, Files, Contacts and the dialogs now draw their text sizes, corner radii, button heights, scrim and file-type colours from one token module, and a test fails when a page uses a raw colour, type size, radius or button height instead. Buttons in those pages come in two heights (32 and 28 px); contact and group titles use the same size as other page titles; an image is one purple in the reader, the composer and Files; the Calendar and Admin popups share one corner radius; the reader's generic document attachments turn from grey to blue.
- Scheduled send: a message open in the Scheduled folder now shows "Scheduled for <time>" with Cancel send (asks first, then the message goes back to Drafts), Edit (cancels the send and opens the message in the composer) and Reschedule (the schedule picker, then the release moves to the new time).
- Safety nets: Merge duplicates in Contacts now asks first; dragging an event to a new time, dragging or moving a folder in the tree and moving files in Files now say what they did with an Undo link on the message; closing the event editor or the contact editor with Esc or Cancel after you changed something asks Save, Discard or Cancel. When an update has been downloaded, a quiet notice offers Restart to update. In the selection bar the buttons read Mark as unread when every selected message is read and Not spam in Junk.
- Files: the Trash now has an Empty trash button (it asks first, then deletes everything in it for good), and Upload folder in the command palette picks a folder and uploads it with its contents.
- The account menu's Unified inbox entry now turns the unified inbox on or off instead of pointing to Settings; the rail, the open view and Settings no longer show "not built yet" text.
- Right-click now follows one rule in the mail list, the folder tree, Contacts, Calendar and Files: an item outside the selection gets its menu alone (the selection and the open item stay as they are), an item inside the selection acts on the whole selection, and the item the menu is open for wears one outline mark in all five. Files used to select the row you right-clicked. Shift+F10 or the Menu key now opens a menu on the focused folder, contact, event and file.

- With Settings > Accessibility > Single-key shortcuts off, no letter or symbol key acts any more: e, #, r, s, u, !, v, l, / and the other mail keys, and Calendar's t, d, w, m, a, l and c, used to act anyway. Chords (Ctrl+R and the like), Enter, Delete, the arrows and the command palette still work.
- While you type in the search box, Ctrl+R, Ctrl+Shift+R, Ctrl+U, Ctrl+Q, Ctrl+Shift+G, F5 and F9 no longer act on the selected message, and Alt+Left no longer leaves the message; Ctrl+K, Ctrl+N, Ctrl+Shift+M, Ctrl+1 to 4, Ctrl+Shift+F (search filters) and the accessibility options still work there.
- On a Mac, Mark as read is Cmd+Shift+U (Cmd+Q quits), the accessibility options are Option+Cmd+A (Option+Shift+A types a letter) and Back to the list is Cmd+[, also from inside a message (Option+Left moves by word); the shortcuts sheet, tooltips and command palette show the Mac's ⌘, ⌥ and ⇧ symbols.
- The shortcuts sheet now lists only keys that work and every key that does: it adds Back to the list, F6, Tab, Shift+F10 and the folder keys F2 and *, and notes that Space opens a message when the reading pane is off.
- Settings no longer throws away what you typed in a multi-line setting (signature, filter script, out-of-office message, trusted senders, AI instructions). Searching or opening another Settings page puts the text aside and brings it back when you return to that setting; leaving Settings or quitting with unsaved text or AI changes asks Save, Discard or Cancel; switching accounts asks too, and unsaved text is never applied to the other account. A failed save keeps the editor open with your text.
- The assistant can now create a filter with several conditions and several actions, matching all or any of them (for example "from X or subject contains Y: move to Bills and mark read"). The approval card lists every condition and action and the Sieve change as before, nothing is saved until you approve, and the filter then appears in Settings > Filters where you can edit it like any other.
- Turning off "Unread count on the taskbar icon" now also removes the number from the taskbar icon, the tray and the Dock; it used to hide it only in the window title.
- Files: "Show file icons" now hides the icons in the list and grid, and the layout, sort and sort order you choose in Settings apply to an open Files view at once instead of the next time Files opens.
- Files: the Details panel now stays open or closed the way you left it.
- The gear button in the assistant now goes straight to the AI settings instead of opening a menu that repeated what the header already offers (service and effort).
- Rules are now called Filters everywhere (Settings page, buttons, messages); searching for "rules" still finds them. The Filters list now reads the server again when you come back to the window, so a filter changed elsewhere shows without reopening Settings.
- Replying to or forwarding a message from another signed-in account in the unified view (All Mail) now switches to that account and opens the reply from its address, instead of using the account that was open; an open message is parked first.
- The search Filters panel now opens under its button with its right edge level with the button, stays inside the window, and is tall enough that Cancel and Search are no longer cut off at its bottom edge.
- A message that says something went wrong now looks like it: "Couldn't open …", "… is not connected right now", "… were skipped" and "… needs to sign in again" get the warning triangle and stay up longer instead of the green tick, and a mail action that fails (archive, delete, move, mark) offers Retry on its message. The note of a Calendar task that failed to save no longer stays on screen after a retry saves it.
- Buttons now act when you let go over the button you pressed, in confirmation questions, New tag, the risky-attachment question, the import/export Cancel, the notification centre, the search suggestions and Filters, the shortcuts sheet, Admin, Settings (page list, AI Save and the multi-line editor's Save and Cancel) and the composer placeholder: pressing and dragging off, Escape or switching windows cancels, and the button looks pressed while it is held. Before, many of them ran on the press, so "Apply to draft" or a delete confirmation could fire before you let go.
- Settings > About & backup: the Updates row now refreshes as soon as a check starts, finishes, finds an update or fails, instead of staying on its old text.
- Resetting settings, importing a settings file and Accessibility > Reset now take effect straight away (theme, text size, layout, lists), not only after the same value is picked again or after a restart.
- Accessibility > Reset now asks first and puts back only the settings on that page; text size, conversation view and the delete and archive confirmations stay as they are. Import settings also asks first and says it adds to your settings instead of replacing them.
- If mdmail cannot write your settings file, it now says so with a notice, and About & backup offers Save settings again; it also says once when the file could not be read at start and changes in that session are not saved.
- Refresh cached data now also reloads contacts and calendars, as its description says.
- When the server can't be reached, mail no longer says "All done": a folder that could not load shows "Can't reach" your server with the real error under Details and a Not connected bar with Retry now, and messages already on screen stay with a note that they may be out of date. F5 or Retry now says "Trying again…" and brings the list back once the server answers, and mdmail also reconnects by itself. Calendar, Contacts and Files show a Try again button when they could not load.
- With an empty folder, the reading pane no longer asks you to choose a message: it says there is nothing to read and shows the keys to write, search and open the shortcuts.
- Copy in the right-click menu of an HTML message now copies exactly what you selected, including joiners (a family or scientist emoji) and left-to-right or right-to-left marks; it used to drop them. Selecting text in a plain-text message after changing Message text size now follows the text you see, and Shift with the arrow keys, Home or End extends or shrinks a selection in the reader.
- A toast, a Settings switch or a hover over a row in Calendar, Contacts or Files now redraws only the part of the window that changes, and typing in the command palette or moving in the shortcuts sheet only that card, so large windows keep up and the screen no longer flickers on big monitors.
- On Windows, the sidebar and title text no longer look smeared when mdmail's theme and Windows' app mode differ (for example a light theme with Windows in dark mode): the window frame now follows mdmail's theme, not Windows'.
- Windows: Settings > Appearance > Window backdrop chooses Mica (as before), Acrylic or None for the frame behind the title bar, rail and folder pane.
- HTML messages and file previews no longer flash white before they appear, and when you switch between light and dark the message changes colour together with the rest of the window instead of a moment later.
- Switching folder, message, view or Settings page now changes the screen at once instead of blending the old and new content over each other, which removes the flicker; Reduce motion no longer matters for this.
- The sign-in screen now fits a small window: it scrolls, keeps the box you are in on screen, and no longer cuts off Sign in, single sign-on or the authenticator link, even with larger text.
- Menus open faster when HTML messages are on screen: only the messages a menu actually covers pause under it, the rest stay live, their pictures are no longer squeezed when the window changes size, and on Linux covered messages no longer show the words "HTML message".
- "Reading pane at bottom" was removed from Mail layout because it behaved like Split pane; a saved choice of it now shows as Split pane.

## 0.6.2 — 2026-12-07

Sync between devices now starts on servers that rejected the old settings format.

- Sync between devices no longer gets stuck on "Could not send pending Inbox settings before migration"; your local settings are carried across.
- Settings saved with the Inbox now use a format Stalwart accepts.
- Device sync status has View details with the full error text.

## 0.6.1 — 2026-12-07

mdmail now runs on macOS and Linux, and can keep your settings in step across devices.

### macOS and Linux

- mdmail runs on macOS (Apple Silicon) and Linux (x86_64), with the same mail, calendar, contacts, Files and assistant as on Windows.
- Download the macOS DMG or app ZIP, or the Linux AppImage, from the release page. The macOS app is not notarised: on first launch, open System Settings > Privacy & Security and choose Open Anyway.
- On macOS, sign-ins are kept in the Keychain; on Linux, in the Secret Service.
- On macOS, mdmail opens mailto:, webcal: and .ics links and files, and Settings can make it your default for mail and calendar links.
- Start at login, notifications with actions and the Dock unread badge work on macOS, and remote images follow the system proxy.
- HTML mail, conversation cards and HTML and PDF previews show in WKWebView on macOS and WebKitGTK on Linux.
- Linux needs GTK 3 and WebKitGTK 4.1 for HTML mail (libgtk-3-0 and libwebkit2gtk-4.1-0 on Debian and Ubuntu, webkit2gtk4.1 on Fedora). Without them, mail opens in the plain-text reader.
- On Linux, mdmail runs under X11, including XWayland on a Wayland desktop.
- Opening mdmail a second time hands off to the running window.
- On macOS, mdmail asks for notification permission, uses a menu-bar icon that follows light and dark mode, keeps clear of the window buttons, and no longer flickers HTML mail when a menu opens elsewhere.

### Sync

- Turn on Sync between devices in Settings > Backup & reset to share your settings between installs through your own Stalwart Files.
- It syncs preferences, pins, mutes, trusted senders, assistant settings, memory and chat history, and the MCP server list. Settings that belong to one device stay there.
- AI API keys sync encrypted with a passphrase you set once and enter on each device.
- Pause any section on one device with This device only. An upgrade keeps Inbox sync until the first Files sync succeeds.

### Updates

- mdmail updates itself on macOS (the app bundle) and on Linux (the AppImage), and saves your drafts before it quits.
- Windows still updates through Hub or the installer; Hub is Windows-only.
- Debian packages and copies mdmail cannot replace show a download link instead.

## 0.5.0 — 2026-12-05

mdmail brings a redesigned mail experience, an AI assistant, calendar and account improvements, and in-app updates.

### Mail

- Messages are grouped into conversations by default; turn grouping off in Settings > Reading.
- Conversation cards expand in place, fold long threads, show new replies, and offer per-message actions and keyboard navigation.
- Select messages from their avatars, use row shortcuts and pins, and undo mail actions from the toast or keyboard.
- Manage folders with pinning, muting, subscriptions, icons, counters, standard roles, nesting, import and export.
- Manage tags in Settings, including colours and nested tags; optionally show them as a sidebar tree.
- Drag messages onto folders or tags, and drag folders to reorder or nest them.
- Copy messages between accounts, with progress and cancellation; All inboxes actions use the owning account.
- Filter Move and Copy destinations by folder name, with or without accents.
- Shared mailboxes appear in the sidebar, with errors shown per account.
- Search across Mail, Contacts, Calendar and Files with Ctrl+K, and see search matches highlighted in mail.
- Ctrl+K opens the command palette, ? opens the shortcuts sheet, and Ctrl+Shift+G forwards mail.
- Open message source, forward or export as EML, save to Files, create sender rules, block senders, or add them to Contacts.
- Report phishing with Undo; reported messages keep links disabled.
- Use context menus for links, addresses, pictures, selections and individual conversation messages.
- Preview exactly what Copy code will copy, including hidden characters and lookalikes, before confirming.
- See contact photos and optional verified logos, Gravatar photos, website icons, external sender labels and spam-score badges.
- Open winmail.dat attachments, copy verification codes from message rows, and expand folded quoted history.
- Choose WebView2 or plain text for mail; the former light renderer has been removed.
- Trash and Spam retention can delete old mail after you enable it for each account.
- Mailto links open a draft in the running app or start mdmail.
- Ctrl+Z in a text field never undoes mail actions; Undo Send retries in the correct account.
- Printing has been removed.

### Composer

- Compose replies beneath the message or expand them into the full composer; park drafts and return to them later.
- Opt in to a rich editor with formatting, links, headings, lists and quotes; formatted mail includes a plain-text alternative.
- Reopen formatted drafts with their formatting, inline images and attachments preserved.
- Recover locally saved drafts after a crash or sign-in interruption, including drafts from removed accounts.
- Use spelling suggestions, proofreading navigation and personal dictionaries.
- Set message priority and classification, and schedule sending for a custom date and time.
- Accept locally learned greeting and sign-off suggestions with Tab.
- Use a sub-address from the From menu, with recent tags and recipient-domain suggestions.
- Email templates, including template editing, placeholder fill and Save as template, have been removed.
- Drop Explorer files onto Mail to attach them or start a draft.
- Reply all excludes your own and configured other addresses; replies to your sent mail address the original recipients.
- Sending after an unconfirmed send asks before creating another copy, and interrupted sends and saves can be recovered or retried.

### AI assistant

- Open the docked assistant from the sidebar or reader, or with Ctrl+Shift+Y; resize it and keep your conversation while reading.
- Stream formatted answers and tool activity, select and copy responses, and review drafts in the composer.
- Ask the assistant to work with mail, contacts and calendars, filters, out-of-office replies and display preferences.
- Run Claude Code through the local bridge and manage account-specific assistant memory in Settings.
- Configure AI services, models and instructions in Settings, or open quick service and effort controls from the assistant.
- Use composer writing help to draft, rewrite or translate selected text, with Undo and signature protection.
- Review sensitive actions before approval, including sending, deleting, folder changes, filters and saved memory.
- Raw JMAP is read-only; named tools request approval for moves, reassignments and deletions, and opening mail from chat leaves read receipts to you.
- Assistant links use mail's phishing checks and ask before opening unverifiable destinations; configured AI keys are redacted and protected from sends.
- Screen readers can navigate the transcript and review approvals; focused prompts and selections are preserved while streaming.

### Calendar

- Use Day, Week, Month, Agenda and Tasks views to create, edit, move and delete events and recurring series.
- Edit tasks, due times, priorities, lists, repeats, steps and notes; turn Tasks off in Calendar settings.
- Answer invitations with a note, remove cancelled meetings, and apply counter proposals.
- Import selected events from an ICS file or URL, review up to 20,000 events, and retry failed or uncertain imports.
- Subscribe to web calendars, refresh or edit subscriptions, and unsubscribe from their menus.
- Edit custom recurrence rules, split supported series from an occurrence, and recover interrupted splits.
- Resize events by dragging their edges and use event menus to duplicate, move, colour or delete them.
- Calendar display settings control visible hours, working days, colours, scrolling, hover previews and week numbers.
- Reminders work across signed-in accounts; drag Explorer files into Calendar.
- Suggest times and guest Free/Busy labels have been removed.

### Contacts

- Contact details link to related people, mail and upcoming events, with a chooser for duplicate names and creation of missing contacts.
- Import and export contacts, including structured addresses and relationships in vCards.
- Drag Explorer files onto Contacts, and keep unsaved edits when changing accounts or reconnecting.

### Settings/accounts

- Settings are reorganized into 15 pages with working controls and search.
- Discover a JMAP server from an email address, or sign in to Stalwart with a username and explicit server.
- Account storage now uses separate login IDs: sign in again; previous account files remain in a dated local backup.
- Manage saved accounts, including removing a broken login without connecting to its server.
- Add, edit and remove sending addresses, choose a primary identity, and configure Reply-to, Bcc and signatures.
- Identity Bcc is an extra send recipient, omitted from drafts and the Sent Bcc line and never added twice.
- Configure formatted HTML signatures and identify other addresses to exclude from replies.
- On supported Stalwart servers, manage passwords, two-step sign-in, app passwords, API keys, encryption at rest and masked addresses.
- Create, edit, reorder and preview mail rules; configure out-of-office replies, forwarding and reply templates.
- Sync supported settings through your account, with device and security preferences kept local.
- Sync excludes sign-ins, trusted senders, remote content, read receipts, warnings, desktop and assistant settings, and window state; it is limited to 20 KB and resets synced settings at last sign-out.
- Choose themes, accent colour, corners, menu shadows, text size, density, date and time formats, and notification tones.
- Five notification tones map to Windows sounds; there is no preview, and the selected tone plays on the next notification.
- Use the notification centre for mail, reminders and notices, with Do not disturb, history and mark-read controls.
- Configure mail reading, reply, folder, calendar and file preferences, desktop notifications and mailto registration.
- Refresh cached data from About to reload server data and clear cached pictures and message bodies.
- Use the Stalwart admin dashboard with a key scoped to server and account; keys saved by earlier versions must be re-entered.
- Plugins, app lock, and controls for sharing mail folders, calendars and address books have been removed.

### Updates/packaging

- Barbican is now mdmail, with a new name, icon, colours, executable and installation paths.
- Installing over Barbican replaces its executable; re-enable start at login and mailto registration in Settings.
- Local Barbican settings, including device preferences, sign-ins and data are not automatically moved to mdmail; server-synced settings remain available.
- On the default profile, keyless updates use GitHub's `hub.txt` for stable releases, checking at startup and every four hours when enabled.
- Settings > About can install a verified update now or at the next start; installation waits if mdmail Setup is already running.

### Fixes

- Drafts, attachments, inline images, sender identities and formatting survive saves, Undo, recovery and account changes more reliably.
- Mail Undo and permanent deletion respect later changes, original folders, account ownership and server confirmations.
- Contact and calendar edits protect concurrent changes, and interrupted recurring-event splits can be reviewed and recovered.
- Settings, account switches and sign-out preserve unsaved work and avoid applying changes to the wrong account.
- Reader, composer and assistant links, selections, focus and keyboard shortcuts work more reliably, including with screen readers and IMEs.
- Narrow windows use a full-width reader and accessible overflow menus; layouts and pending assistant approvals survive resizing.
- Views, menus and theme changes animate more smoothly and respect reduced-motion settings; loading and cached views are faster.
- One-line text fields support selection, editing menus and Undo/Redo; icon buttons show accessible tooltips.
- Files supports list and grid views, thumbnails, search, sorting, previews, ZIP downloads, multi-select actions, upload conflict choices and Undo.
- Files previews follow mail link protections, show download progress and can be navigated with the keyboard.
- Files previews PDFs in-app with WebView2; image, PDF and EML previews are limited to 50 MiB, text to 20 MiB and HTML to 5 MiB, with 256 KiB shown for text.
- Files offers Show hidden files; Get public link has been removed.
- Saved EML names include date, sender, recipient and subject and follow Downloads filename rules; After export can archive or delete the message.
- Mail, Calendar, Contacts and Files refresh changes from the server and preserve data when connections or saves fail.

## 0.2.1 — 2026-11-24

- Updates through Hub or the installer now close a Barbican that is running in the tray (it saves an open draft first) instead of stopping with "Setup could not close Barbican". The update to this version still needs Barbican to be quit by hand once (tray icon, Quit), because the older version does not listen for the signal.

## 0.2.0 — 2026-11-24

- Plugins: API v2 decisions recorded in PLUGINS.md (for plugin authors, nothing changes in the app yet): web access to a private, loopback or LAN host needs that exact host named in the manifest and the user's separate consent (https only, never a wildcard); API 1 plugins keep loading until 1.0; a slow pre-send check shows a pending state and can be cancelled without skipping it; Barbican's own host calls, `crypto:full` and the package layout are kept, phone-layout hooks and WebAuthn stay out.
- Settings > Message list > Deleting & archiving has "Trash retention (days)" and "Junk retention (days)" (0 or empty hides the note, at most 3650). They set the line shown under the title of Trash and Junk, which updates at once when you change a value; your server's retention policy still decides what is really deleted.
- Mail: a winmail.dat's own message text now shows in the reader when the message has no real HTML body (Outlook's empty Word boilerplate counts as none): the HTML goes through the same sanitiser and remote-content rules as any message, plain text is shown as text, and a message that has a real body keeps it.
- Mail: "Import .mbox files as subfolders..." in the folder menu imports each picked .mbox / .mbx into its own subfolder of that folder, named from the file (without the extension, "Imported" when empty), reusing a subfolder of that name if there is one and making it otherwise. An .eml file goes into the folder itself. Messages already in a folder are still skipped and every import keeps the `$imported` keyword.
- Mail: "Export all mail as .mbox files..." and "Export all mail as .eml files..." in the folder menu write every folder of the account into a new "Mail export <date>" folder you choose the place for: one `<folder>.mbox` per folder with messages (or one subfolder of .eml files per folder, empty folders kept), nested as the folders are, names made safe for the file system, twins numbered "(2)". Progress counts over the whole account, "Cancel export" stops it and removes the new folder.
- Reader safety: "Report phishing..." is now also in the message list's right-click menu (next to "Report spam") and in the selection bar, for one or several selected messages. It asks once, naming the address from Settings, then sends one report per message and moves each to Junk (read, with `$junk` and `$phishing`). The toast has an Undo that moves the messages back to the folder they were in and clears the junk and phishing marks (the reports already sent are not recalled). A message in a shared account is not reported, and the app now says so instead of doing nothing; sent, draft and already reported messages are left out and counted.
- Mail: drag messages onto a folder of another signed-in account to move them there. While you drag, the other connected accounts' folders appear under the folder list; each message is copied first and removed from the source only once the copy exists (never by the server's "destroy original on success"), the toast says "Moved to ..." or "N emails moved to ...", or the first error, and the folder counts of both accounts are refreshed.
- Copy to another account: the menu lists only accounts that are connected, loads each account's folders once at a time and says "Could not load folders" (instead of "Loading folders..." forever) when that fails, forgets an account's folders when its folder list changes, and refreshes the destination account's folders and counts after a copy.
- Attachments: renaming an attachment in the composer refuses text direction characters (including the Arabic letter mark), saved names drop them too, CONIN$, CONOUT$ and COM or LPT followed by a superscript 1, 2 or 3 count as Windows device names, and a saved name is cut to 255 bytes (not characters) keeping its extension; an absurdly long extension is cut as well.
- Calendar invitations: a counter proposal for one occurrence of a recurring meeting (another time, place, title or description) can now be applied from the banner, which lists its changes. It gives that occurrence its own entry in the series (or changes the one it has) and leaves the other occurrences and the series itself alone; attendees hear of it, and those who had answered are asked to answer again when the time moves. Times in another zone or UTC are read as the same moment in the meeting's zone. A proposal for an occurrence the series excludes or does not have is not offered. The banner now also shows when a proposal removes the place or the meeting link ("Location: X → (none)"), and a proposal for a whole meeting given without a time zone, or in UTC, is read in the meeting's own zone instead of making the meeting floating.
- Trusted senders are kept in your server's "Trusted Senders" address book, the same book Bulwark uses, so both apps share the list (Settings > Privacy > "Sync with address book", on by default). "Trust sender" adds a card with the sender's address; removing a line in Settings > Privacy > Trusted senders (then "Save changes") removes it again. Addresses already on this computer's list are filed into the book the first time and then leave this computer's list; one that cannot be filed stays on it. The book is read in the background at sign-in and when the server says contacts changed, and a sender counts as trusted when this computer's list or the book holds it. With the setting off, or on an account that cannot keep address books, the list stays on this computer only and Barbican does not touch the server; turning it off keeps the book's senders trusted here. Barbican creates the book only when it has something to put in it, never merges or deletes duplicate books, and removes only a card it could have written itself (a card filed elsewhere, or with other addresses or data, is only unfiled or loses that one address). Signing out leaves the book on the server. This computer's list is filed into a book only when exactly one account is remembered here; when you turn the setting off, each address copied from a book is remembered as belonging to that account and is never filed into another account's book. "Save changes" compares your edit with the list as it was shown, so an address that joined meanwhile is never removed, and an edit made for another account or before a sign-out is dropped; removals wait until the book has been read. A card that cannot be filed is not retried on every update. An old Bulwark settings file with the setting off that did not record it as chosen turns it on when imported.
- Reader safety: "Report phishing" in the message's More menu sends the message to the address set under Settings, Privacy & security (forwarded as an attachment or as an abuse report), moves it to Junk and marks it `$phishing`. A message marked `$phishing` shows a warning and has its links turned off. The verified brand badge (BIMI mark certificate) appears next to the sender when the sender's DMARC policy is enforced and a valid certificate backs the logo. Authentication results are trusted only when your own server wrote them: a forged Authentication-Results header from the sender no longer opens one-click unsubscribe, the invitation trust checks or the brand logo.
- Mail: a folder can be exported (right-click the folder, "Export folder as .mbox..." or "Export folder as .eml files..."). The mbox keeps read, answered, flagged and draft state and keywords in the headers the import reads back, and quotes "From " lines (mboxrd); the .eml export writes numbered files with safe names (no path separators, no Windows device names, at most 60 characters of subject) into a new folder. One message is held in memory at a time, the toast shows progress, "Cancel export" in the folder menu stops it and removes the partial file, and a message that cannot be downloaded is counted and skipped.
- Mail: a winmail.dat (application/ms-tnef) attachment up to 5 MiB is decoded and the files inside are listed as normal attachments (open, save, download all); the winmail.dat itself is hidden once it yielded files. The decoder checks every length and count, so a damaged or hostile file gives what could be read, never a crash.
- Plugins (for plugin authors, nothing changes in the app yet): PLUGINS.md describes the planned plugin API v2, with native plugins that exchange JSON messages with Barbican, a manifest with permissions and allowed web addresses, a consent dialog, per-account storage, and plugin panels described as data that Barbican draws itself. Each of Bulwark's 218 hooks, 58 panels and 186 host calls is marked as taken over, changed or left out (spec/plugins), so a Bulwark plugin can be ported by hand.
- Copy to another account: with more than one account signed in, "Copy to account" in the message menu and in the reader's menu lists the other accounts and their folders. Within one login the server copies the message (Email/copy, keywords kept); between two logins the raw message is downloaded and imported into the other account (keywords and arrival time kept). Each message is copied on its own, a failure is reported with the first reason while the others still go through, and nothing is ever removed from the source.
- Rename an attachment: right-click a chip in the composer (Rename / Remove) or an attachment in the reader (Rename...). Only the part before the extension is edited, so the file keeps its type; the new name goes out with the message, or names the saved copy. Saved files get safe names (no slashes or control characters, no direction overrides, no Windows device names, at most 255 characters).
- Trash and Junk show a quiet line under the title, "Messages here are deleted N days after they were moved here", when the server's retention is known. Barbican has no admin policy file, so you enter the days in Settings > Message list (0 shows nothing).
- Reader safety: remote content is now decided per sender, with Bulwark's settings (`externalContentPolicy` ask / block / allow and `trustedSenders`, the same keys, so a settings export moves between the apps). Settings > Privacy has "Remote content" (Ask first, Always block, Always load) and a "Trusted senders" list (one address per line). The banner for blocked images offers "Load images" (only under Ask) and "Trust sender" (not for a sender whose authentication failed); a trusted sender's images always load, also under Always block. Your old "Load remote images" choice is kept until you pick one. Trust is per address, as in Bulwark. Signing out the last account removes the trusted senders from this computer; your other preferences stay.
- Messages from outside your own domains (the domains of your identities, subdomains included) show an "External" label in the reader; a From address with no domain counts as outside. Settings > Privacy > "Label external senders" turns it off. Settings > Privacy > "Confirm before sending outside" (off by default) asks before sending to anyone outside your domains and lists them, in the same warning as the empty-subject and plugin checks (a scheduled send says "Choose Schedule send again...").
- Upgrading from 0.1.0 with SSO no longer asks you to sign in again on a later start; a failed automatic sign-in now says why and retries network errors. A restored sign-in never writes back an older token than the one it just used, a 0.1.0 entry and the new one for the same login become one account, and a token the server rotates while the saved sign-in is restored is stored at once. When the saved sign-in is turned down, the message names the account (or the server) and says that the saved entry stays until you sign in; when the server cannot be reached, Barbican keeps "Signing in…" and tries again (after 2, 5, 15 and 30 seconds), then shows the form with the reason and a "Try again" button. Each retry starts from the sign-in token the store holds then, so a refresh that worked and was followed by a network error no longer leaves the retry with a token the server already replaced. "Try again" does not bring back a sign-in that was signed out in another window. A saved sign-in that cannot be read says so instead of showing an unexplained form.
- Filter rules: "Reject with message" is offered only when the server lists the reject Sieve extension. A rule that already rejects still shows its action, with a note, and is saved as it was.
- Calendar: the all-day strip above the day and week grid is capped at three rows, as in Bulwark. A day with more all-day items shows two and a "+N more" row; that row, or the "+N" button beside "All day", expands the strip to every row, and the button then collapses it again. The strip is 28 px tall at least and 24 px per row (Bulwark's numbers).
- Long messages open whole: when the server cuts a long message body, Barbican fetches it again at once with a larger limit (8 MB instead of 2 MB), as Bulwark does, and the notice only appears when that failed or the message is longer still. "Load full message" in the notice fetches again; before, it asked for no limit, which the JMAP standard does not allow, and it did not update the copy kept for reopening the message. The text is shown through the same safe reader (sanitised HTML, remote images off unless you allowed them). A message longer than 8 MB says so and points to View source and Save .eml.
- Settings > Account shows your storage: "Storage usage" with how much is used of the limit, the percentage and a bar (the soft limit counts as the limit when the server sets one, as in Bulwark). When the server reports several quotas (message counts, other data), each gets its own line. The quota is also found when the server names its type Email.
- Reminders: an event's own reminder set far ahead (for example "2 weeks before" on an event a month away, or a reminder at a fixed date and time) now fires. Before, only events starting within about 8 days (or as far as the calendar's default reminder reaches) were watched, so such a reminder was missed. Barbican now also looks at later events that carry an early reminder, once at start, every half hour and when a calendar changes, without reading the whole calendar every few minutes. A shared calendar that cannot be read no longer hides your own far reminders or makes Barbican scan again every few minutes. Reminders that were already shown or listed as missed stay acknowledged.
- Re-opening a saved draft that holds inline pictures now ties every picture to its own part by Content-ID, as Bulwark does, instead of by position: before, a draft whose pictures were stored in another order than they appear in the text could show them swapped, and a picture pasted as plain data could be given another picture's identity. Sending the draft again keeps each picture's cid and attachment, and real attachments stay attachments. A reply or forward draft keeps the pictures of its quoted original when it is saved or sent again, instead of dropping them and leaving broken images.
- Importing a .ics file asks what to do with the reminders that are in it: when some events carry their own reminders, the import dialog shows "Keep the reminders from the file", switched on (as in Bulwark, which always keeps them), and switching it off imports those events without reminders (also for single occurrences of a series). Files without reminders show no question.
- Calendar subscriptions (webcal://) no longer fetch from this computer or your own network: addresses like localhost, 127.0.0.1, 192.168.x.x, 10.x.x.x, 172.16-31.x.x, 169.254.x.x (including the cloud metadata address), fe80::/fc00::/::1 and 0.0.0.0, written in any form (2130706433, 0x7f000001, 0177.0.0.1, 127.1, IPv6 with an IPv4 address inside), and names such as localhost, *.local or *.internal, are refused with a message. A name is looked up once, every address it gives must be public, and the connection goes to those very addresses; every redirect (at most 5) is checked the same way, and a login in the address is only sent to the address it was typed for. A system proxy is not used for feeds. An unencrypted http:// address is still accepted, with a warning under the address field and in the message after subscribing.
- Calendar invitations: a counter proposal an attendee sends for an event you organise now shows what it changes (time, place, title, description) in the invitation banner, and "Apply proposed changes" updates the event and sends the update to the attendees, asking those who had answered to answer again when the time moves (as Bulwark does). It is offered only for a proposal from one of the event's participants. There is no button to decline a proposal, as in Bulwark: the server has no way to send a decline, so ignoring the message declines it. A proposal for a single occurrence of a recurring meeting is not applied yet (the banner lists no changes); only a proposal for the whole event or for an occurrence stored on its own is.
- Calendar invitations: a cancellation of an event is now offered as "Remove from calendar" in the banner when the message is verified as the organiser's and the stored event is theirs (a whole series is deleted, one cancelled occurrence is excluded from its series); one older than your copy, or from someone other than the organiser, says so and removes nothing. If the event is deleted elsewhere after you opened the message, the Remove button goes away.
- Contacts: saving a contact no longer loses the other units of its organisation. Editing the Department field changes only the first unit of the first organisation; its other units, the other organisations and properties Barbican does not show are kept, and emptying the field removes only that first unit.
- Contacts: a birthday on 29 February now counts down to 1 March in years that have no 29 February (it used to point at a date in the past), and a date typed in the contact form must be a real calendar day (31 April and 29 February 2023 are refused; 29 February without a year is fine).
- Contacts: importing a vCard file from someone else is bounded. A file over 16 million characters is refused (a file above 64 MB is not even read; a smaller one is read, then refused), at most 10 000 contacts are read per import, a line over 1 million characters is skipped, a card keeps at most 5 000 property lines, 500 entries of each kind, 500 units in an organisation and 500 types on a line (a line repeating TYPE or WORK a hundred thousand times no longer freezes the import), a card begun inside another card starts the card over, and a photo above 8 MiB or whose text is not base64 is left out while its contact is kept. The import summary says what was left out.
- Contacts: a picked or stored picture above 8 MiB, or above 40 million pixels by the size in its header, is refused before it is decoded, so a small file that claims a giant picture cannot make Barbican use gigabytes of memory.
- Contacts: an exported vCard can no longer carry a line break inside a value (addresses, numbers and links were written as they were), so a contact cannot forge extra properties or end its own card in an export. Media types in exports are checked, and the file name offered for one exported contact never ends in a dot, is never a Windows device name and is at most 80 characters.

## 0.1.1 — 2026-11-24

- The window reopens where you left it: its size, position and whether it was maximised are remembered on this computer (not synced with your settings). When the monitor it was on is gone or the screen changed so the window would be off screen, Barbican opens at the default size and place instead.
- Sign-in safety: redirects from the server are followed by hand, to the same address only and never from https to http, at most 5 hops (session discovery, API calls, downloads, uploads, push, the admin key and the AI key). A server that redirects elsewhere is refused with the address named instead of ending in "wrong password". A sign-in the server turns down is tried once: no reconnect loop, no refresh loop, and you are told once. Two Barbican windows on one profile no longer lose a rotated sign-in token, and closing one no longer writes its older copy over a newer one.
- Credentials: secrets are kept per profile (`BARBICAN_PROFILE`; the default profile is yours), in the Windows Credential Manager with local-machine persistence (not roaming). Your 0.1.0 sign-in moves over by itself the first time 0.1.1 starts; going back to 0.1.0 afterwards asks you to sign in again. Test and automation runs (`BARBICAN_AUTOMATION=1`) never use your profile: without a profile they get `auto-<port>`, with their own folder and sign-in.
- Clicking a new-mail notification now shows the folder the message is in, not only the message: the folder is selected in the list on the left (and unfolded when it sits inside a collapsed folder), its messages are listed and the message is highlighted. Before, the folder that was open before stayed selected, so the message and the folder disagreed. A message that was filed to another folder since the notification is found where it is now, a deleted one only says it is gone, a search or tag is cleared so the message is in the list, and the "All inboxes" view gives way to the message's own folder (as Bulwark does). Notifications for several new messages select the Inbox of the account that got them the same way. A notification of another signed-in account switches to that account first (as Bulwark does) and then opens the message in its folder (or the Inbox); accounts are matched by the login you signed in with, also when the server's own name for the account differs from it. If you open another folder or message while the message is being looked up on the server, you stay where you are. A search that already lists the message is kept. The Archive, Mark as read and Delete buttons on a notification of another account now say that it belongs to another account instead of doing nothing.
- Fixed: switching on Gravatar photos (or sender favicons) crashed Barbican at once, and then on every start. If a start does crash, the next one runs with sender pictures off and says so.
- Signing out removes the account's data from this computer: its caches, trusted senders, the mail view's cookies and storage, plugin data and the saved sign-in. Files that are still in use are removed at the next start.
- Signing out is per profile: a profile keeps its own mail view data, files opened from mail and print file (`%TEMP%\Barbican-<profile>`, the default profile keeps `%TEMP%\Barbican`), so signing out in one profile never deletes another profile's data. The login form no longer keeps the password or 2FA code after signing in or out, and a sign-out says so when the saved sign-in could not be removed from the Credential Manager. A start that crashed is only noticed when the first list did not get drawn (not after a fixed 8 seconds), and a second Barbican window is no longer put into safe mode by the first one starting, nor does closing it clear the first one's check. Only the default profile checks for and installs updates.

## 0.1.0 — 2026-11-23

- First installable build: a per-user Windows installer (Inno Setup, Barbican-Setup-<version>.exe), next to the portable zip, with a Start menu shortcut, an optional desktop shortcut and upgrade in place. It needs no administrator rights, and it never ends a running Barbican (including one only in the tray): it asks it to close, waits up to 30 seconds, and when it is still there it asks you to close Barbican first instead of installing, so an open draft is not lost. Uninstalling also removes the registry entries the app wrote for itself (start at login, the mailto: registration).
- barbican.exe carries a Windows version resource and the application icon, so Explorer and Hub show the right version.
- Updates: added in-app update support for Inno installs, checking the package's SHA-256 before offering to install it. The real release and install were still pending.
- Mail, calendar and contacts in the Bento × Nordic design, with a native rich-text composer (spelling, tables, images), a unified inbox, schedule send, invitations, filters and Sieve extras, a command palette and search, drag and drop, and .eml/.mbox import.
- Settings include an accessibility page; the app can start in the tray, close to the tray and show an unread badge.

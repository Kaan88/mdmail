# mdmail

A fast desktop client for mail, calendar, contacts, tasks and files on your own
[Stalwart](https://stalw.art) server. Written in Rust with its own UI toolkit, it runs on
Windows, macOS and Linux.

## What's in it

- **Mail:** a unified inbox and combined views across accounts, conversations, search with
  saved searches, filters (Sieve), scheduled send, templates, tags and favourites, spam and
  phishing warnings, and remote content that stays off until you allow it.
- **Attachments:** PDFs, pictures, text, code, CSV tables, contacts and calendar files open in
  mdmail's own preview.
- **Writing:** a formatted or plain-text composer, in the main window or one of its own. Cells
  copied from a spreadsheet paste as a table.
- **Calendar and tasks:** day, week, month and agenda views, invitations you can answer from the
  event, reminders, recurring events, and a tasks workspace.
- **Contacts:** address books, categories, merging duplicates, and vCard import and export that
  keep every field.
- **Files:** your Stalwart file storage, with previews.
- **AI assistant:** optional, and works with the AI service you choose (see below).
- **Settings:** your Stalwart account, passwords and app passwords, out of office, and more, in
  one place.

## AI assistant

The assistant can look things up and make changes for you, in the same accounts you're signed in to:

- find, read, organise and write mail;
- add events, invite guests and answer invitations;
- manage tasks, contacts, Files, filters and calendars.

You decide how much it may do. **Ask first**, the default, shows a card for every change, and
nothing happens until you approve it. **Automatic** runs everyday changes by itself, but still asks
before it emails anyone, or deletes mail, events, contacts or files. **Off** means it only answers.

[docs/AI-AGENT.md](docs/AI-AGENT.md) lists everything it can do, what always asks first, and what
it can't do.

## Draw mail with Servo

mdmail can draw your messages with [Servo](https://servo.org), the independent, memory-safe web
engine written in Rust. It's built in on Windows, macOS and Linux, with nothing extra to install.

Turn it on in **Settings > Reading > Message engine > Servo (experimental)** and restart mdmail.
If you don't see it, switch on **Show advanced settings** first.

- **Quicker first message.** In our tests on Windows the first HTML message showed in about
  0.26 s, against 0.56 s with the system engine.
- **Half the memory in use.** Reading a long conversation took about 350 MB of RAM with Servo,
  against about 780 MB with the system engine. Servo runs inside mdmail rather than in a
  dozen helper processes.
- **The same safety.** Remote images and other outside content stay blocked until you allow
  them, scripts in mail never run, and risky links are flagged.
- **Nothing to lose.** If Servo can't start or stops, mdmail switches back to the system engine
  by itself and tells you.

Servo is still new, so the odd message may look a little different. The system engine (Microsoft
Edge WebView2 on Windows) stays the default, and on Windows mdmail uses it automatically while a
screen reader is running. The measurements are from mdmail 0.16 on our own Windows desktop: the
median of three runs on the same demo mailbox.

## Install

On Windows, install and update mdmail with [Hub](https://github.com/Kaan88/mdhub), or download
the installer from [Releases](https://github.com/Kaan88/mdmail/releases). The same page has the
macOS app (Apple silicon) and, for Linux x86-64, an AppImage and a `.deb`. The macOS app and the
AppImage update themselves; install a newer `.deb` by hand.

## Build

```
cargo build --release
```

To build with Servo, add `--features servo-reader` and build the engine library in
`engines/servo`; see [docs/SERVO-READER-PLAN.md](docs/SERVO-READER-PLAN.md).

## More

- [CHANGELOG.md](CHANGELOG.md): what changed in each release.
- [docs/AI-AGENT.md](docs/AI-AGENT.md): what the AI assistant can and can't do.
- [ROADMAP.md](ROADMAP.md) and [GAPS.md](GAPS.md): what's planned and what's still missing.

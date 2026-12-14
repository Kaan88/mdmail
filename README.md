# mdmail

A fast desktop client for mail, calendar, contacts, tasks and files on your own
[Stalwart](https://stalw.art) server. Written in Rust with its own UI toolkit, it runs on
Windows, macOS and Linux.

## Now with Servo

**mdmail 0.16 can draw your messages with [Servo](https://servo.org)**, the independent,
memory-safe web engine written in Rust. It's built in: no Edge, no extra install.

Turn it on in **Settings > Reading > Message engine > Servo (experimental)** and restart mdmail.

- **Quicker first message.** In our tests the first HTML message showed in about 0.26 s,
  against 0.56 s with the system engine.
- **Half the memory in use.** Reading a long conversation took about 350 MB of RAM with Servo,
  against about 780 MB with the system engine. Servo runs inside mdmail rather than in a
  dozen helper processes.
- **The same safety.** Remote images and other outside content stay blocked until you allow
  them, scripts in mail never run, and risky links are flagged.
- **Nothing to lose.** If Servo can't start or stops, mdmail switches back to the system engine
  by itself and tells you.

Servo is Windows-only for now and new, so the odd message may look a little different. The
system engine (Microsoft Edge WebView2) stays the default, and mdmail uses it automatically while
a screen reader is running. Measurements are from our own desktop check: the median of three
runs on the same demo mailbox.

## What's in it

- **Mail:** a unified inbox and combined views across accounts, conversations, search with
  saved searches, filters (Sieve), scheduled send, templates, tags and favourites, spam and
  phishing warnings, and remote content that stays off until you allow it.
- **Calendar and tasks:** day, week, month and agenda views, invitations you can answer from the
  event, reminders, recurring events, and a tasks workspace.
- **Contacts:** address books, categories, merging duplicates, and vCard import and export that
  keep every field.
- **Files:** your Stalwart file storage, with previews.
- **Assistant:** an optional AI panel that works with the AI service you choose.
- **Settings:** your Stalwart account, passwords and app passwords, out of office, and more, in
  one place.

## Install

On Windows, install and update mdmail with [Hub](https://github.com/Kaan88/mdhub), or download
the installer from [Releases](https://github.com/Kaan88/mdmail/releases). The macOS and Linux
builds are on the same page and update themselves.

## Build

```
cargo build --release
```

To build with Servo (Windows), add `--features servo-reader` and build the engine library in
`engines/servo`; see [docs/SERVO-READER-PLAN.md](docs/SERVO-READER-PLAN.md).

## More

- [CHANGELOG.md](CHANGELOG.md): what changed in each release.
- [ROADMAP.md](ROADMAP.md) and [GAPS.md](GAPS.md): what's planned and what's still missing.

# mdmail: a desktop email client for Stalwart

mdmail is a fast, native desktop client for your own [Stalwart](https://stalw.art) mail server.
Mail, calendar, contacts, tasks and files are in one app for **Windows, macOS and Linux**. It talks
to Stalwart over JMAP and is written in Rust with its own UI toolkit, so it isn't a web page in a
window. It can even draw your messages with **[Servo](#your-mail-drawn-by-servo)**, the web engine
written in Rust, which showed the first message twice as fast in our Windows tests.

[**Download the latest release**](https://github.com/Kaan88/mdmail/releases/latest) ·
[What's new](CHANGELOG.md) · [What the AI assistant can do](docs/AI-AGENT.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/mail-dark.png">
  <img src="docs/screenshots/mail-light.png" alt="mdmail showing a Stalwart inbox: folders and tags, the message list, and an open conversation">
</picture>

## Your mail, drawn by Servo

mdmail has [Servo](https://servo.org) built in: the independent, memory-safe web engine written in
Rust. Your messages can be drawn without Edge, Chromium or WebKit, on Windows, macOS and Linux, with
nothing extra to install.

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

## Why a client just for Stalwart

Most mail apps use IMAP for mail, with CalDAV and CardDAV as separate connections for calendars and
contacts. mdmail signs in once and uses what Stalwart itself offers:

- **One sign-in for everything:** mail, calendars, address books, tasks and Stalwart's file storage.
- **Changes show up right away:** the server tells mdmail about new mail, so it doesn't have to keep
  asking.
- **Your Stalwart account settings:** password, app passwords, two-step sign-in, encryption at rest,
  masked addresses, filters and out of office, without opening the web interface.
- **Several accounts:** a unified inbox across all your Stalwart logins.

## What's in it

- **Mail:** a unified inbox and combined views across accounts, conversations, search with
  saved searches, filters (Sieve), scheduled send, templates, tags and favourites, spam and
  phishing warnings, and remote content that stays off until you allow it.
- **Attachments:** PDFs, pictures, text, code, CSV tables, contacts and calendar files open in
  mdmail's own preview.
- **Writing:** a formatted or plain-text composer, in the main window or, on Windows, one of its own. Cells
  copied from a spreadsheet paste as a table, and text from Word and web pages keeps its
  formatting.
- **Calendar and tasks:** day, week, month and agenda views, invitations you can answer from the
  event, reminders, recurring events, and a tasks workspace.
- **Contacts:** address books, categories, merging duplicates, and vCard import and export that
  keep every field.
- **Files:** your Stalwart file storage, with previews.
- **AI assistant:** optional, and works with the AI service you choose (see below).
- **Settings:** your Stalwart account, passwords and app passwords, out of office, and more, in
  one place.

| Calendar | Contacts |
| --- | --- |
| ![mdmail's calendar in week view, with several Stalwart calendars](docs/screenshots/calendar.png) | ![mdmail's contacts, with a contact's details open](docs/screenshots/contacts.png) |
| **Files** | **AI assistant** |
| ![mdmail showing files stored on a Stalwart server](docs/screenshots/files.png) | ![mdmail's AI assistant asking before it sends an email](docs/screenshots/assistant.png) |

The screenshots show made-up demo data.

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

## Install

On Windows, download the installer from [Releases](https://github.com/Kaan88/mdmail/releases). The
same page has the macOS app (Apple silicon) and, for Linux x86-64, an AppImage and a `.deb`. mdmail
updates itself on Windows, on macOS and as an AppImage; install a newer `.deb` by hand.

The macOS app isn't notarized by Apple. If macOS blocks it the first time, allow it in **System
Settings > Privacy & Security > Open Anyway**.

Then add your account with your Stalwart server's address. You can sign in through your browser, with
your password (and an authenticator code if you use one), or with an app password.

## Questions

**Which Stalwart versions work?** Use Stalwart 1.0 or later. Templates and syncing settings between
your computers need it, and server-side mail rules need 1.2 or later.

**Does it work with Gmail, Outlook or other mail servers?** No. mdmail is made for Stalwart and
connects over JMAP, not IMAP. Other JMAP servers aren't tested.

**Is there a phone or web version?** No, mdmail is for desktop computers only.

**Is it made by Stalwart Labs?** No. mdmail is an independent project, not affiliated with them.

## Build

```
cargo build --release
```

To build with Servo, add `--features servo-reader` and build the engine library in
`engines/servo`. Without that feature the Message engine setting isn't shown. See [docs/SERVO-READER-PLAN.md](docs/SERVO-READER-PLAN.md).

## More

- [CHANGELOG.md](CHANGELOG.md): what changed in each release.
- [docs/AI-AGENT.md](docs/AI-AGENT.md): what the AI assistant can and can't do.
- [ROADMAP.md](ROADMAP.md) and [GAPS.md](GAPS.md): what's planned and what doesn't work yet.
- [CONTRIBUTING-DEV.md](CONTRIBUTING-DEV.md): developer notes and a list of all documents.

## License

[AGPL-3.0-only](LICENSE). Parts are derived from [Bulwark Webmail](https://github.com/bulwarkmail/webmail);
see [NOTICE.md](NOTICE.md).

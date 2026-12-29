# mdmail

A Rust mail, calendar, contacts and files client for one person using their own Stalwart accounts (called Barbican until
December 2026). It runs on Windows, macOS and Linux and updates itself on each; a `.deb` is updated by hand.

## Where things are written

- `ROADMAP.md`: what may be built, and what the owner decided. `GAPS.md`: open faults only. `docs/REVIEW-FINDINGS.md`: low findings.
- `CONTRIBUTING-DEV.md`: all other documents, environment variables, checks and safety rules.
- When something is done, delete it from `GAPS.md` or `ROADMAP.md` and add a line to `CHANGELOG.md`. Progress notes, plans of finished
  work and review pictures do not go into the repository.

## Releases: never break updates

Every release must carry `hub.txt`, with the same name and format, or installed Windows copies stop seeing updates
(`tools/write-hub-txt.ps1` writes it, `tools/verify-hub-txt.ps1` checks it). Keep the installer's `AppId`, its silent run and the
exe's version resource as they are. Why, and the steps of a release: `docs/RELEASING.md`.

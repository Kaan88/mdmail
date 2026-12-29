# mdmail

A Rust mail, calendar, contacts and files client for one person using their own Stalwart accounts (called Barbican until
December 2026). It runs on Windows, macOS and Linux and updates itself on each; a `.deb` is updated by hand.

## Where things are written

- `ROADMAP.md`: what may be built, and what the owner decided. `GAPS.md`: open faults only. `docs/REVIEW-FINDINGS.md`: low findings.
- `CONTRIBUTING-DEV.md`: all other documents, environment variables, checks and safety rules.
- When something is done, delete it from `GAPS.md` or `ROADMAP.md` and add a line to `CHANGELOG.md`. Progress notes, plans of finished
  work and review pictures do not go into the repository.

## Updates on Windows

mdmail's own updater on Windows reads `hub.txt` from the newest release (`src/updater/hub.rs`), in every version since 0.5.0. The file is
named after Hub, a launcher that is retired. Every release must keep carrying it, in the same format and under the same name, or
installed copies stop seeing updates. `tools/write-hub-txt.ps1` writes it and `tools/verify-hub-txt.ps1` checks it. Keep the installer's
`AppId`, its silent run and the exe's version resource as they are.

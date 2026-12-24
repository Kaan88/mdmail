# mdmail

A Rust mail, calendar and contacts client for a person using their own Stalwart accounts (called
Barbican until v25). mdmail runs on Windows, macOS and Linux and updates itself on
each (a `.deb` is updated by hand). [ARCHIVE.md](docs/ARCHIVE.md) records the archived team features and how to
restore them. The plan is in `ROADMAP.md` (gaps in `GAPS.md`). `CSHARP-LESSONS.md` records lessons
from the previous C# port.

## Updates on Windows

mdmail's own updater on Windows reads `hub.txt` from the newest release (`src/updater/hub.rs`), in every
version since 0.5.0. The file is named after Hub, a launcher that is retired. Every release must keep
carrying it, in the same format and under the same name, or installed copies stop seeing updates.
`tools/write-hub-txt.ps1` writes it and `tools/verify-hub-txt.ps1` checks it. Keep the installer's
`AppId`, its silent run and the exe's version resource as they are.

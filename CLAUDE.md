# mdmail

A Rust mail, calendar and contacts client for a person using their own Stalwart accounts (called
Barbican until v25). mdmail runs on Windows, macOS and Linux; Hub is Windows-only, while the mac and
Linux builds update themselves. [ARCHIVE.md](docs/ARCHIVE.md) records the archived team features and how to
restore them. The plan is in `ROADMAP.md` (gaps in `GAPS.md`). `CSHARP-LESSONS.md` records lessons
from the previous C# port.

## Hub

This app is installed and updated by Hub (`Kaan88/mdhub`). What a release, the installer and the exe
must do for that is in https://github.com/Kaan88/mdhub/blob/main/docs/COMPLIANCE.md. Before changing
the release workflow, the installer, the exe's version resource or `tools/write-hub-txt.ps1`, read it.

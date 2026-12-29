# History

How mdmail got here, and where the old documents are. What changed in each release is in [CHANGELOG.md](../CHANGELOG.md).

- **Up to 0.2.1** it was called Barbican: a Rust copy of Bulwark webmail with a Slint interface. The name changed on 2026-12-01.
- **A C# port** (WinUI 3 and Uno) was started and dropped on 2026-11-23. Its code is in `Kaan88/barbican-csharp`.
- **2026-11-25:** the owner cut the features nobody used ([FEATURE-CUT.md](FEATURE-CUT.md)) and moved the interface from Slint to the
  toolkit `markdown-shared-rs`.
- **2026-12-04:** team and organisation features were archived ([ARCHIVE.md](ARCHIVE.md)). mdmail now serves one person.
- **0.14** brought sync between devices, **0.16** Servo as a second message engine.
- **2026-12-29:** Stalwart became the only compatibility target.

## Old documents

Removed from the tree on 2026-12-29, because they described finished work or code that is gone. All are in the tag `v0.23.0`:

```sh
git show v0.23.0:PLAN.md                               # read one file
git checkout v0.23.0 -- docs/reviews/settings-polish   # bring a folder back
```

| Path in `v0.23.0` | What it was |
|---|---|
| `PLAN.md` | the work log, version by version, to December 2026 |
| `PORT-PLAN-DROPPED.md`, `CSHARP-LESSONS.md`, `docs/from-csharp/` | the C# port: plan, lessons, and copies of its specs |
| `INTERACTIONS.md`, `PARITY-ROUND2.md`, `docs/JANK-AUDIT.md` | audits of the old Slint interface |
| `docs/UI-TOOLKIT-EVAL.md` | choosing the toolkit, and the steps U1 to U12 of the move |
| `docs/bulwark-1.22.2/` | comparison with Bulwark 1.22.2, and the plan that ordered the Settings pages |
| `docs/CLOUD-HANDOFF.md` | the brief for one batch of work in December 2026 |
| `docs/toolkit-suggestions-2026-12.md` | toolkit pieces to adopt; what is left is in [CRATES-PLAN.md](CRATES-PLAN.md) |
| `docs/mockups/v35-fontpass.md` | text sizes compared with the mockups in December 2026 |
| `docs/reviews/`, `review/` | review reports and about 1,900 pictures, 380 MB; open findings are in [GAPS.md](../GAPS.md) and [REVIEW-FINDINGS.md](REVIEW-FINDINGS.md) |

Comments, tests and `spec/parity.csv` still name old plans, such as "PLAN.md v28" or "GAPS P1-3"; those mean the files in this tag. `G-nnn`, `S-…`, `N-nnn`, `U-nnn` and `T-nnn` are rows of the parity table; "lane",
"U4" and the like are steps of these plans.

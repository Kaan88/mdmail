# Removing the Bulwark dependency

Plan for mdmail, the Android app (`kweb-mail-for-stalwart`) and the Thunderbird build
(`thunderbird-jmap`). Written 2026-12-29. Nothing here is built yet.

## Decided by the owner (2026-12-29)

- Bulwark stays only as a source of feature and security ideas.
- Only compatibility with Stalwart counts. Data shared with Bulwark is converted **once**.
- Code ported or copied from Bulwark is **rewritten**, not just relabelled.
- mdmail PR #188 (filters saved by Bulwark 1.26.3) is merged first: the conversion has to read them.
- Settings names inside `prefs.json` and the synced settings stay, although some follow Bulwark's. Changing them
  would lose users' settings.

After the conversion Bulwark can no longer edit these filters as rules, and does not see new or
changed templates. The filters keep running, because Stalwart runs the Sieve text whoever wrote it.

## What is shared today

| Data | mdmail | Android | Thunderbird | What happens |
| --- | --- | --- | --- | --- |
| Filter script (rules as JSON in a comment, then Sieve) | yes | yes | yes | New format 3, converted once |
| Templates in Inbox metadata, `org.bulwarkmail.template.*` | yes | no, kept on the phone | no | Copied once to our own keys |
| Synced settings, `org.barbican.settings.*` | yes | no | no | Already ours, no change |
| Label keywords, `$label:<id>` on messages | writes | reads; its filters write them | its filters write them | Stay: they are on existing mail |
| Deleted files, `.Trash/<ms>~<parent>/` | yes | no | no | Layout stays: such folders exist on servers |
| `bulwark-export` sender in imported mbox files | reads | no | no | Reading stays: old exports exist |

All three programs edit the **same active script**, so the filter format has to be the same in all
three. The rest concerns mdmail only.

## Filter format 3

### The script

```text
/* @metadata:begin
{"version":3,"format":"stalwart-filters","writer":"mdmail 0.23.0","mark":"5f0c9a1e","hash":"<sha-256>","requires":["fileinto"],"rules":[]}
@metadata:end */

require ["fileinto", "include"];

<text before the rules, untouched>
# --- filters 5f0c9a1e begin ---
<generated Sieve>
# --- filters 5f0c9a1e end ---
<text after the rules, untouched>
```

**The opening comment and `version` stay on purpose.** Installed versions know only 1 and 2. When they
see 3, mdmail 0.22.0 locks the script, Android calls it unreadable and Thunderbird offers it as text
only. None of them overwrites it by itself. Without the opening comment, mdmail 0.22.0 would take the
script for a foreign one and add its own rules to it.

| Key | Meaning |
| --- | --- |
| `version`, `format` | Must be `3` and `"stalwart-filters"`. Anything else is not ours: show it, never write it |
| `writer` | Program and version that saved it. For bug reports only, never decides anything |
| `mark` | 8 random hex digits, new at every save, not occurring anywhere else in the script |
| `hash` | SHA-256, lower-case hex, of the bytes between the two marker lines, line ends as LF |
| `requires` | Extensions the generated part needs, sorted. Others in the `require` line are the user's |
| `rules` | The rules, in order |
| `away` | Optional: `{"audience": …, "forward": …}` for the out-of-office reply |

Unknown keys, at any level, are kept as they were. A program that meets an unknown condition, comparator
or action keeps the script unchanged and says that a newer version is needed.

**Why a hash:** today each program proves that a block is its own by generating it again and comparing
byte for byte, so all of them must imitate one generator and its older versions. With the hash, a
program only checks that nobody edited the generated part. Each can write its Sieve in its own way.

### Reading

1. Turn CRLF into LF. The script must start with the opening comment.
2. Read the JSON up to the first `@metadata:end */`. (`*/` inside it is written `*\/`.)
3. Find the two lines with `mark`, each exactly once and in order. Compare the hash.
4. Hash matches: the rules can be edited. Text outside the lines is kept byte for byte.
5. Hash differs, or a line is missing: someone edited the rules by hand. Do not write. Offer
   "Edit as text" and "Go back to the rules in the list", which asks first and keeps a backup.

Nothing outside the metadata has to be parsed as Sieve, except the list of strings in the `require` line
(extensions not in `requires` are the user's and are written back).

### Rules

```json
{"id":"…","name":"Receipts","enabled":true,"match":"all","when":[…],"do":[…],
 "stop":true,"alsoSpam":false,"from":"2026-10-05T06:00:00Z","until":null}
```

- `id`: any unique text. The conversion keeps the old one.
- `match`: `all` or `any`.
- `from`, `until`: UTC, whole seconds, or absent.

Each entry of `when` is `{"field","op","values":[…]}`, with `header` for a named header. `values` is
always a list, and one match is enough; with `not`, none may match.

| `field` | `op` | Sieve (RFC 5228 unless noted) |
| --- | --- | --- |
| `from`, `to`, `cc`, `subject`, `header` | `contains`, `is`, `matches` | `header` test |
| same | `starts`, `ends` | `header :matches`, with `*`, `?` and `\` in the value escaped |
| same | `regex` | `header :regex`, only if the server lists `regex` |
| `from`, `to`, `cc` | `address`, `domain`, `addressContains` | `address` test |
| `recipient` | `contains`, `address`, `domain` | `envelope "to"` |
| `body` | as for `subject` | `body` (RFC 5173) |
| `size` | `over`, `under` | `size`; the value is digits with an optional K, M or G |
| `attachment` | `any`, `type` | `header :mime :anychild` (RFC 5703) |
| `all` | none | `true` |

`"not": true` reverses a condition. It is only offered for `contains` and `is`.

| `do` entry | Sieve |
| --- | --- |
| `{"type":"move"/"copy","mailboxId","path"}` | `fileinto`, with `:mailboxid` if the server lists it (RFC 9042) |
| `{"type":"forward","to","keep":bool}` | `redirect` |
| `{"type":"read"}`, `{"type":"star"}` | `addflag` `\Seen`, `\Flagged` (RFC 5232) |
| `{"type":"label","keyword"}` | `addflag` with the whole keyword, for example `$label:work` |
| `{"type":"discard"}`, `{"type":"keep"}` | `discard`, `fileinto "INBOX"` |
| `{"type":"reject","text"}` | `reject` (RFC 5429), only if the server lists it |

Rules that generated code must follow in every program:

- Flags come before filing and forwarding, or the filed copy lacks them.
- A rule that moves or copies skips spam, unless `alsoSpam` is true and only if the server lists
  `spamtestplus` and `relational`.
- Every value is escaped (`\` and `"`). NUL is refused. Line breaks become one space, except in the
  text of a rejection. A header name is only letters, digits, `-` and `_`.
- A rule that cannot be written is an error shown to the user. It is never left out silently.
- Preview and "apply to existing mail" use the same meaning as the script: `starts` and `ends` are plain
  text, and letter case is ignored.

### Out-of-office reply

- Stalwart 1.2 and later run the reply, sender lists and the server's own mail rules from a script called
  `managed`. The generated part always starts with a personal, optional include of it, run once.
  Stalwart then leaves the filters active when the reply is switched on.
- On older servers include `vacation`, and only while the reply is on.
- `away.audience`: `{"only":"internal"|"external","domains":[…]}` puts the include inside a test of the
  envelope sender's domain. It applies only while the reply is on, and within its dates. Outside that,
  the include runs for everyone, or the server's own rules would miss mail.
- `away.forward`: `{"enabled","to","keep","from","until"}`, written before the rules.
- Never write a script named `vacation` or `managed`.

### Saving

- `SieveScript/validate` first, then `SieveScript/set` with `ifInState` (RFC 9661). If the state changed,
  read again and tell the user; do not retry blindly.
- A script that was active stays active, and one that was not stays off. A first script is activated,
  unless a script the user wrote is running.

## One-time filter conversion

Reading old scripts stays in all three programs as an import. Writing them goes away.

**When:** at the first save after the update, not on opening. Until then the old script runs unchanged.
Before that first save the program says: "Your filters will be saved in a new format. Older versions of
mdmail, kweb mail and Thunderbird for Stalwart, and Bulwark, can no longer edit them. They keep working."

**Steps**

1. Read the metadata, version 1 or 2. Accept `externalRulesChecked` with any value.
2. Generate the enabled rules with the new generator, and compare them with the old blocks as Sieve
   tokens: ignore spaces, comments and the order in `require`. Also accept these older spellings:
   wildcards not escaped in "starts with" and "ends with"; "address contains" written as a `header` test;
   with and without the spam test; with and without `:mailboxid`; an include of `vacation` or `managed`,
   with and without `:once`.
3. **All blocks accounted for:** what is left over becomes the text before or after the rules, in its
   place. The server rules region goes before, with its comment lines, because the host may look for them.
4. **Something does not match**, or hand-written code stands between two rules: do not convert. Show the
   script and let the user choose "Use the rules in the list" or "Keep the script as text".
5. Save a copy of the old script, not active, as `filters before conversion`. If that name is taken, add
   a number. If the copy cannot be saved, stop.
6. Write format 3, read it back and check the hash.

| Old (1 or 2) | New (3) |
| --- | --- |
| `matchType` | `match` |
| `conditions[].comparator` | `op`; `not_contains` and `not_is` become `not` with `contains` or `is` |
| `starts_with`, `ends_with` | `starts`, `ends` |
| `address_is`, `domain_is`, `address_contains` | `address`, `domain`, `addressContains` |
| `greater_than`, `less_than`, `has_any`, `has_type` | `over`, `under`, `any`, `type` |
| `delivered_to`, `headerName` | `recipient`, `header` |
| `value`, text or list | `values`, always a list |
| `mark_read`, `add_label` with a name | `read`, `label` with keyword `$label:` + name |
| Action `value` | `path`, `to` or `text` |
| `keepCopy`, `stopProcessing`, `includeSpam` | `keep`, `stop`, `alsoSpam` |
| `activeFrom`, `activeUntil` | `from`, `until`, converted to UTC |
| Action `stop` | `stop: true`, if it is the last action. Otherwise do not convert |
| `vacationForward`, `vacationAudience` | `away.forward`, `away.audience` |
| `vacation` (a reply inside the script) | Do not convert. Ask the user to move it to the out-of-office reply |
| `includeVacation`, `externalRulesChecked`, `origin` | Dropped |

"Starts with" and "ends with" keep the meaning they have in the editor, so a `*` in an old, unescaped rule
no longer acts as a wildcard. Name such rules in the message before the first save.

### Order of releases

1. All three programs get a release that **reads** format 3 and still writes the old one.
2. When these are installed on the owner's devices, all three switch to writing format 3.

Doing both at once loses nothing, but a device that is not updated yet can then only show the filters as
text. The Android app would also refuse to switch on the out-of-office reply until it is updated.

## One-time template conversion (mdmail)

- New keys, in the same Inbox metadata: `org.barbican.template.<id>` for a template, and
  `org.barbican.templates` = `{"version":1,"imported":"<time>","deleted":{…}}`. The fields stay the same.
- The namespace is the one synced settings already use.
- On the first load without `imported`: copy every readable `org.bulwarkmail.template.*` that is not marked
  as deleted, and set `imported`, all in one `Mailbox/set` with `ifInState`.
- After that the old keys are never read or written again. They stay on the server, so an older mdmail
  still works; changes there no longer arrive.
- The Inbox's metadata has a size limit (mdmail counts on 64 KB for everything). If the copies do not fit,
  change nothing and offer to move the templates instead, which deletes the old entries in the same request.
- Settings gets "Delete the old Bulwark copies", shown only while there are some.

## Rewriting derived code

The report in PR #176 compared mdmail with Bulwark 1.25.1: 26 files are probably ported or copied, 34 are
unclear and 79 only mention it. The other two programs have not been compared.

### How

Somebody who has the old code in front of them tends to write it again. So the work is split:

1. **Describe.** One session reads the old file and writes what the user sees and what the server needs:
   inputs, results, limits, edge cases. No code, no names of internal functions, no comments copied.
   Sources are named: an RFC, Stalwart's documentation, or a test against a real Stalwart.
2. **Build.** A new session gets only that description, the interface other files use, and the rest of the
   program. The old file is deleted first. It must not open Bulwark's repository, the old file or its
   history.
3. **Check.** A third pass compares the result with the old file and with Bulwark for text and structure
   that match without an outside reason, and runs the tests.

Old tests taken from Bulwark are rewritten too. A test that states a fact, such as an RFC example or what
Stalwart answers, may stay.

This makes copying unlikely; it is not legal advice. Git history and older releases stay under the AGPL.
Whether mdmail then changes its licence is a separate decision, best made with a lawyer's view. The
notices for Bulwark stay until the last derived file is gone.

### mdmail: probably ported or copied (26)

| Package | Files |
| --- | --- |
| Filters and out-of-office | `vacation.rs`, `filters_x.rs`, `server_settings.rs` |
| Settings | `ui/settings-schema.json`, `settings.rs`, `ui/settings_page/catalog.rs` |
| Reading mail | `email_dark.js`, `reader.rs`, `otp.rs`, `a11y.rs`, `avatars.rs`, `security.rs` |
| Calendar | `recurrence.rs`, `ui/calendar_page.rs`, `invite.rs` |
| Writing and sending | `ui/window/composing.rs`, `schedule.rs`, `subaddr.rs`, `masked.rs` |
| Everything else | `auth.rs`, `jmap.rs`, `folders.rs`, `shortcuts.rs`, `mail_apps.rs`, `files_view.rs`, `vcard.rs` |

Often only a part of a file is concerned: replace that part, not the file.

### mdmail: unclear (34)

Decide each one first, by comparing it with Bulwark: independent, or on the list above.

- Filters, templates: `sieve.rs`, `quick_rules.rs`, `templates.rs`, `tools/bulwark-sieve/fixtures.json`.
  Format 3 replaces most of these, so they are rewritten without asking further.
- Settings: `settings_sync.rs`, `settings_wiring_tests.rs`, `ui/settings_page.rs`, `ui/window/settings_view.rs`
- Mail: `attachments.rs`, `bimi.rs`, `mailview.rs`, `mailexport.rs`, `mailimport.rs`, `notify.rs`,
  `retention.rs`, `tags.rs`, `tnef.rs`, `identities.rs`, `dlnames.rs`
- Writing: `compose.rs`, `rte/sanitize.rs`, `ui/composer.rs`
- Calendar and contacts: `cal_extra.rs`, `cal_editor.rs`, `calendar.rs`, `contact_merge.rs`
- Program and window: `desktop.rs`, `main.rs`, `updater.rs`, `files_x.rs`, `ui/tips.rs`, `ui/tokens.rs`,
  `ui/window/folder_menu.rs`, `ui/window/overlays.rs`

### mdmail: around the code

- `.github/workflows/upstream.yml`: remove `bulwark-generate` and `bulwark`, and the Bulwark script used by
  the Stalwart live tests. Keep a line about new Bulwark releases, as something to read for ideas.
- Remove `tools/bulwark-sieve/`, `tools/extract_settings.py`, `tools/parity-check.py` and `spec/parity.csv`.
- `spec/upstream.toml`, `docs/UPSTREAM.md`, `tools/upstream_watch.py`: Bulwark only as news.
- Rename tests called `*_like_bulwark`. Rewrite texts that say "shared with Bulwark".
- `NOTICE.md` and `README.md`: last of all, when no derived file is left.
- Old plans and `docs/from-csharp/` need no work: the docs audit removes them from the tree. They stay readable
  in the tag `v0.23.0`.

### Android app

- `core/src/filters/bulwark/generate.rs` says it writes the generator's script "byte for byte", and
  `generate/bulwark122.rs`, `read.rs`, `model.rs`, `period.rs`, `scan.rs`, `store.rs` and `forward.rs` name
  Bulwark's files as their source. Rewrite the folder as `core/src/filters/rules/` for format 3. The old
  reader becomes a small `import.rs`, also rewritten.
- Replace the tests and `core/tests/fixtures/bulwark/`, and `dev/notes/bulwark-filters.md`.
- `RuleModel.kt` and the filter editor: compare first. `devcal/`: the notes say only the design was followed;
  compare once, as `dev/notes/audit-m12.md` already asks.
- `CLAUDE.md` requires "Bulwark JSON and Sieve byte for byte". Replace that rule with this document in the
  same change, or the next session will put it back.
- About screen: remove the credit when the code is gone, not before.
- Until then it writes "starts with" and "ends with" without escaping. A rule with `*`, `?` or `\` there,
  saved by mdmail with #188 or by Bulwark 1.26, will probably show as unreadable on the phone (from reading
  the code, not tested).

### Thunderbird build

- Only `JmapFilters.sys.mjs`, its test `test_jmap_sieve_rules.js` and the pages using them
  (`am-jmap-rules.js`, `am-jmap-sieve.js`) are concerned. No templates, settings or tags of Bulwark were found.
- The module was written around Bulwark's format. Whether code was taken has not been checked; format 3
  replaces most of it either way.
- It allows hand-written code between two rules. Format 3 does not, so such a script is not converted.
- `ci/upstream.py` only links new Bulwark releases as ideas, which may stay.

## Order of work

| Step | Where | Needs |
| --- | --- | --- |
| 1. Merge #187 and #188 | mdmail | Checks pass |
| 2. Agree on format 3 and make shared test scripts | mdmail `spec/filters/`, copied to the others | Step 1 |
| 3. Read format 3, import old scripts | All three | 2 |
| 4. Write format 3; remove the old generators | All three | 3 released |
| 5. Templates | mdmail | 1 |
| 6. Remaining packages, one PR each | mdmail | 1 |
| 7. Decide the 34 unclear files | mdmail | 1, before the package they belong to |
| 8. Workflows, tools, notices | All three | Everything else |

The Android filters come first among the rewrites: that app is under the MIT licence, while its generator
was made to follow AGPL code.

## Tests

Shared files in `spec/filters/`, the same in all three programs: old scripts with the expected format 3
rules, format 3 scripts that must open, and scripts that must be refused. Each program runs them.

- Converting: every condition, action and option; old scripts by mdmail, Android, Thunderbird, and Bulwark
  1.22, 1.24 and 1.26.3. The Bulwark ones are written by hand from this table, not copied from its tests.
- Refused and left untouched: an edited block, code between rules, a cut-off script, version 4, an unknown
  action.
- Values that contain the marker lines, `*/`, quotes, line breaks, CRLF and text outside ASCII.
- One program saves, the two others open it, change one rule and save. Text outside the rules stays equal.
- **On real Stalwart servers, 1.3.2 and 1.4.0:** the server accepts the script; test messages end up where
  the rules say; the reply switched on and off leaves the filters active.
- The versions installed today (mdmail 0.22.0, Android 0.3.8, the current Thunderbird build) open a format 3
  script and do not change it, also when the reply is switched on and off.

## Done when

- No program writes Bulwark's filter format or its metadata keys.
- Every file on both lists is rewritten or recorded as independent, with the reason.
- No build, test or workflow downloads or runs Bulwark's code.
- "Bulwark" is left only in the import, in history, and where ideas are credited.

## Still to check or decide

- Does Stalwart 1.4.0 leave the filters active with an include of `managed` that also says `:once`? Test
  before step 3.
- How large may a script be, and how many may there be, on the owner's server? The backup needs one more.
- Should the phone share mdmail's templates later? Not part of this plan.

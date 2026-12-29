# Checking new Stalwart and Bulwark releases

`spec/upstream.toml` records the Stalwart and Bulwark versions mdmail was last checked against.
The Upstream workflow (`.github/workflows/upstream.yml`) runs every day and by hand. It never runs
on pushes or pull requests, and it does not touch the CI or Release workflows.

## What the workflow does

- **watch** opens an issue labelled `upstream` for every Stalwart or Bulwark release newer than
  the recorded one, titled like "Stalwart v1.2.5 released (checked: v1.2.4)". The issue holds the
  release notes and the CHANGELOG sections since the recorded version, shown as text in a code
  block, so mentions and issue numbers in them do not notify or link anyone. Each issue carries a
  hidden marker (`<!-- upstream:stalwart:v1.2.5 -->`), and no second issue is opened for a release
  that already has one, open or closed. **Closing a release issue means "seen"**, even when
  `spec/upstream.toml` is not bumped.
- **stalwart-live** starts the official `stalwartlabs/stalwart` Docker image for the recorded
  version and for the latest release, once if they are the same. It runs the live tests listed in
  `tools/stalwart-live-tests.txt` one at a time against each version. A failure fails that leg.
  The step summary has a table of the results. The logs, and Stalwart's container log when the
  fixture or a test fails, are kept as an artifact for 14 days.
- **bulwark-generate** runs the Sieve generator of the recorded and of the latest Bulwark release
  (`lib/sieve/generator.ts`, through Node's type stripping, with nothing installed) on the rule
  sets in `tools/bulwark-sieve/fixtures.json`. This is Bulwark's code, so the job has no token
  and can only read. It keeps only `*.sieve` files and `cases.json`, checking their names and
  sizes, in the `bulwark-scripts` artifact. The other jobs never run Node.
- **bulwark** checks that mdmail reads each script of the latest Bulwark and saves it back
  unchanged (`sieve::tests::bulwark_generated_scripts_round_trip`, which must report "1 passed").
  The settings live test uses the recorded Bulwark's `settings-review.sieve`. Each case
  prints PASS, KNOWN FAILURE (a difference mdmail is known to have, with its reason) or FAIL. A
  FAIL, or a known failure that now passes ("FIXED", remove its `knownFailure` mark), fails the job.
- **report** runs only on the daily run. For each failure it opens an issue, such as "Live
  tests fail against Stalwart v1.2.5". A failed build or setup is one issue for all legs, and a
  failed plan or generator job has its own. It comments on an open issue only when the failures
  differ from its last report (a hash in a hidden marker). Once that check passes again, it
  comments and closes the issue. It trusts nothing in the result artifacts: only the folder names
  `live-<version>` and `bulwark` are read, titles are built from them, the status must be one
  known word, and summaries are shown as capped text in code blocks.

Run it by hand from the Actions tab: Upstream, then Run workflow. You can enter a Stalwart version
(for example `v1.2.5`), which is then tested instead of the latest release, next to the recorded
version.

The workflow only uses `GITHUB_TOKEN`. watch and report can write issues; every other job can
only read. Checkouts do not keep the token, and only plan and watch use it to look releases up. Neither
runs third-party code, and no step that does has the token. The `upstream` label is created the first time it is needed.

GitHub turns off scheduled workflows in a repository with no activity for 60 days. When that
happens, the Actions tab shows it; turn the workflow back on there (Upstream, Enable workflow).

## Running the live tests locally

You need Docker, openssl and curl. Each run makes new random passwords and keeps them only in the
container and in a private temporary folder.

```sh
tools/stalwart-fixture.sh up            # the recorded version; or: up v1.2.5
set -a; . "${TMPDIR:-/tmp}/mdmail-stalwart-18090/fixture.env"; set +a
# the settings test also needs a Bulwark-generated script (Node 24 and a Bulwark checkout):
node tools/bulwark-sieve/generate.mjs ~/src/bulwark/webmail /tmp/bulwark-out
export MDMAIL_TEST_BULWARK_SCRIPT=/tmp/bulwark-out/settings-review.sieve
tools/stalwart-live-run.sh /tmp/live-results              # all, or name single tests after it
tools/stalwart-fixture.sh down          # removes the container, its volumes and the folder
```

`STALWART_FIXTURE_PORT` (default 18090, on 127.0.0.1 only), `STALWART_FIXTURE_NAME` and
`STALWART_FIXTURE_DIR` change where it runs. The fixture is the `barbican.test` domain with
`alice@barbican.test` and `bob@barbican.test`, plus a self-signed S/MIME certificate for Bob.
`fixture.env` sets `MDMAIL_TEST_STALWART_PORT`, `MDMAIL_SETTINGS_DISPOSABLE` (the settings tests
use the same server), `MDMAIL_TEST_ALICE_PASSWORD`, `MDMAIL_TEST_BOB_PASSWORD` and
`MDMAIL_TEST_PUBLIC_CERT`.

How Stalwart 1.x is set up without its web UI: without `/etc/stalwart/config.json` the image starts
in bootstrap mode. The script therefore copies in a `config.json` that names a RocksDB data store,
and the server starts normally with its built-in defaults (HTTP on port 8080). The admin
credential comes from `STALWART_RECOVERY_ADMIN`. The domain and the accounts are created in one
JMAP request with Stalwart's registry methods (`x:Domain/set`, then `x:Account/set` pointing at the
new domain). `STALWART_PUBLIC_URL` makes the session advertise the loopback address.

Two fixture choices differ from a fresh Stalwart 1.2 install. Both are made through the same APIs:

- **An Archive folder (role `archive`) for both accounts.** New accounts get Inbox, Drafts, Sent
  Items, Junk Mail and Deleted Items, but no Archive. The conversation tests archive mail.
- **The per-account HTTP limit is raised** from 1000 to 100000 requests a minute (`x:Http`
  `rateLimitAuthenticated`), followed by a restart, because the setting is read at startup. When
  the tests run back to back they go over the default, and `live_reader_parity` then gets
  "The server is rate limiting requests".

`settings_live_review` leaves a script of its own active, so `settings_live_vacation_recheck` runs
before it. The list in `tools/stalwart-live-tests.txt` is run in its own order.

The Bulwark round trip on its own:

```sh
node tools/bulwark-sieve/generate.mjs ~/src/bulwark/webmail /tmp/bulwark-out
MDMAIL_TEST_BULWARK_DIR=/tmp/bulwark-out cargo test --bin mdmail -- --ignored --exact \
  sieve::tests::bulwark_generated_scripts_round_trip --nocapture
```

## Marking a release as checked

1. Read the release issue: the notes and the CHANGELOG sections. (Closing the issue alone also
   stops it from being opened again.)
2. Run the Upstream workflow by hand with that Stalwart version, or wait for the next daily run
   once it is the latest release. stalwart-live and bulwark should pass, or their failures should
   be understood and recorded (an entry in `GAPS.md`, a `knownFailure` mark).
3. In `spec/upstream.toml`, set `version` to the release and `checked` to today's date. Commit,
   then close the release issue.

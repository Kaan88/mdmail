#!/usr/bin/env python3
"""Helpers for .github/workflows/upstream.yml (docs/UPSTREAM.md). Needs `gh` with GH_TOKEN.

  plan [override]        print the Stalwart versions to test (recorded and latest, or override)
                         as JSON; with GITHUB_OUTPUT set also write versions=<json>,
                         recorded_bulwark=<tag> and latest_bulwark=<tag>
  recorded <key>         print the recorded version of stalwart or bulwark
  latest <key>           print the latest release of stalwart or bulwark
  watch                  open an issue for each Stalwart or Bulwark release newer than the one
                         recorded in spec/upstream.toml, unless an issue for that release exists
                         in any state (a closed one means "seen"); found by a hidden marker
  report-live <dir>      report the run: <dir>/live-<version>/ and <dir>/bulwark/ hold status
                         (one known word), summary.md and failures.txt; PLAN_RESULT and
                         GENERATE_RESULT are the results of the plan and bulwark-generate jobs;
                         LIVE_RESULT and BULWARK_RESULT those of the stalwart-live and bulwark
                         jobs, and VERSIONS the planned Stalwart versions (JSON), so a leg that
                         left no folder is reported too.
                         Opens an issue per failure, comments when the failure changes, and
                         comments and closes it once it passes

Release notes, changelogs and result files are untrusted text: they only travel as files and argv
to `gh`, never through a shell, and are shown in code blocks.
"""
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LABEL = "upstream"
NAMES = {"stalwart": "Stalwart", "bulwark": "Bulwark"}
BODY_LIMIT = 60000
PART_LIMIT = 20000
REPO_RE = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")
LIVE_DIR = re.compile(r"live-v?\d+(\.\d+)*")
BUILD_TITLE = "Upstream: mdmail does not build for the upstream tests"
PLAN_TITLE = "Upstream: the plan job failed"
GENERATE_TITLE = "Upstream: Bulwark's Sieve generator failed"
BULWARK_TITLE = "Bulwark scripts change in an mdmail round trip"
LIVE_STATUS = {"build": "build or setup failed", "fixture": "the Stalwart fixture did not start",
               "live": "live tests failed"}
BULWARK_STATUS = {"build": "build or setup failed", "roundtrip": "round trip failed"}


def gh(*args, raw=False):
    out = subprocess.run(["gh", *args], check=True, capture_output=True, text=True).stdout
    return out if raw else json.loads(out or "null")


def recorded():
    spec = tomllib.loads((ROOT / "spec/upstream.toml").read_text())
    for key in NAMES:
        entry = spec.get(key)
        if not isinstance(entry, dict) or not REPO_RE.fullmatch(str(entry.get("repo", ""))) \
                or not version_key(str(entry.get("version", ""))):
            sys.exit(f"spec/upstream.toml: [{key}] needs a repo (owner/name) and a version such as v1.2.4")
    return spec


def version_key(tag):
    m = re.fullmatch(r"v?(\d+(?:\.\d+)*)", tag)
    return tuple(int(p) for p in m.group(1).split(".")) if m else None


def releases(repo):
    """Published, non-prerelease releases whose tag is a plain version, newest first."""
    found = []
    for page in gh("api", "--paginate", "--slurp", f"repos/{repo}/releases?per_page=100"):
        for r in page:
            if not r["draft"] and not r["prerelease"] and version_key(r["tag_name"]):
                found.append(r)
    return sorted(found, key=lambda r: version_key(r["tag_name"]), reverse=True)


def changelog_sections(repo, tag, after, upto):
    """CHANGELOG.md sections at `tag` for versions in (after, upto]."""
    try:
        text = gh("api", "-H", "Accept: application/vnd.github.raw",
                  f"repos/{repo}/contents/CHANGELOG.md?ref={tag}", raw=True)
    except subprocess.CalledProcessError:
        return ""
    keep, out = False, []
    for line in text.splitlines():
        if re.match(r"^## ", line):
            m = re.match(r"^## \[?v?(\d+(?:\.\d+)+)\]?", line)
            k = version_key(m.group(1)) if m else None
            keep = k is not None and version_key(after) < k <= version_key(upto)
        if keep:
            out.append(line)
    return "\n".join(out).strip()


def fenced(text, limit=BODY_LIMIT // 2 - 200, lang="markdown"):
    """Untrusted Markdown shown as text: no @mentions or #references reach anyone."""
    if len(text) > limit:
        text = text[:limit] + "\n(cut here: too long for the issue)"
    longest = max((len(m) for m in re.findall(r"`{3,}|~{3,}", text)), default=2)
    fence = "`" * max(3, longest + 1)
    return f"{fence}{lang}\n{text}\n{fence}"


def issues(state="open", fields="number,title"):
    return gh("issue", "list", "--state", state, "--label", LABEL, "--limit", "1000",
              "--json", fields)


def release_marker(key, tag):
    return f"<!-- upstream:{key}:{tag} -->"


def ensure_label():
    subprocess.run(["gh", "label", "create", LABEL, "--color", "5319e7", "--force",
                    "--description", "A new upstream release or a failure against one"],
                   check=True, capture_output=True)


def outside_fences(text, limit):
    """Keep complete lines and discard a block if its closing fence would be lost."""
    offset = 0
    opening = None
    for line in text.splitlines(keepends=True):
        if offset + len(line) > limit:
            break
        if opening is None:
            match = re.match(r" {0,3}(`{3,}|~{3,})", line)
            if match:
                opening = offset, match.group(1)
        else:
            fence = opening[1]
            if re.fullmatch(r" {0,3}" + fence + fence[0] + r"*[ \t]*", line.rstrip("\r\n")):
                opening = None
        offset += len(line)
    return text[:opening[0] if opening else offset].rstrip()


def post(title, body, existing=None, close=False):
    if len(body) > BODY_LIMIT:
        # the hidden marker stands last and is how the issue is found again: it stays
        m = re.search(r"<!-- upstream[^\n]* -->\s*\Z", body)
        body = outside_fences(body[:m.start()] if m else body, BODY_LIMIT) + "\n\n(cut here: the text was longer than an issue allows)" \
            + (f"\n\n{m.group(0).strip()}\n" if m else "")
    with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False) as f:
        f.write(body)
    try:
        if existing and close:
            subprocess.run(["gh", "issue", "close", str(existing), "--comment", body], check=True)
        elif existing:
            subprocess.run(["gh", "issue", "comment", str(existing), "--body-file", f.name], check=True)
        else:
            subprocess.run(["gh", "issue", "create", "--title", title, "--label", LABEL,
                            "--body-file", f.name], check=True)
    finally:
        os.unlink(f.name)


def set_output(**values):
    path = os.environ.get("GITHUB_OUTPUT")
    if path:
        with open(path, "a") as f:
            for k, v in values.items():
                f.write(f"{k}={v}\n")


def latest(key):
    return releases(recorded()[key]["repo"])[0]["tag_name"]


def plan(override=""):
    spec = recorded()
    newest = override.strip() or latest("stalwart")
    if not version_key(newest):
        sys.exit(f"not a Stalwart version: {newest!r}")
    versions = list(dict.fromkeys([spec["stalwart"]["version"], newest]))
    print(json.dumps(versions))
    bulwark = latest("bulwark")
    print(f"Bulwark: recorded {spec['bulwark']['version']}, latest {bulwark}")
    set_output(versions=json.dumps(versions), recorded_bulwark=spec["bulwark"]["version"],
               latest_bulwark=bulwark)


def watch():
    rec = recorded()
    ensure_label()
    seen = "\n".join(i["body"] or "" for i in issues("all", "number,body"))
    run = f"{os.environ.get('GITHUB_SERVER_URL', 'https://github.com')}/{os.environ.get('GITHUB_REPOSITORY', '')}"
    for key in ("stalwart", "bulwark"):
        repo, checked = rec[key]["repo"], rec[key]["version"]
        newer = [r for r in releases(repo) if version_key(r["tag_name"]) > version_key(checked)]
        for r in reversed(newer):
            tag = r["tag_name"]
            title = f"{NAMES[key]} {tag} released (checked: {checked})"
            if release_marker(key, tag) in seen:
                print(f"{title}: an issue exists (open or closed)")
                continue
            notes = (r.get("body") or "").strip() or "(no release notes)"
            log = changelog_sections(repo, tag, checked, tag)
            body = (f"[{repo} {tag}]({r['html_url']}) was released on {r['published_at'][:10]}. "
                    f"mdmail was last checked against {checked} (`spec/upstream.toml`).\n\n"
                    f"To check it: read the notes below, run the Upstream workflow "
                    f"({run}/actions/workflows/upstream.yml)"
                    + (f" with `stalwart_version: {tag}`" if key == "stalwart" else "")
                    + ", then bump the version in `spec/upstream.toml` (docs/UPSTREAM.md) "
                    "and close this issue. Closing it without the bump also counts as seen: "
                    "no new issue is opened for this release.\n\n"
                    f"## Release notes\n\n{fenced(notes)}\n\n"
                    + (f"## CHANGELOG since {checked}\n\n{fenced(log)}\n" if log else "")
                    + f"\n{release_marker(key, tag)}\n")
            post(title, body)
            seen += release_marker(key, tag)
            print(f"{title}: opened")


def read_capped(path, limit):
    """A regular file (no links) from an artifact, at most `limit` characters, or ""."""
    if path.is_symlink() or not path.is_file():
        return ""
    with open(path, "rb") as f:
        return f.read(limit).decode("utf-8", "replace").strip()


def result_folders(folder):
    """(title, kind, status word or None, folder) for each folder name report accepts."""
    root = Path(folder)
    if not root.is_dir() or root.is_symlink():
        return []
    found = []
    for d in sorted(root.iterdir()):
        if d.is_symlink() or not d.is_dir():
            print(f"skipped {d.name!r}: not a folder")
            continue
        if LIVE_DIR.fullmatch(d.name):
            kind, title, known = "live", f"Live tests fail against Stalwart {d.name[5:]}", LIVE_STATUS
        elif d.name == "bulwark":
            kind, title, known = "bulwark", BULWARK_TITLE, BULWARK_STATUS
        else:
            print(f"skipped {d.name!r}: not a result folder name")
            continue
        status = read_capped(d / "status", 32)
        if status != "pass" and status not in known:
            status = None
        found.append((title, kind, status, d))
    return found


def failure_hash(text):
    """The same failures give the same hash: thread ids and timings are left out."""
    text = re.sub(r"\(\d+\)|\b\d+(\.\d+)?s\b", "", text)
    return hashlib.sha256(text.encode()).hexdigest()[:16]


def report_marker(h):
    return f"<!-- upstream-report:{h} -->"


def last_report_hash(number):
    view = gh("issue", "view", str(number), "--json", "body,comments")
    texts = [view.get("body") or ""] + [c.get("body") or "" for c in view.get("comments") or []]
    for text in reversed(texts):
        m = re.search(r"<!-- upstream-report:([0-9a-f]{16}) -->", text)
        if m:
            return m.group(1)
    return None


def report_live(folder):
    run_url = (f"{os.environ.get('GITHUB_SERVER_URL', 'https://github.com')}/"
               f"{os.environ.get('GITHUB_REPOSITORY', '')}/actions/runs/{os.environ.get('GITHUB_RUN_ID', '')}")
    plan_result = os.environ.get("PLAN_RESULT", "success")
    generate_result = os.environ.get("GENERATE_RESULT", "success")
    failed, passed = {}, set()   # failed: title -> (status line, details for the hash, body parts)

    if plan_result != "success":
        failed[PLAN_TITLE] = (f"the plan job ended with: {plan_result[:20]!r}; nothing was tested", "", [])
    else:
        passed.add(PLAN_TITLE)
    if plan_result == "success":
        if generate_result == "success":
            passed.add(GENERATE_TITLE)
        else:
            failed[GENERATE_TITLE] = (f"bulwark-generate ended with: {generate_result[:20]!r}; the "
                                      "live tests and the round trip did not run", "", [])

    folders = result_folders(folder)
    builds = [d.name for _, _, status, d in folders if status == "build"]
    missing = []
    if plan_result == "success" and generate_result == "success":
        # Every leg the plan asked for must have left a folder: a lost runner, a timeout before the
        # upload or a failed download leaves none, and that is a failure, not a pass.
        try:
            versions = json.loads(os.environ.get("VERSIONS") or "[]")
        except ValueError:
            versions = []
        if not isinstance(versions, list):
            versions = []
        seen = {d.name for _, _, _, d in folders}
        legs = os.environ.get("LIVE_RESULT", "")[:20]
        for v in versions:
            name = f"live-{v}"
            if isinstance(v, str) and LIVE_DIR.fullmatch(name) and name not in seen:
                missing.append(name)
                failed[f"Live tests fail against Stalwart {v}"] = (
                    f"no result from this leg (stalwart-live ended with: {legs!r})", "", [])
        if "bulwark" not in seen:
            missing.append("bulwark")
            failed[BULWARK_TITLE] = (
                f"no result (the bulwark job ended with: {os.environ.get('BULWARK_RESULT', '')[:20]!r})",
                "", [])
    if builds:
        failed[BUILD_TITLE] = ("build or setup failed in: " + ", ".join(builds), "", [])
    elif folders and not missing:
        passed.add(BUILD_TITLE)
    for title, kind, status, d in folders:
        if status == "pass":
            passed.add(title)
            continue
        if status == "build":
            continue
        line = LIVE_STATUS.get(status) or BULWARK_STATUS.get(status) or "no readable result (status file)"
        summary = read_capped(d / "summary.md", PART_LIMIT)
        failures = read_capped(d / "failures.txt", PART_LIMIT)
        parts = [f"### {label}\n\n{fenced(text, PART_LIMIT, 'text')}"
                 for label, text in (("Summary", summary), ("Failures", failures)) if text]
        failed[title] = (line, failures, parts)

    if not failed and not passed:
        print("nothing to report")
        return
    ensure_label()
    open_by_title = {i["title"]: i["number"] for i in issues()}
    for title, (line, details, parts) in failed.items():
        h = failure_hash(f"{line}\n{details}")
        existing = open_by_title.get(title)
        if existing and last_report_hash(existing) == h:
            print(f"{title}: unchanged since the last report (#{existing})")
            continue
        body = "\n\n".join([f"Run: {run_url}", f"Status: {line}", *parts, report_marker(h)])
        post(title, body, existing)
        print(f"{title}: {'updated' if existing else 'opened'}")
    for title in sorted(passed):
        existing = open_by_title.get(title)
        if existing:
            post(title, f"Passes again in {run_url}; closing.", existing, close=True)
            print(f"{title}: passes again, closed #{existing}")


if __name__ == "__main__":
    cmd, *rest = sys.argv[1:] or [""]
    if cmd == "plan":
        plan(*rest)
    elif cmd == "recorded" and rest:
        print(recorded()[rest[0]]["version"])
    elif cmd == "latest" and rest:
        print(latest(rest[0]))
    elif cmd == "watch":
        watch()
    elif cmd == "report-live" and rest:
        report_live(rest[0])
    else:
        sys.exit(__doc__)

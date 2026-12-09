#!/usr/bin/env python3
"""Helpers for .github/workflows/upstream.yml (docs/UPSTREAM.md). Needs `gh` with GH_TOKEN.

  plan [override]        print the Stalwart versions to test (recorded and latest, or override)
                         as JSON; with GITHUB_OUTPUT set also write versions=<json>, latest_bulwark
  recorded <key>         print the recorded version of stalwart or bulwark
  latest <key>           print the latest release of stalwart or bulwark
  watch                  open an issue for each Stalwart or Bulwark release newer than the one
                         recorded in spec/upstream.toml, unless one is already open
  report-live <dir>      open or update an issue for each failed result folder: <dir>/*/title
                         (e.g. "Live tests fail against Stalwart v1.2.5"), status (pass or what
                         failed), summary.md, failures.txt

Release notes and changelogs are untrusted text: they only travel as files and argv to `gh`,
never through a shell.
"""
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


def gh(*args, raw=False):
    out = subprocess.run(["gh", *args], check=True, capture_output=True, text=True).stdout
    return out if raw else json.loads(out or "null")


def recorded():
    return tomllib.loads((ROOT / "spec/upstream.toml").read_text())


def version_key(tag):
    m = re.match(r"^v?(\d+(?:\.\d+)*)$", tag.strip())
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
        m = re.match(r"^## \[?v?(\d+(?:\.\d+)+)\]?", line)
        if m:
            k = version_key(m.group(1))
            keep = version_key(after) < k <= version_key(upto)
        if keep:
            out.append(line)
    return "\n".join(out).strip()


def fenced(text):
    """Untrusted Markdown shown as text: no @mentions or #references reach anyone."""
    if len(text) > BODY_LIMIT // 2 - 200:
        text = text[:BODY_LIMIT // 2 - 200] + "\n(cut here: too long for the issue)"
    longest = max((len(m) for m in re.findall(r"`{3,}|~{3,}", text)), default=2)
    fence = "`" * max(3, longest + 1)
    return f"{fence}markdown\n{text}\n{fence}"


def open_issues():
    return gh("issue", "list", "--state", "open", "--label", LABEL, "--limit", "500",
              "--json", "number,title")


def ensure_label():
    subprocess.run(["gh", "label", "create", LABEL, "--color", "5319e7", "--force",
                    "--description", "A new upstream release or a failure against one"],
                   check=True, capture_output=True)


def post(title, body, existing=None):
    if len(body) > BODY_LIMIT:
        body = body[:BODY_LIMIT] + "\n\n(cut here: the text was longer than an issue allows)"
    with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False) as f:
        f.write(body)
    try:
        if existing:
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


def plan(override=""):
    rec = recorded()["stalwart"]
    latest = override.strip() or releases(rec["repo"])[0]["tag_name"]
    if not version_key(latest):
        sys.exit(f"not a Stalwart version: {latest!r}")
    versions = list(dict.fromkeys([rec["version"], latest]))
    print(json.dumps(versions))
    set_output(versions=json.dumps(versions))


def watch():
    rec = recorded()
    ensure_label()
    titles = [i["title"] for i in open_issues()]
    run = f"{os.environ.get('GITHUB_SERVER_URL', 'https://github.com')}/{os.environ.get('GITHUB_REPOSITORY', '')}"
    for key in ("stalwart", "bulwark"):
        repo, checked = rec[key]["repo"], rec[key]["version"]
        newer = [r for r in releases(repo) if version_key(r["tag_name"]) > version_key(checked)]
        for r in reversed(newer):
            tag = r["tag_name"]
            title = f"{NAMES[key]} {tag} released (checked: {checked})"
            if any(t.startswith(f"{NAMES[key]} {tag} released") for t in titles):
                print(f"{title}: already open")
                continue
            notes = (r.get("body") or "").strip() or "(no release notes)"
            log = changelog_sections(repo, tag, checked, tag)
            body = (f"[{repo} {tag}]({r['html_url']}) was released on {r['published_at'][:10]}. "
                    f"mdmail was last checked against {checked} (`spec/upstream.toml`).\n\n"
                    f"To check it: read the notes below, run the Upstream workflow "
                    f"({run}/actions/workflows/upstream.yml)"
                    + (f" with `stalwart_version: {tag}`" if key == "stalwart" else "")
                    + ", then bump the version in `spec/upstream.toml` (docs/UPSTREAM.md) "
                    "and close this issue.\n\n"
                    f"## Release notes\n\n{fenced(notes)}\n\n"
                    + (f"## CHANGELOG since {checked}\n\n{fenced(log)}\n" if log else ""))
            post(title, body)
            titles.append(title)
            print(f"{title}: opened")


def report_live(folder):
    failures = []
    for d in sorted(Path(folder).iterdir()):
        status = d / "status"
        if (d / "title").is_file() and status.is_file() and status.read_text().strip() != "pass":
            failures.append(d)
    if not failures:
        print("all live runs passed")
        return
    ensure_label()
    issues = open_issues()
    run_url = (f"{os.environ.get('GITHUB_SERVER_URL', 'https://github.com')}/"
               f"{os.environ.get('GITHUB_REPOSITORY', '')}/actions/runs/{os.environ.get('GITHUB_RUN_ID', '')}")
    for d in failures:
        title = (d / "title").read_text().strip()
        parts = [f"Run: {run_url}", f"Status: {(d / 'status').read_text().strip()}"]
        for name in ("summary.md", "failures.txt"):
            p = d / name
            if p.is_file() and p.read_text().strip():
                text = p.read_text().strip()
                parts.append(text if name.endswith(".md") else f"```\n{text}\n```")
        existing = next((i["number"] for i in issues if i["title"] == title), None)
        post(title, "\n\n".join(parts), existing)
        print(f"{title}: {'updated' if existing else 'opened'}")


if __name__ == "__main__":
    cmd, *rest = sys.argv[1:] or [""]
    if cmd == "plan":
        plan(*rest)
    elif cmd == "recorded" and rest:
        print(recorded()[rest[0]]["version"])
    elif cmd == "latest" and rest:
        print(releases(recorded()[rest[0]]["repo"])[0]["tag_name"])
    elif cmd == "watch":
        watch()
    elif cmd == "report-live" and rest:
        report_live(rest[0])
    else:
        sys.exit(__doc__)

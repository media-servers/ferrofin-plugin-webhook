#!/usr/bin/env bash
# Daily automated vulnerability check & dependency updater for Ferrofin plugins.
# Requires: cargo, rustup, cargo-audit, jq, python3 (with tomllib), git.
#
# Outputs (via $GITHUB_OUTPUT if set):
#   updated=true|false
#   version=X.Y.Z
#   tag=vX.Y.Z
#   release_notes_path=/tmp/security-release-notes.md
set -euo pipefail
cd "$(dirname "$0")/.."

BEFORE_AUDIT="/tmp/audit-before.json"
AFTER_AUDIT="/tmp/audit-after.json"
BEFORE_LOCK="/tmp/Cargo.lock.before"
RELEASE_NOTES="/tmp/security-release-notes.md"

set_output() {
  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    echo "$1=$2" >> "$GITHUB_OUTPUT"
  fi
}

append_summary() {
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    cat >> "$GITHUB_STEP_SUMMARY"
  fi
}

echo "Running cargo audit..."
cargo audit --json > "$BEFORE_AUDIT" || true

if ! jq -e '.vulnerabilities.list' "$BEFORE_AUDIT" >/dev/null 2>&1; then
  echo "::error::cargo audit failed to produce valid vulnerability JSON"
  cat "$BEFORE_AUDIT" >&2 || true
  exit 1
fi

vuln_count="$(jq '.vulnerabilities.list | length' "$BEFORE_AUDIT")"
if [ "$vuln_count" -eq 0 ]; then
  echo "No vulnerable packages found."
  set_output "updated" "false"
  append_summary <<'EOF'
### Security Vulnerability Check
- Result: **Clean** (0 vulnerable packages found via `cargo audit`).
EOF
  exit 0
fi

echo "Found $vuln_count vulnerability advisory entry/entries:"
jq -r '.vulnerabilities.list[] | "- \(.advisory.id) (\(.package.name) \(.package.version)): \(.advisory.title)"' "$BEFORE_AUDIT"

cp Cargo.lock "$BEFORE_LOCK"

mapfile -t vuln_crates < <(jq -r '[.vulnerabilities.list[].package.name] | unique[]' "$BEFORE_AUDIT")
for crate in "${vuln_crates[@]}"; do
  echo "Updating vulnerable crate: $crate"
  cargo update -p "$crate" || cargo update
done

cargo audit --json > "$AFTER_AUDIT" || true
if ! jq -e '.vulnerabilities.list' "$AFTER_AUDIT" >/dev/null 2>&1; then
  echo "::error::cargo audit failed after update"
  exit 1
fi

remaining_count="$(jq '.vulnerabilities.list | length' "$AFTER_AUDIT")"
if [ "$remaining_count" -gt 0 ]; then
  echo "Remaining vulnerabilities after targeted update ($remaining_count); trying compatible workspace update..."
  cargo update
  cargo audit --json > "$AFTER_AUDIT" || true
  remaining_count="$(jq '.vulnerabilities.list | length' "$AFTER_AUDIT")"
fi

if cmp -s "$BEFORE_LOCK" Cargo.lock; then
  echo "::error::Vulnerabilities detected, but no semver-compatible crate updates were available in Cargo.lock."
  append_summary <<EOF
### Security Vulnerability Check Failed
- Found **$vuln_count** advisory entry/entries, but \`cargo update\` produced no compatible changes to \`Cargo.lock\`.
- Manual dependency or major version upgrade required.
EOF
  exit 1
fi

resolved_count="$(python3 - <<'PY' "$BEFORE_AUDIT" "$AFTER_AUDIT"
import json, sys
with open(sys.argv[1]) as f:
    before = { (v["advisory"]["id"], v["package"]["name"]) for v in json.load(f)["vulnerabilities"]["list"] }
with open(sys.argv[2]) as f:
    after = { (v["advisory"]["id"], v["package"]["name"]) for v in json.load(f)["vulnerabilities"]["list"] }
print(len(before - after))
PY
)"

if [ "$resolved_count" -eq 0 ]; then
  mv "$BEFORE_LOCK" Cargo.lock
  echo "::error::Cargo.lock changed, but none of the detected vulnerabilities ($remaining_count remaining) were resolved."
  exit 1
fi

if [ "$remaining_count" -gt 0 ]; then
  echo "::warning::$remaining_count advisory entry/entries remain unresolved after compatible updates."
fi

echo "Running unit tests and WASM build..."
rustup target add x86_64-unknown-linux-gnu
cargo test --target x86_64-unknown-linux-gnu
./build.sh

# Bump patch version in Cargo.toml and sync Cargo.lock workspace version offline.
read -r old_ver new_ver < <(python3 - <<'PY'
import re
from pathlib import Path

text = Path("Cargo.toml").read_text(encoding="utf-8")
m = re.search(r'(?ms)^\[package\]\r?\n(?:(?!^\[).)*?^version\s*=\s*"([0-9]+)\.([0-9]+)\.([0-9]+)"', text)
if not m:
    raise SystemExit("Could not locate semver [package] version in Cargo.toml")
old_v = f"{m.group(1)}.{m.group(2)}.{m.group(3)}"
new_v = f"{m.group(1)}.{m.group(2)}.{int(m.group(3)) + 1}"
updated = text[:m.start(1)] + new_v + text[m.end(3):]
Path("Cargo.toml").write_text(updated, encoding="utf-8")
print(old_v, new_v)
PY
)

echo "Bumped version: $old_ver -> $new_ver"
cargo update -w --offline
./build.sh

# Generate CHANGELOG.md section and GitHub Release notes body.
python3 - <<'PY' "$BEFORE_LOCK" "Cargo.lock" "$BEFORE_AUDIT" "$AFTER_AUDIT" "$new_ver" "$RELEASE_NOTES"
import datetime
import json
import sys
import tomllib
from pathlib import Path

before_lock_path, after_lock_path, before_audit_path, after_audit_path, new_ver, notes_path = sys.argv[1:7]

def load_pkgs(path):
    with open(path, "rb") as f:
        data = tomllib.load(f)
    pkgs = {}
    for p in data.get("package", []):
        if p["name"] == "ferrofin-plugin-webhook":
            continue
        pkgs.setdefault(p["name"], []).append(p["version"])
    return {k: sorted(set(v)) for k, v in pkgs.items()}

before_pkgs = load_pkgs(before_lock_path)
after_pkgs = load_pkgs(after_lock_path)

updated_lines = []
for name in sorted(set(before_pkgs) | set(after_pkgs)):
    old_vs = before_pkgs.get(name, [])
    new_vs = after_pkgs.get(name, [])
    if old_vs != new_vs:
        old_s = ", ".join(old_vs) if old_vs else "none"
        new_s = ", ".join(new_vs) if new_vs else "removed"
        updated_lines.append(f"`{name}` (`{old_s}` -> `{new_s}`)")

with open(before_audit_path, encoding="utf-8") as f:
    before_list = json.load(f)["vulnerabilities"]["list"]
with open(after_audit_path, encoding="utf-8") as f:
    after_keys = {
        (v["advisory"]["id"], v["package"]["name"])
        for v in json.load(f)["vulnerabilities"]["list"]
    }

resolved = []
seen = set()
for item in before_list:
    adv = item["advisory"]
    pkg = item["package"]
    key = (adv["id"], pkg["name"])
    if key in after_keys or key in seen:
        continue
    seen.add(key)
    url = adv.get("url") or f"https://rustsec.org/advisories/{adv['id']}"
    resolved.append(f"  - `{adv['id']}` (`{pkg['name']}`): {adv['title']} ([advisory]({url}))")

today = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
section_lines = [f"## [v{new_ver}] - {today}", "", "### Security"]
if updated_lines:
    section_lines.append("- Updated dependencies: " + ", ".join(updated_lines))
if resolved:
    section_lines.append("- Resolved advisories:")
    section_lines.extend(resolved)

section = "\n".join(section_lines)
Path(notes_path).write_text("\n".join(section_lines[2:]) + "\n", encoding="utf-8")

cl_path = Path("CHANGELOG.md")
if cl_path.exists():
    existing = cl_path.read_text(encoding="utf-8")
else:
    existing = "# Changelog\n\nAll notable changes to this project will be documented in this file.\n"

idx = existing.find("\n## ")
if idx != -1:
    new_cl = existing[: idx + 1] + section + "\n\n" + existing[idx + 1 :]
else:
    new_cl = existing.rstrip() + "\n\n" + section + "\n"

cl_path.write_text(new_cl, encoding="utf-8")
PY

set_output "updated" "true"
set_output "version" "$new_ver"
set_output "tag" "v$new_ver"
set_output "release_notes_path" "$RELEASE_NOTES"

append_summary <<EOF
### Security Vulnerability Update Applied
- Released version: **v$new_ver** (from \`$old_ver\`)
- Resolved advisories: **$resolved_count** (remaining: **$remaining_count**)
EOF
cat "$RELEASE_NOTES" | append_summary || true

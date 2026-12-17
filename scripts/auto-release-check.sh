#!/usr/bin/env bash
#
# Decide whether `dev` gets an automatic patch release, and write its
# changelog entry if it does.
#
# Updates that reach `dev` reach nobody until a release ships them, and until
# 2026-12 every release needed the maintainer. release-dispatch.yml's weekly
# schedule calls this; a release happens only when all of these hold:
#
#   1. Since the newest `v*` tag, `Cargo.lock` or the `Dockerfile` changed —
#      something users would actually receive.
#   2. Nothing that is the maintainer's call changed: no source under `huginn/`
#      or `crates/`, no `Cargo.toml` (dependency requirements, the MSRV floor,
#      features), nothing under `config/`. A feature or an MSRV raise is never
#      a patch, and is never released without the maintainer.
#   3. The newest push or dispatch run of `ci.yml` and of `security.yml` on
#      `dev` succeeded, for `dev`'s current head commit.
#
# If they hold, a "Dependencies updated" entry listing what moved is added
# under `## [Unreleased]` / `### Changed` in CHANGELOG.md, and `due=true` is
# written to $GITHUB_OUTPUT. Otherwise the reason is printed and `due=false`.
# Not releasing is the normal outcome, not an error.
#
# Usage: scripts/auto-release-check.sh
#   Run in a checkout of `dev` with tags and history (fetch-depth 0).
#   Needs git, gh (GH_TOKEN, GH_REPO, with actions: read) and jq.

set -euo pipefail

out=${GITHUB_OUTPUT:-/dev/stdout}
skip() { echo "No automatic release: $*"; echo "due=false" >> "$out"; exit 0; }

last=$(git tag -l 'v*' --sort=-v:refname | head -1)
[ -n "$last" ] || skip "no release tag to compare with"
echo "Comparing dev with $last."

changed=$(git diff --name-only "$last" HEAD)
grep -qxE 'Cargo\.lock|Dockerfile' <<< "$changed" \
  || skip "neither Cargo.lock nor the Dockerfile changed since $last"
held=$(grep -E '^(huginn|crates|config)/|(^|/)Cargo\.toml$' <<< "$changed" || true)
if [ -n "$held" ]; then
  skip "these wait for the maintainer: $(tr '\n' ' ' <<< "$held")"
fi

head_sha=$(git rev-parse HEAD)
for workflow in ci.yml security.yml; do
  run=$(gh run list --workflow "$workflow" --branch dev --limit 20 \
          --json headSha,status,conclusion,event \
        | jq -r --arg sha "$head_sha" \
            'map(select(.event == "push" or .event == "workflow_dispatch"))[0] // {}
             | "\(.headSha) \(.status) \(.conclusion)"')
  [ "$run" = "$head_sha completed success" ] \
    || skip "$workflow on dev is not green for $head_sha (newest run: $run)"
done

# ── What moved ──────────────────────────────────────────────────────────────
# Cargo.lock as "name version" pairs; a crate whose versions differ is listed
# old → new, one that appeared or left as new or removed. The workspace's own
# crates are left out: their version is the release's, stamped later.
pairs() {
  git show "$1:Cargo.lock" 2>/dev/null \
    | awk '/^name = /{n=$3} /^version = /{gsub(/"/,"",n); v=$3; gsub(/"/,"",v); print n, v}' \
    | grep -vE '^huginn(-[a-z]+)? ' | sort -u
}
crates=$(join -a1 -a2 -e '' -o 0,1.2,2.2 \
           <(pairs "$last" | awk '{a[$1]=a[$1] (a[$1]?",":"") $2} END{for(k in a) print k, a[k]}' | sort) \
           <(pairs HEAD   | awk '{a[$1]=a[$1] (a[$1]?",":"") $2} END{for(k in a) print k, a[k]}' | sort) \
         | awk '$2 != $3 {
                  if ($2 == "") printf "%s %s (new), ", $1, $3
                  else if ($3 == "") printf "%s (removed), ", $1
                  else printf "%s %s → %s, ", $1, $2, $3 }' \
         | sed 's/, $//')
images=$(git diff "$last" HEAD -- Dockerfile \
           | grep -E '^\+FROM ' | awk '{r=$2; sub(/@sha256:.*/, "", r); print r}' \
           | paste -sd ',' | sed 's/,/, /g' || true)

entry="- **Dependencies updated.** An automatic patch release: since $last only dependencies or base images moved on \`dev\`, and every gate passed."
[ -n "$crates" ] && entry+=" Crates: ${crates}."
[ -n "$images" ] && entry+=" Base images rebuilt or bumped: \`${images}\`."

# Into ## [Unreleased] / ### Changed, creating the subsection if it is
# missing. Substring comparison, not a regex: see AGENTS.md section 6 on gawk.
awk -v entry="$entry" '
  function flush() { if (!done) { print "### Changed"; print ""; print entry; print ""; done = 1 } }
  $0 == "## [Unreleased]"          { inrel = 1; print; next }
  inrel && $0 == "### Changed"     { print; getline; print; print entry; done = 1; next }
  inrel && (substr($0,1,4) == "## [" || $0 == "### Fixed" || $0 == "### Security" \
            || $0 == "### Deprecated" || $0 == "### Removed") { flush(); inrel = 0 }
  { print }
  END { if (inrel) flush() }
' CHANGELOG.md > CHANGELOG.new
mv CHANGELOG.new CHANGELOG.md
grep -qF -- "$entry" CHANGELOG.md || { echo "::error::the changelog entry was not written"; exit 1; }

echo "Due: $entry"
echo "due=true" >> "$out"

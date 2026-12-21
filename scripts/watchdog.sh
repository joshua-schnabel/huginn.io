#!/usr/bin/env bash
#
# Collect what needs the maintainer, and keep one issue saying so.
#
# The project is meant to keep itself current and to involve a person only
# when something is wrong. Until 2026-12 the only signal of something wrong was
# a mail per failed scheduled run, sent to whoever last edited that cron line:
# advisories.yml was red 24 days running, 2026-11-18 to 2026-12-11, and no issue
# ever existed. This turns every such state into one issue, assigned to the
# repository owner, updated in place, commented on when a new problem appears,
# and closed when everything is clear.
#
# Checked, each a line in the issue:
#   - an update PR (Dependabot, the lockfile) open longer than STALE_DAYS
#   - the newest push or dispatch run of CI or Security on `dev` or `main` not
#     green
#   - the newest run of a scheduled or release workflow failed — among them
#     advisories.yml (an advisory without a fix), image-scan.yml, release.yml
#   - a release PR into `main`, or the housekeeping PR a release opens into
#     `dev`, open longer than two days
#   - a workflow GitHub disabled for inactivity, which it does to schedules in
#     a public repository after 60 days without activity
#   - a suppression in deny.toml or .trivyignore.yaml on `dev` that expires
#     within EXPIRY_DAYS
#   - a tool pin Dependabot cannot see (cargo-llvm-cov, the actionlint and
#     Semgrep images) behind a release that is PIN_COOLDOWN_DAYS old
#
# The issue names runs and pull requests, never a vulnerability: the repository
# is public, and AGENTS.md keeps unfixed findings out of issues. The run log
# has the detail.
#
# Usage: scripts/watchdog.sh [--dry-run]
#   Needs gh (GH_TOKEN, GH_REPO), jq and curl. --dry-run prints the issue
#   body and touches nothing.

set -euo pipefail

STALE_DAYS=${STALE_DAYS:-10}
EXPIRY_DAYS=${EXPIRY_DAYS:-21}
PIN_COOLDOWN_DAYS=${PIN_COOLDOWN_DAYS:-7}
LABEL=watchdog
TITLE="Watchdog: the pipeline needs attention"
repo=${GH_REPO:?GH_REPO must name the repository}
dry=false
[ "${1:-}" = --dry-run ] && dry=true

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
found="$work/found"   # one problem per line: <key>\t<markdown>
: > "$found"
add() { printf '%s\t%s\n' "$1" "$2" >> "$found"; }

now=$(date -u +%s)
days_ago() { date -u -d "@$(( now - $1 * 86400 ))" +%Y-%m-%dT%H:%M:%SZ; }

# ── Update and release PRs open too long ────────────────────────────────────
# Only the number: GitHub renders the title, and a title is text others wrote.
# Branches of this repository only — a fork can name its branch anything.
# A release PR into `main` should merge within the hour, and so should the
# housekeeping PR a release opens into `dev`, which carries auto-merge; two days
# means their checks failed. The housekeeping PR after v1.1.7 (#183) sat
# blocked for three days on a hung advisory fetch before anyone looked.
gh pr list --repo "$repo" --state open --limit 100 \
    --json number,headRefName,baseRefName,createdAt,isCrossRepository \
  | jq -r --arg stale "$(days_ago "$STALE_DAYS")" --arg release "$(days_ago 2)" '
      .[] | select(.isCrossRepository | not)
          | if (.headRefName | startswith("release/")) and .baseRefName == "main"
              then select(.createdAt < $release) | "release\t\(.number)\t\(.createdAt[:10])"
            elif (.headRefName | startswith("release/")) and .baseRefName == "dev"
              then select(.createdAt < $release) | "housekeeping\t\(.number)\t\(.createdAt[:10])"
            elif (.headRefName | startswith("dependabot/")) or .headRefName == "maintenance/lockfile"
              then select(.createdAt < $stale) | "update\t\(.number)\t\(.createdAt[:10])"
            else empty end' \
  | while IFS=$'\t' read -r kind number since; do
      if [ "$kind" = release ]; then
        add "pr-$number" "Release PR #$number has been open since $since — its checks probably failed."
      elif [ "$kind" = housekeeping ]; then
        add "pr-$number" "Housekeeping PR #$number into dev has been open since $since — its checks probably failed."
      else
        add "pr-$number" "Update PR #$number has been open since $since."
      fi
    done

# Every workflow GitHub knows, with its state. Read first and without a
# fallback: a failing API call must fail the run, not read as "all clear".
gh api "repos/$repo/actions/workflows" --paginate \
    --jq '.workflows[] | "\(.path)\t\(.state)"' > "$work/workflow-states"
cut -f1 "$work/workflow-states" > "$work/workflows"

# ── Newest run of a workflow ────────────────────────────────────────────────
# Prints "<conclusion>\t<url>\t<date>" for the newest completed run matching
# the jq filter, or nothing if there is none. A workflow GitHub does not know
# yet — one not on `main` — is skipped rather than an error.
newest() {
  local workflow=$1 filter=$2; shift 2
  grep -qxF ".github/workflows/$workflow" "$work/workflows" || return 0
  gh run list --repo "$repo" --workflow "$workflow" --limit 30 "$@" \
      --json status,conclusion,event,url,createdAt \
    | jq -r "map(select(.status == \"completed\") | select($filter))[0]
             // empty | \"\(.conclusion)\t\(.url)\t\(.createdAt[:10])\""
}

# CI and Security on the two protected branches. A pull request run is not the
# branch's state, so only push and dispatch count.
for branch in dev main; do
  for workflow in ci.yml security.yml; do
    newest "$workflow" '.event == "push" or .event == "workflow_dispatch"' --branch "$branch" \
      | while IFS=$'\t' read -r conclusion url date; do
          case $conclusion in
            # A cancelled push run was superseded by a newer push.
            success|skipped|neutral|cancelled) ;;
            *) add "red-$branch-$workflow" "\`$workflow\` on \`$branch\` is **$conclusion** — [run from $date]($url)." ;;
          esac
        done
  done
done

# Scheduled and release workflows: their newest run, whatever started it.
for workflow in advisories.yml image-scan.yml lockfile-maintenance.yml dev-catchup.yml \
                release.yml release-dispatch.yml; do
  newest "$workflow" 'true' \
    | while IFS=$'\t' read -r conclusion url date; do
        case $conclusion in
          failure|timed_out|startup_failure)
            add "failed-$workflow" "\`$workflow\` failed — [run from $date]($url)." ;;
        esac
      done
done

# ── Workflows GitHub switched off ───────────────────────────────────────────
# For inactivity only: a workflow disabled by hand was disabled on purpose.
awk -F'\t' '$2 == "disabled_inactivity"' "$work/workflow-states" \
  | while IFS=$'\t' read -r path state; do
      add "disabled-$path" "\`$path\` is **$state** — re-enable it on the Actions tab."
    done

# ── Suppressions close to their expiry, on `dev` ────────────────────────────
limit=$(date -u -d "@$(( now + EXPIRY_DAYS * 86400 ))" +%Y%m%d)
for file in deny.toml .trivyignore.yaml; do
  gh api "repos/$repo/contents/$file?ref=dev" -H 'Accept: application/vnd.github.raw' \
    > "$work/$file" 2>/dev/null || { add "unreadable-$file" "\`$file\` on \`dev\` could not be read."; continue; }
  # No dated entry left is the goal, not an error: grep's "no match" (1)
  # passes, a real failure (2) still stops the script.
  { grep -oE '(expires|expired_at:) *[0-9]{4}-[0-9]{2}-[0-9]{2}' "$work/$file" || [ $? -eq 1 ]; } \
    | grep -oE '[0-9]{4}-[0-9]{2}-[0-9]{2}' | sort -u \
    | while read -r date; do
        if [ "${date//-/}" -le "$limit" ]; then
          add "expiry-$file-$date" "A suppression in \`$file\` expires on **$date** — recheck it (the \`suppression-steward\` agent does), then delete, bump or extend."
        fi
      done
done

# ── Tool pins Dependabot cannot see, on `dev` ───────────────────────────────
# Dependabot reads `uses:` lines and Dockerfile `FROM`s. It does not read a
# `cargo install --version`, a `docker run` image or a `container:` image, so
# those pins sat still while everything around them moved: on 2026-12-21
# cargo-llvm-cov and the Semgrep image were each a release behind, and nothing
# said so. Each is compared here with its newest release, once that release
# is PIN_COOLDOWN_DAYS old — the same caution as the dependency cooldown.
#
# The answers come from crates.io, GitHub and Docker Hub. Only a value that
# matches a strict pattern is used or printed. A lookup that fails is a
# warning in the run log, not an issue line: an outage of someone else's API
# is nothing the maintainer has to do.
ua="$repo watchdog (https://github.com/$repo)"
pin_since=$(days_ago "$PIN_COOLDOWN_DAYS")
semver='^[0-9]+\.[0-9]+\.[0-9]+$'
skip() { echo "::warning::Could not look up the newest $1; its pin was not checked today."; }

for file in ci.yml release.yml security.yml; do
  gh api "repos/$repo/contents/.github/workflows/$file?ref=dev" -H 'Accept: application/vnd.github.raw' \
    > "$work/pin-$file" 2>/dev/null \
    || { add "unreadable-$file" "\`.github/workflows/$file\` on \`dev\` could not be read."; : > "$work/pin-$file"; }
done

# cargo-llvm-cov: the install line and the cache key in ci.yml and release.yml
# must agree — a key left behind restores the old binary.
llvm=$({ grep -ohE 'cargo-llvm-cov(-\$\{\{ runner\.os \}\}-| --version )[0-9]+\.[0-9]+\.[0-9]+' \
           "$work/pin-ci.yml" "$work/pin-release.yml" || [ $? -eq 1 ]; } \
         | grep -oE '[0-9]+\.[0-9]+\.[0-9]+$' | sort -u | tr '\n' ' ' | sed 's/ $//')
if [[ $llvm == *" "* ]]; then
  add "pin-llvm-cov-disagree" "The \`cargo-llvm-cov\` pins in \`ci.yml\` and \`release.yml\` disagree ($llvm) — install line and cache \`key:\` must name the same version."
elif [ -n "$llvm" ]; then
  if crate=$(curl -fsS --max-time 30 -A "$ua" https://crates.io/api/v1/crates/cargo-llvm-cov) \
     && latest=$(jq -r '.crate.max_stable_version // empty' <<< "$crate") \
     && [[ $latest =~ $semver ]]; then
    out=$(jq -r --arg v "$latest" '.versions[] | select(.num == $v) | .created_at' <<< "$crate")
    if [ "$latest" != "$llvm" ] && [[ $out < $pin_since ]]; then
      add "pin-llvm-cov-$latest" "\`cargo-llvm-cov\` is pinned at $llvm; $latest is out since ${out:0:10}. Bump the \`--version\` and the cache \`key:\` in \`ci.yml\` and \`release.yml\` together."
    fi
  else
    skip cargo-llvm-cov
  fi
fi

# actionlint: the image tag in security.yml against the newest GitHub release.
pinned=$({ grep -oE 'rhysd/actionlint:[0-9]+\.[0-9]+\.[0-9]+@' "$work/pin-security.yml" || [ $? -eq 1 ]; } \
          | sed -n '1{s/.*://;s/@$//;p;}')
if [ -n "$pinned" ]; then
  if release=$(gh api repos/rhysd/actionlint/releases/latest --jq '"\(.tag_name)\t\(.published_at)"') \
     && IFS=$'\t' read -r latest out <<< "$release" && latest=${latest#v} \
     && [[ $latest =~ $semver ]]; then
    if [ "$latest" != "$pinned" ] && [[ $out < $pin_since ]]; then
      add "pin-actionlint-$latest" "The actionlint image in \`security.yml\` is $pinned; $latest is out since ${out:0:10}. Pin the new tag with its digest."
    fi
  else
    skip actionlint
  fi
fi

# Semgrep: the pinned digest against the one `latest` points to. Not the
# newest tag — Semgrep publishes releases before promoting them to `latest`.
pinned=$({ grep -oE 'semgrep/semgrep:[0-9]+\.[0-9]+\.[0-9]+@sha256:[0-9a-f]{64}' "$work/pin-security.yml" || [ $? -eq 1 ]; } \
          | sed -n '1p')
if [ -n "$pinned" ]; then
  hub=https://hub.docker.com/v2/repositories/semgrep/semgrep/tags
  if tag=$(curl -fsS --max-time 30 -A "$ua" "$hub/latest") \
     && digest=$(jq -r '.digest // empty' <<< "$tag") && out=$(jq -r '.last_updated // empty' <<< "$tag") \
     && [[ $digest =~ ^sha256:[0-9a-f]{64}$ ]]; then
    if [ "$digest" != "${pinned#*@}" ] && [[ $out < $pin_since ]]; then
      # Which version `latest` is, for the message; the digest is what counts.
      latest=$(curl -fsS --max-time 30 -A "$ua" "$hub?page_size=50&ordering=last_updated" \
                 | jq -r --arg d "$digest" '[.results[] | select(.digest == $d) | .name][]' \
                 | grep -E "$semver" | sed -n '1p' || true)
      pinned=${pinned#*:}
      add "pin-semgrep-${digest:7:12}" "The Semgrep image in \`security.yml\` is ${pinned%@*}; \`latest\` points to ${latest:-a newer image} since ${out:0:10}. Pin that tag with its multi-arch digest."
    fi
  else
    skip semgrep
  fi
fi

# ── The issue ───────────────────────────────────────────────────────────────
sort -u -o "$found" "$found"
keys=$(cut -f1 "$found" | tr '\n' ' ')
{
  echo "Kept by \`.github/workflows/watchdog.yml\`, which runs daily: updated in place, commented on when something new appears, and closed when everything is clear."
  echo
  cut -f2- "$found" | sed 's/^/- [ ] /'
  echo
  echo "Checked $(date -u +%Y-%m-%d). Details are in the linked runs, not here — the repository is public."
  echo
  echo "<!-- watchdog-keys: $keys-->"
} > "$work/body.md"

if $dry; then
  cat "$work/body.md"
  exit 0
fi

issue=$(gh issue list --repo "$repo" --label "$LABEL" --state open --json number --jq '.[0].number // empty')

if [ ! -s "$found" ]; then
  if [ -n "$issue" ]; then
    gh issue close "$issue" --repo "$repo" --comment "All clear on $(date -u +%Y-%m-%d)."
  fi
  echo "All clear."
  exit 0
fi

if [ -z "$issue" ]; then
  gh label create "$LABEL" --repo "$repo" --force --color B60205 \
    --description "Opened and closed by watchdog.yml" > /dev/null
  gh issue create --repo "$repo" --title "$TITLE" --label "$LABEL" \
    --assignee "${GITHUB_REPOSITORY_OWNER:?}" --body-file "$work/body.md"
  exit 0
fi

# An edit notifies nobody, so a problem that was not there yesterday gets a
# comment as well.
# A failed read stops the script rather than making every key look new.
body=$(gh issue view "$issue" --repo "$repo" --json body --jq .body)
old=$(grep -oE 'watchdog-keys: [^>]*' <<< "$body" | cut -d' ' -f2- | tr ' ' '\n' | sed '/^-*$/d' || true)
new=$(comm -13 <(printf '%s\n' "$old" | sort -u) <(cut -f1 "$found") | sed '/^$/d')
gh issue edit "$issue" --repo "$repo" --body-file "$work/body.md" > /dev/null
if [ -n "$new" ]; then
  {
    echo "New since the last check:"
    echo
    awk -F'\t' 'NR == FNR { k[$0]; next } ($1 in k) { print "- " $2 }' <(printf '%s\n' "$new") "$found"
  } > "$work/comment.md"
  gh issue comment "$issue" --repo "$repo" --body-file "$work/comment.md"
fi
echo "Issue #$issue updated."

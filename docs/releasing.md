# Releasing

The **only manual decision is the version number.** Everything else — validation,
the multi-arch image on DockerHub and ghcr.io, the git tag, the GitHub Release,
and reopening the changelog for the next cycle — is automated.

You never edit `main` or a tag by hand, and no bot ever pushes to `main` or `dev`.

There are two ways to cut a release — a **one-click action** (recommended) and
the **manual PR flow**. Both end up in the same place.

---

## One-click release (recommended)

Run the **Release (dispatch)** workflow and pick the bump type — that's it.

1. GitHub → **Actions** → **Release (dispatch)** → **Run workflow**.
2. Choose **`bump`**: `patch`, `minor`, or `major`. Run it on **`main`** — the
   default in the dialog. It releases `dev` either way, because it checks `dev`
   out itself; the branch only decides which copy of the workflow runs, and the
   `release` environment that holds the release app's key admits `main` and
   `v*.*.*` tags, not `dev`. Started on `dev`, it fails when it mints the app
   token, because the key is not there.

The workflow (owner-only) then:
- bumps the higher of the top changelog version and the highest release tag
  by SemVer precedence (`patch` `0.1.0 → 0.1.1`,
  `minor` `→ 0.2.0`, `major` `→ 1.0.0`),
- stamps `## [Unreleased]` in `CHANGELOG.md` as `## [X.Y.Z] - <today>`, updates
  the links, and bumps `Cargo.toml`,
- opens an **auto-merging PR into `main`**.

Once the PR's checks pass it merges, and the rest is identical to the manual
flow below (image → tag → GitHub Release → dev reopened). You don't touch the
version number at all.

> It refuses to run if `## [Unreleased]` is empty (nothing to release) or if the
> computed tag already exists. Only the **repository owner** can run it by hand.

**Without you.** The same workflow runs every Friday on a schedule and releases
a **patch** by itself when `scripts/auto-release-check.sh` finds that, since the
last tag, `Cargo.lock`, the Dockerfile's `FROM` lines or `binary-pins.env` changed on `dev` and
nothing else that ships did — only the changelog, docs, `.github/`, `.claude/`
and `scripts/` may ride along — that no release PR is open and `main` is the
last tag's commit, and that CI and Security are green for `dev`'s head commit. It writes the `Dependencies updated` changelog entry
itself, listing the crates and base images that moved. Anything else on `dev`
waits for a release you start, and the run log says what it waited for. A
failure on the way is reported by `watchdog.yml`.

**Without you, sooner.** When `dev` fixes a vulnerability that the published
release still has, `security-release.yml` starts the same patch release at once
instead of on Friday, under the same conditions. A finished but unreleased
feature on `dev` holds it, and the watchdog says so.

---

## Manual release (`dev → main`)

```
1. On dev:  ## [Unreleased]   →   ## [X.Y.Z] - YYYY-MM-DD   (in CHANGELOG.md)
2. Open a PR  dev → main       (the version gate validates X.Y.Z before merge)
3. Merge it.                   (everything below happens automatically)
```

---

## Step by step (manual flow)

### 1. Pick the version and update the changelog (on `dev`)

Decide `X.Y.Z` per [SemVer](https://semver.org):

- **patch** (`0.1.0 → 0.1.1`) — bug fixes only
- **minor** (`0.1.0 → 0.2.0`) — new features, backwards-compatible
- **major** (`0.9.0 → 1.0.0`) — breaking changes

In `CHANGELOG.md`, rename the top `## [Unreleased]` heading to the release
heading, keeping the accumulated entries under it:

```diff
- ## [Unreleased]
+ ## [0.2.0] - 2026-08-01
```

Get that change onto `dev` the normal way (a `feature/*` or `chore/*` PR, or as
part of the release PR itself). The version **must** be:

- **valid SemVer** without build metadata, short enough for the image tag
  including its `-dev` suffix (128 characters total),
- **strictly greater** than every release tag by SemVer precedence, and
- **equal to `[workspace.package].version` in `Cargo.toml`** — the image is
  tagged from the changelog, the binary reports the manifest, and a release that
  stamps one without the other ships an image whose `--version` contradicts its
  tag. Both release paths write them together via
  `scripts/set-workspace-version.sh`; the gate is what makes that a rule.

### 2. Open the release PR: `dev → main`

```bash
gh pr create --base main --head dev --title "release: v0.2.0"
```

The **version gate** runs on this PR and **blocks the merge** if the version is
invalid or not greater than all release tags — so a typo or a forgotten bump fails
here, before anything ships. All the usual gates (fmt, clippy, tests,
cargo-deny, coverage, Trivy, integration) run too.

### 3. Merge

Merge the PR once it's green. That's the last thing you do by hand.

---

## What happens after the merge

```
merge dev → main
      │
      ▼
ci.yml (main push)                          → DockerHub  :latest  :0.2.0
      ├─ builds nothing new — tags the already-scanned digests
      ├─ mirrors the exact image to ghcr.io → ghcr.io/.../huginn :latest :0.2.0
      └─ creates the git tag as the release
         app, annotated with the digest     → v0.2.0
                                                 │
                                                 ▼ (tag push — ci.yml ignores it)
release.yml
      ├─ checks the tag's digest still matches what :0.2.0 resolves to
      ├─ re-runs the full test suite with coverage on the tagged commit
      ├─ GitHub Release v0.2.0
      │    • notes: CHANGELOG section + container-image pull commands and
      │      manifest digest + test summary
      │    • attaches test-report.md and huginn-0.2.0.cdx.json (SBOM)
      └─ if the tag still heads main, opens a PR into dev that:
           • reopens a fresh ## [Unreleased]
           • fixes the compare links
           • bumps the workspace version (Cargo.toml AND Cargo.lock) to 0.2.0
```

- The published image is **byte-identical** to the one that was scanned and
  integration-tested — it is never rebuilt for publishing. `ci.yml` does not run
  on tags, so the tag it creates cannot start a second build; before v0.3.0 it
  did, and `:0.3.0` ended up pointing at a rebuild that the release notes and
  SBOM did not describe.
- `0.x` versions and any pre-release (`-rc.1`, `-beta`, …) are flagged as a
  **pre-release** on GitHub.
- Only the tag at the tip of `main` can start housekeeping. The resulting
  PR into `dev` **auto-merges** once its checks pass.
- **If `prepare-dev` fails, the release itself is complete** — only the
  back-merge into `dev` is outstanding, and the job's error says whether it was
  a conflict. Do it by hand, the same way: branch from `dev` with a `chore/`
  prefix, `git merge origin/main` (resolve if needed), then
  `git show origin/main:CHANGELOG.md > released.md` and
  `bash scripts/reopen-changelog.sh <x.y.z> released.md` (a file, not `<(…)`:
  the script reads it twice), delete `released.md`, repoint the compare links,
  and open the PR. **Merge it with a merge commit**,
  not a squash: the ancestry is the point. A failed run cannot be re-run after
  30 days, which is how v1.1.0's back-merge came to be done this way.
- The Release ships with proof of what was tested: `test-report.md`
  (per-suite results + coverage, built by `scripts/test-report.sh`) is attached
  as an asset, and the notes carry a compact test summary plus the image
  digests. The SBOM is generated from the **digest**, not from `:x.y.z`, so the
  document names bytes rather than a mutable pointer to them.
- **A digest mismatch stops the release.** If `:x.y.z` no longer resolves to the
  digest recorded in the tag, something republished it and the notes would be
  describing an image nobody gated — `release.yml` fails instead. (Tags from
  before the annotation existed, up to and including `v0.3.0`, warn rather than
  fail: there is nothing recorded to compare against.)

---

## Verify a release

```bash
# Image is on both registries, multi-arch (two entries), same digests:
docker buildx imagetools inspect docker.io/jschnabel/huginn:0.2.0
docker buildx imagetools inspect ghcr.io/joshua-schnabel/huginn:0.2.0

# Tag and GitHub Release exist (notes include images + test summary):
git ls-remote --tags origin v0.2.0
gh release view v0.2.0

# The image carries build provenance from this repository:
gh attestation verify oci://docker.io/<user>/huginn:0.2.0 --repo joshua-schnabel/huginn.io

# The test report and the SBOM are attached:
gh release download v0.2.0 --pattern test-report.md --output -
gh release view v0.2.0 --json assets --jq '.assets[].name'

# dev was reopened for the next cycle (fresh Unreleased + Cargo bump):
gh pr list --base dev --search "prepare next cycle"
```

---

## Rules and gotchas

- **Don't hand-push `v*` tags.** Tags are created only by the pipeline after
  every gate passes. A manually pushed tag would create a Release with an image
  that skipped the gates.
- **The version lives in `CHANGELOG.md` and nowhere else you touch.** The
  version gate validates it, and the housekeeping PR bumps the workspace version
  to match — `Cargo.toml` *and* `Cargo.lock`, through
  `scripts/set-workspace-version.sh`, because every CI job runs `--locked` and a
  manifest the lock file does not know fails before a test runs. Never edit
  either by hand.
- **First release ever:** with no existing tag, the gate only checks that the
  version is valid SemVer (there's nothing to be "greater than").
- Once the tag exists, a full rerun of the same `main` push fails the
  strict successor check. Use the release workflow to finish publication.

- **A partial release can be finished, not re-cut.** `release.yml` has a
  `workflow_dispatch` entry point taking an existing tag. Historical tags can
  finish publication without changing `dev`. That is the way back
  in when the tag was pushed by `GITHUB_TOKEN` (which starts no workflow) or when
  a run failed halfway. See [`ci-cd.md`](ci-cd.md#driving-releaseyml-by-hand).

## Related

- [`ci-cd.md`](ci-cd.md) — the pipeline and the secrets a release depends on
- [`workflows.md`](workflows.md) — `release.yml` and `release-dispatch.yml` job by job
- [`versioning.md`](versioning.md) — what the number you pick promises

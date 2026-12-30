# Workflows

A map of every workflow in `.github/workflows/`, written for both humans and AI
agents. Each entry says **when it runs**, **what it does**, and the **gotchas**.
The pipeline's rationale is [`ci-cd.md`](ci-cd.md); cutting a release is
[`releasing.md`](releasing.md).

## Overview

| Workflow | Trigger | Purpose |
|---|---|---|
| `ci.yml` | every PR · push to `dev`/`main` · manual (publishes on `dev`, or a test image of a work branch on request) | Quality gates, build-once image, publish to Docker Hub + ghcr |
| `security.yml` | every PR · every push · manual | ShellCheck, actionlint, Semgrep SAST |
| `advisories.yml` | daily · manual | `cargo deny check advisories` against `dev` and `main`, pushed to or not |
| `image-scan.yml` | daily · manual | Trivy on the published `:latest` and `:dev`, pushed to or not |
| `watchdog.yml` | daily · manual | One issue for everything that needs the maintainer; closed when all is clear |
| `auto-pr.yml` | push to any non-protected branch | Delete mis-named branches |
| `dependabot-auto-merge.yml` | Dependabot PRs | Retarget security updates onto `dev`; auto-merge patch and minor bumps at least 48 hours old; assign the rest to the maintainer |
| `lockfile-maintenance.yml` | weekly · manual | Full `cargo update` against `dev` to releases at least 48 hours old, held to the MSRV floor, as one signed, auto-merging PR |
| `security-updates.yml` | every 12 hours · manual | A signed, auto-merging PR that moves only what a known vulnerability affects |
| `security-release.yml` | from `dev-catchup.yml` · every 12 hours · manual | A patch release as soon as `dev` fixes a vulnerability the published release has |
| `tool-pins.yml` | weekly · manual | Moves the tool pins Dependabot cannot see (`.github/tool-pins.env`) to their newest settled release, as one signed PR the maintainer merges |
| `release.yml` | `v*.*.*` tag push · manual | GitHub Release, SBOM, test report, housekeeping PR |
| `release-dispatch.yml` | manual, owner-only · weekly · from `security-release.yml` | One-click release: pick patch/minor/major; on its own, a patch when only dependencies moved |
| `dev-catchup.yml` | hourly · manual | Start CI and Security on `dev` for a commit no push started them for; look again at an update that was too young; start `security-release.yml` |

Dependency updates are configured in `.github/dependabot.yml` — one grouped PR
of patch and minor bumps per ecosystem (two for github-actions: GitHub's own
and everyone else's) and one PR per major, all targeting `dev`. That is
Dependabot config, not a workflow. It covers direct crates only; the transitive
ones are `lockfile-maintenance.yml`'s, and the tools the workflows run outside
`uses:` are `tool-pins.yml`'s.

## `ci.yml` — quality gates and publish

**Runs on** every pull request and pushes to `dev`/`main` — **not** on tags —
and on `workflow_dispatch`, which publishes like a push only on `dev`
([`dev-catchup.yml`](#dev-catchupyml--runs-the-merge-did-not-start) uses it).
Started by hand on a `feature/`, `fix/` or `chore/` branch with `image: true`,
it also publishes a test image to ghcr.io only, tagged
`<version>-<branch>-<hash>` (job `branch-image`): a feature reaches `dev` only
when it is finished, and this is how to try it out before. That job has no
environment and only the run's own token, and the image has no provenance — it
is not a release.

That exclusion is load-bearing. The pipeline creates the release tag as its
final act, so a `v*.*.*` trigger here meant every release built twice: the tag started
this workflow again, and its `publish` re-pointed `:x.y.z` at the second build
while `release.yml` was already describing the first. v0.3.0 shipped that way.
The release tag is this pipeline's output, never an entry into it.

Each job has one responsibility, and the pipeline runs in three stages —
**Source**, **Image**, **Release** — separated by the two fan-in gates below.
Job display names carry the stage as a prefix; the gates themselves do not, and
must not (they are the required checks). `needs` orders everything.

1. **`check`** — `cargo fmt --check` and `cargo clippy -D warnings -W deprecated`:
   every warning fails it except a deprecation, which a dependency update can
   bring without the code changing. Then `cargo lint-code`: no `unwrap()`,
   `expect()`, `panic!` or `unsafe` outside tests, unless an
   `#[expect(…, reason = "…")]` at the statement argues it.
2. **`test`** — `cargo test --all --locked` on stable **and** beta. Beta is a
   non-blocking canary (`continue-on-error`): it warns of an upcoming toolchain
   break without gating a merge.
3. **`supply-chain`** — `cargo deny check`: advisories, licences, banned crates,
   registry sources. Before it, `Check suppression expiries` flags a `deny.toml`
   ignore entry whose `expires <YYYY-MM-DD>` has passed: cargo-deny accepts only
   `id` and `reason` on an entry, so the date lives in the reason and is
   enforced here, or it would be decoration.
   **Two gate modes**, shared with `scan`. Into `dev` — a pull request, a push,
   a dispatch — the job *compares*: `scripts/deny-new-advisories.sh` runs the
   advisory check on this tree and on its base (`HEAD^1`, the base branch's tip
   in a pull request's merge commit) and fails only on an advisory the base
   does not have; an expired suppression is a warning. Everywhere else, the
   release into `main` above all, it is **strict**: any advisory and any expiry
   fails. Bans, licences and sources block in both modes. The reason is the
   deadlock it ends: an advisory against a crate `dev` already carried failed
   every pull request, the update that would fix it included — `h2` in the
   autumn of 2026, `chrono` and `url` in November held every update off `dev`
   for weeks. What is already on `dev` is reported by `advisories.yml`.
   The blocking advisories checks — the strict one here,
   `deny-new-advisories.sh`, `advisories.yml`'s and the scan in
   `security-updates.yml` (`scripts/security-findings.sh`) — run through
   `scripts/cargo-deny-retry.sh`: cargo-deny fetches the advisory database
   first, and that fetch hung for five minutes twice in December 2026. An
   attempt that runs past two minutes is stopped and started again, up to
   three times; any other failure is returned at once.
4. **`msrv`** — `cargo check --workspace --all-targets --locked` on exactly the
   toolchain `rust-version` in `Cargo.toml` names, read from the file rather than
   repeated in the workflow. Nothing else builds on the floor: `test` runs
   floating stable and beta, and the image's builder sits above it by design.
   Under edition 2021 Cargo does not refuse a dependency that needs more, so
   without this job the floor is an untested claim — a routine `cargo update` on
   2026-10-29 would have pulled in a `uuid` one minor above it with every other
   check green. Red is a decision, not a defect: pin the dependency back with
   `cargo update -p <crate> --precise <version>`, or raise the floor, which
   `versioning.md` allows in a minor release.
5. **`coverage`** — `cargo llvm-cov --fail-under-lines <floor>`, **workspace-aggregate
   line** coverage, not per-file and not regions. Uploads `lcov.info` and writes
   the percentage into the job summary, computed from the file's `LF`/`LH`
   records. The `cargo-llvm-cov` binary is pinned in `.github/tool-pins.env`
   and cached under its version; `cargo-deny` is
   deliberately left on the latest release so it keeps picking up new advisory
   classes. Depends on `check`, **not** on `test`, so it runs alongside the two
   toolchain legs: it runs the whole suite itself under instrumentation, so
   waiting for `test` added no confidence — only a full suite's duration on the
   critical path, part of it spent on the beta leg, which cannot block anything.
6. **`version-gate`** — the top `CHANGELOG.md` version must be valid SemVer,
   must match `[workspace.package].version` in `Cargo.toml`, and must be
   strictly greater than every `v*` tag by SemVer precedence. The gate and
   both release paths use `scripts/release-version.py`. New versions must also
   fit the registry tag format, including the `-dev` suffix. The gate applies in a release
   context (a PR whose base is `main`, or a push to `main`) and is a no-op pass
   otherwise. It must always *run* rather than skip: `source-gate` counts
   anything that is not `success` as a failure, so a skip here would fail the
   gate and take `build` with it. Being in that gate is also what makes an
   invalid release version fail before the expensive image build. The
   `Cargo.toml` check exists because the image is tagged from the changelog
   while the binary reports its manifest version — without it a half-stamped
   release branch ships `huginn:0.4.0` that says `0.3.0` when asked.
7. **`build`** (matrix, per architecture, **native** runner) — builds the image
   exactly once into `image.tar` and uploads it as an artefact. Native runners
   replaced QEMU, which had made the arm64 build the pipeline's dominant cost.
8. **`scan`** (matrix) — Trivy against that artefact: a full SARIF pass to the
   Security tab, a blocking pass on fixable CRITICAL/HIGH reading
   `.trivyignore.yaml`, and a CycloneDX SBOM kept for 90 days. Never rebuilds.
   The blocking pass follows `supply-chain`'s gate mode: into `dev`, the same
   scan of the published `:dev` (read from ghcr.io, per platform) is the base,
   and `scripts/trivy-new-findings.sh` fails only on what the new image adds —
   so a CVE in a distroless base upstream has not rebuilt no longer stops every
   crate bump. If the base scan fails, everything counts as new. Trivy drops an
   expired suppression on both sides, so an expiry warns on `dev` and blocks
   the release into `main`.
9. **`integration`** (matrix, native runner) — `docker load` plus
   `docker compose --no-build`, then `scripts/integration-test.sh` against the
   loaded image.
10. **`source-gate`** and **`image-gate`** — the two jobs the branch ruleset
   actually names, and the boundaries between the stages. Each depends on a
   group of the jobs above and fails if any of them did not report `success`;
   neither runs a build or a test of its own. Each also writes its members and
   their results as a table to the run summary, before deciding — so a failing
   stage still says which member failed, on the page somebody actually reads.
   They exist because a check that is not in the required set is only an
   *indicator*: it goes visibly red and blocks nobody, which is the state
   `ShellCheck` and `Actionlint` were in for several releases. Requiring a
   fan-in job instead makes coverage follow `needs`, which this file has to
   maintain anyway to order itself — and since `build` and `push` depend on
   their gate rather than re-listing its members, each stage's membership is
   written down exactly once. Both carry `if: always()`, and that is
   load-bearing twice over: without it a gate whose dependency failed would be
   *skipped*, GitHub counts a skipped required check as satisfied — green in
   exactly the case it exists for — and a gate that can be skipped would be an
   unreliable thing for `build` to depend on. `push` and `publish` are
   deliberately not in either gate, because a `push`-only job reports `skipped`
   on a pull request.
11. **`push`** (matrix, `if: push`) — needs `image-gate`, so it sees the scanned
    *and* integration-tested bytes and nothing else; skopeo copies the tarball
    to a staging tag by digest and records the digest. Skipped on PRs, so
    registry credentials are never reachable there. Its `if:` narrows the job to
    push events without loosening the dependency — an `if:` carrying no status
    function leaves the implicit `success()` on `needs` in place.
12. **`publish`** (`if: push`, environment `registry`) — assembles the
    multi-arch manifest from the digests — after checking there are exactly two
    and each file name is a bare sha256 digest — mirrors it to ghcr with
    `skopeo copy --all` and deletes the staging tags. It publishes **no new
    bytes**, and hands the version, the manifest digest and whether a new tag is
    due to the next job.
13. **`attest`** (`if: push`; `id-token: write`, `attestations: write`) — has
    GitHub sign SLSA build provenance for the manifest digest `publish`
    produced, with `actions/attest-build-provenance` and nothing else: no
    checkout, no secret. A job of its own so that the OIDC token that signs
    attestations is out of reach of `publish`'s third-party actions. `tag`
    needs it, so no release is tagged without provenance. Check an image with
    `gh attestation verify oci://docker.io/<user>/huginn:<version> --repo <owner>/huginn.io`.
14. **`tag`** (`main` only, and only for a version not yet tagged; environment
    `release-tag`) — mints a one-hour token of the release app, checks out with
    it, and pushes the git tag `vX.Y.Z`, **annotated with the manifest digest**.
    The annotation is what lets `release.yml` prove which build it is
    describing — see its "Resolve and verify the released image digest" step.

**Gotchas**

- The tag push is a job of its own so that it can have an environment of its
  own: `release-tag` holds the release app's key and admits only `main`, which
  is what lets a tag ruleset admit that app alone to create `v*` tags. Before,
  `publish` pushed it with `RELEASE_PAT`, which acts as the maintainer.
- In `tag`, only `actions/checkout` runs between minting the token and the
  push. `publish` checks out once, credential-free; one credentialed checkout
  there had put the token within reach of four third-party actions until F-11 —
  see [`ci-cd.md`](ci-cd.md#what-can-reach-a-credential).
- The app token starts `release.yml`; a tag pushed with `GITHUB_TOKEN` would
  not, because of GitHub's recursion guard. There is no fallback: without the
  app, `tag` fails rather than push a tag that silently starts nothing.
- `tag` itself holds `contents: read`; the write comes from the app token, which
  is minted with `contents: write` alone. `publish` needs no repository write at
  all any more.

## `security.yml` — ShellCheck, actionlint, Semgrep

**Runs on** every PR and every push, and on `workflow_dispatch`. It needs no build, so feedback arrives on
feature branches before a PR exists.

- **`shellcheck`** — `shellcheck --severity=warning scripts/*.sh`. Semgrep has no
  registry ruleset for shell (`p/bash` and `p/shell` are both 404), and the
  scripts here drive the integration suite, the release version stamp and the
  release test report.
- **`actionlint`** — catches what YAML validity cannot: an unknown `uses:` input,
  a bad `needs`, a shell error inside a `run:` block. It also shellchecks those
  `run:` blocks, which is the half ShellCheck above does not cover.
- **`semgrep`** — a full pass to SARIF that never blocks, then a blocking pass on
  ERROR severity. Rulesets `p/rust` and `p/secrets`.
- **`security-gate`** — the fan-in job the ruleset names, failing if any of the
  three above did not report `success` and writing their results to the run
  summary either way. Same `if: always()` reasoning as `ci.yml`'s two gates,
  though unlike those it orders nothing — nothing follows it in this file, so it
  exists purely to be the required check. This file is where the omission was
  real: all three scanners went red without blocking a merge, and requiring one
  job covers them and whatever is added next.

**Gotchas**

- `security-events: write` is scoped to the `semgrep` job. ShellCheck and
  actionlint only read the tree, and actionlint additionally mounts it into a
  container.
- Findings suppressed by a reviewed in-code `// nosemgrep: <rule>` comment are
  stripped before the SARIF upload. GitHub ignores SARIF's `suppressions`
  property, so they would otherwise stay open in the Security tab forever.
- Both the Semgrep and actionlint images are pinned by tag and digest in
  `.github/tool-pins.env`, read through `scripts/tool-pins.sh`, and run with
  `docker run`; `tool-pins.yml` proposes their bumps. Semgrep used to be the
  job's `container:`, which cannot read a file. Its SARIF now comes out on
  stdout and is written by the runner, so nothing in the workspace is owned by
  the container's user.
- Trivy is **not** here. It lives in `ci.yml`'s `scan` job so it scans the exact
  image that ships; when it was here it built its own image, so the scanned image
  was never the published one.

## `advisories.yml` — the daily advisory scan

**Runs** daily on a schedule, and manually. Checks out `dev` and `main` in two
independent jobs and runs `cargo deny check advisories` against each.

It exists because an advisory is the one verdict that changes about a tree
nobody touched. `ci.yml`'s supply-chain job runs only on a push or a PR, so a
quiet branch is an unmeasured one: `dev` sat still from 2026-08-16, and by
2026-10-25 nine RustSec advisories applied to it without anything having said
so. The first run to notice was a Dependabot PR — which then failed, like every
other PR, on a lockfile it had not caused.

- **`main`** is what the published image was built from: a failure there alone
  is a reason to release.
- **`dev`** is what the next release ships: a failure there is a reason to fix
  before releasing.

Only advisories. Licences, bans and sources move only when the lockfile does,
and `ci.yml` checks them at that moment.

**A red job says what to do.** A `What to do` step runs only on failure, repeats
the check as JSON and writes the run's summary page: a table of every advisory
with its crate, version and cargo-deny's own fix line, then the steps for that
branch. For `dev` that is a ready `cargo update -p …` under the `fallback`
resolver plus the gates to run before the PR, and a note on any crate with no
patched release — replace it, or suppress it under the rules in `deny.toml`.
For `main` it is "fix on `dev` if that is red too, then cut a patch release".
Advisory titles are third-party text, so they reach the summary file only,
never the log, where a line starting with `::` would be a workflow command.

**Gotchas**

- `schedule` always runs the workflow file from the **default branch**, `main`.
  A change to this file takes effect once it has been released, and the job sees
  `dev` only because it checks it out by name.
- GitHub **disables scheduled workflows** in a public repository after 60 days
  without repository activity — exactly the kind of quiet spell this is for. If
  the runs stop, re-enable the workflow on the Actions tab.
- A failed scheduled run notifies whoever last changed the `cron` line, not the
  repository's watchers.
- It reports; it does not block anything. The gate is still `ci.yml`, which will
  fail on the next PR for the same reason — this makes sure you hear first.

## `image-scan.yml` — the daily scan of the published images

**Runs** daily on a schedule, and manually. Trivy against
`ghcr.io/<owner>/huginn:latest` and `:dev`, both platforms, with the verdict of
`ci.yml`'s blocking pass: fixable CRITICAL/HIGH, read with the
`.trivyignore.yaml` of the branch the image came from (`main` for `:latest`).

`ci.yml` scans an image once, when it is built. A CVE published later — or a
fix Debian ships for one, which makes an unfixable finding fixable — went
unseen until the next push happened to scan again. This is `advisories.yml`'s
idea applied to the image.

**Gotchas**

- Read from ghcr.io, the mirror: anonymous, and outside Docker Hub's pull limit.
- A failed vulnerability-DB download gets one retry with ghcr.io first, as in
  `ci.yml`. A finding fails both attempts.
- It opens nothing itself. A red run is what `watchdog.yml` reports.

## `watchdog.yml` — one issue, only when something is wrong

**Runs** daily, after the other scheduled workflows, and manually.
`scripts/watchdog.sh` collects what needs the maintainer and keeps **one issue**
labelled `watchdog`, assigned to the repository owner: created when the first
problem appears, edited in place, commented on when a new one appears (an edit
notifies nobody), and closed with "All clear" when the list is empty.

It reports:

- an update PR — Dependabot's, `maintenance/lockfile` or `maintenance/tool-pins`,
  from this repository,
  not a fork — open longer than ten days, a security update from
  `maintenance/security` open longer than one, and a release PR into `main` or
  the housekeeping PR a release opens into `dev` open longer than two;
- the newest push or dispatch run of `ci.yml` or `security.yml` on `dev` or
  `main` that is not green (a cancelled one was superseded and does not count);
- the newest run of `advisories.yml`, `image-scan.yml`,
  `lockfile-maintenance.yml`, `tool-pins.yml`, `dev-catchup.yml`,
  `security-updates.yml`, `security-release.yml`, `release.yml` or
  `release-dispatch.yml` failed. None of them has two schedules any more, so the
  newest run is the one that counts. The script also names `binary-pins.yml`
  and `maintenance/binary-pins`, which this repository does not have; it skips
  what is not there;
- a workflow GitHub disabled for inactivity — it does that to schedules in a
  public repository after 60 days without activity. One disabled by hand is
  not reported;
- a suppression in `deny.toml` or `.trivyignore.yaml` on `dev` expiring within
  21 days;

Until 2026-12 the only signal was a mail per failed scheduled run, to whoever
last edited its cron line: `advisories.yml` was red 24 days running,
2026-11-18 to 2026-12-11.

**Gotchas**

- The issue names runs and pull requests, **never a vulnerability**. The
  repository is public, and `AGENTS.md` keeps unfixed findings out of issues;
  the linked run has the detail.
- Fail-closed: the workflow list is read first and without a fallback, so an
  API error fails the run instead of reading as "all clear". A workflow not yet
  on `main` is skipped. A failed run comments on the issue, or opens it, with a
  link to itself — a stale issue would otherwise look like a quiet week.
- `scripts/watchdog.sh --dry-run` prints the issue body and touches nothing —
  useful locally with `GH_REPO` set.
- The issue is created with `GITHUB_TOKEN`, so it starts no workflow.
- Only a value matching a strict version, digest or date pattern from those
  three services is used or printed; anything else counts as a failed
  lookup.

## `auto-pr.yml` — branch janitor

**Runs on** a push to any branch except `main`, `dev`, `dependabot/**`,
`release/**` and `maintenance/**`.

- A branch that does not match `feature|fix|chore|docs|test/…` is **deleted**.
  That is the naming enforcement, and all the workflow does.
- It holds `contents: write` and no checkout — the deletion is one `gh api`
  call.

**It no longer opens a draft PR.** That needed "Allow GitHub Actions to create
and approve pull requests", which is off ([`ci-cd.md`](ci-cd.md)), and the PRs
it did open were authored by `github-actions`, so their CI parked on approval
rather than running. Open the PR yourself after the first push.

## `dependabot-auto-merge.yml` — Dependabot policy

**Runs on** `pull_request`, but acts only when the author is `dependabot[bot]`.
Three things in one job on purpose: they act on the same event and each
depends on what the one before did, so separate workflows would race.

### 1. Retarget a security update onto `dev`

`target-branch: dev` in `dependabot.yml` covers **version** updates only.
Security updates ignore it and always open against the **default branch**, and
no setting changes that — the only supported lever is which branch is the
default. That is why this job exists.

Left alone, such a PR merges a lockfile into `main` that `dev` has never seen,
and the next `dev → main` release merge reverts it — silently, because a
reverted dependency bump looks like any other diff. huginn.io#51 was exactly
that.

The job moves the PR's base to `dev` and then asks Dependabot to **recreate**
it. The recreate is the part that matters: Dependabot resolved the manifest
against `main`, so the branch carries `main`'s idea of the lockfile, and against
a `dev` that has moved on that can be a **downgrade** — #51 proposed
`rustls-webpki` 0.103.10 while `dev` already carried 0.103.13. Rebuilding
against the new base fixes that, and if the advisory is already fixed on `dev`
Dependabot closes the PR itself.

A security update is recognised by its **base branch alone**: every ecosystem
sets `target-branch: dev`, so a Dependabot PR against `main` cannot be anything
else. It used to be recognised by a non-empty `ghsa-id` from `fetch-metadata`,
and that never worked — the action fills `ghsa-id` only with `alert-lookup: true`
and a token that can read Dependabot alerts, which `GITHUB_TOKEN` cannot. The
output was always empty, the step always skipped, and huginn.io#111 sat on
`main` for weeks as a result. Do not go back to `ghsa-id` without also giving
the step that token.

### 2. Auto-merge, once the PR is on the right branch

- **Patch and minor** get `gh pr merge --auto --squash`; the merge completes once
  the required checks are green — for **cargo and docker**, and for actions as
  below.
- **Crates** also have to be at least 48 hours old, every one the PR adds to
  `Cargo.lock`, by the date in the crates.io index. Dependabot's `cooldown`
  covers only the version it picks, not the ones Cargo then locks
  (dependabot-core#16428). A PR that is too young is looked at again 48 hours
  later, through `dev-catchup.yml`.
- **Docker bumps are classified from the Dockerfile's diff**, not by
  `fetch-metadata`, which reports `null` or `semver-major` when `FROM` carries a
  tag and a digest — #132 sat green for 26 days that way. Same image and only
  the digest changed is a patch (a rebuilt base); same image, same first number
  and same suffix (`-slim`) is a minor; anything else — another image name such
  as a new Debian release, another suffix, a file besides the Dockerfile, a line
  that does not parse — is left for review. Both `FROM` instructions must have a
  SHA-256 digest, the same optional stage name and no flags. Auto-merge is
  requested only for the commit that triggered the check.
- **GitHub's own actions** (`actions/*`, `github/*`) are auto-merged like crates,
  when every name in `fetch-metadata`'s `dependency-names` is one of them: 48
  hours old, or at once for a critical fix. `dependabot.yml` groups them apart
  from the rest, monthly. Decided on 2026-12-17: their publisher is the platform
  that already holds every secret.
- **Third-party GitHub Actions** updates are never auto-merged, whatever their size. An
  action runs inside the jobs that hold credentials (`push` and `publish` with
  `DOCKERHUB_TOKEN`; `tag`, `prepare-dev` and `release-dispatch` with the release
  app's key, also when `security-release.yml` calls it; the `propose` jobs of
  `lockfile-maintenance`, `security-updates` and `tool-pins` with the maintenance app's); a
  crate or a base image never does. SHA pinning is no defence against a malicious *new*
  release, since Dependabot proposes its SHA, and the cooldown only delays it —
  and what such code does in a job is on record: in March 2025 a compromised
  tj-actions/changed-files dumped every secret of the jobs that ran it into the
  log. Recognised by the branch prefix `dependabot/github_actions/`. The one
  exception is a patch or minor that fixes a known vulnerability, queued once
  it is 48 hours old.
- **`scripts/action-update.sh`** decides both action cases, from the diff and
  GitHub's API: the Advisory Database lists something for the old version and
  nothing for the new one, the release's tag points at the proposed SHA, and
  nothing but `uses:` lines changed. A tag that is not part of an immutable
  release can be moved, so for a third party the 48 hours then also count from
  the PR. The script is read from the base commit, so a PR cannot bring its own.
  An action that was too young is looked at again like a crate, but
  `dev-catchup.yml` starts the PR's CI again first: with every check green `gh`
  would merge directly, and GitHub refuses `GITHUB_TOKEN` a direct merge that
  changes a workflow.
- **Major** bumps are left for review. Each gets a PR of its own, so it does not
  hold back the patch and minor updates of its ecosystem.
- A **just-retargeted** PR is deliberately *not* queued in the same run. The
  guard is `base.ref == 'dev'`, which the event payload still reports as `main`
  at that point; the run that follows the recreate picks it up normally. Seeing
  the rebuilt diff before it merges is the point.

### 3. Assign what is left

A PR that was not queued is assigned to the maintainer, with a comment that
says why: an action update that needs a decision, a major, a security update
younger than 48 hours, or a run that failed. GitHub notifies an assignee. A
routine crate bump or an action that is only too young is not assigned. Only
the newest run of a PR counts, and its first step takes back an auto-merge
enabled for an earlier commit.

**Gotchas**

- `--auto` only *queues* the merge, and does nothing at all unless "Allow
  auto-merge" is enabled on the repository.
- **The merge starts no workflow on `dev`.** GitHub performs it on behalf of the
  token that enabled auto-merge, here `GITHUB_TOKEN` — the only token a
  Dependabot-triggered run gets, since such runs receive no Actions or
  environment secrets — and the recursion guard starts nothing from an event
  that token caused. #127 and #130 landed on `dev` that way with no CI run:
  `:dev` kept the previous build until the next human merge.
  [`dev-catchup.yml`](#dev-catchupyml--runs-the-merge-did-not-start) closes that.
- The retarget cannot loop: the `base.ref == 'main'` condition makes it a no-op
  once the PR has been moved.
- This is a workaround for a platform behaviour, not a fix. Making the
  integration branch the default branch would remove the need for it entirely —
  that trade is in [`ci-cd.md`](ci-cd.md).

## `lockfile-maintenance.yml` — the weekly `cargo update`

**Runs** Mondays and by hand — from `main` only, because its environment allows
nothing else. Two jobs: **`cargo update`** checks out `dev`, installs the
toolchain and runs `scripts/update-lockfile.sh`, with no environment and a
read-only token, and hands `Cargo.lock` and the update log on as an artefact;
**`Open or refresh the PR into dev`**, only when the lockfile changed, takes the
`maintenance` environment and opens one PR into `dev` from
`maintenance/lockfile`, or refreshes the one already open. The second job has
no checkout and no toolchain, so nothing the toolchain action ran shares a
machine with the app's key.

It exists for what Dependabot does not reach. Dependabot's cargo updates cover
direct dependencies only, by decision (`dependabot.yml`, #33/#36), and its
security updates come from the GitHub Advisory Database, which does not carry
every RustSec advisory. On 2026-10-25 nine RustSec advisories applied to `dev`:
four in crates Dependabot never proposes, five it could not see at all. A full
`cargo update` reaches the whole graph, and Cargo resolves it as one — #33's
inconsistent lockfile came from Dependabot's updater, not from Cargo.

1. **Resolve, 48 hours behind and held to the floor.** Cargo passes over
   releases younger than 48 hours, and with
   `CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback` each crate goes to its
   newest release that still builds on `rust-version`. Without the fallback the
   job would lift something above the floor every week and `Source · MSRV`
   would fail on it every week. `scripts/update-lockfile.sh` leaves out a
   locked crate that is younger than 48 hours, because Cargo would otherwise
   downgrade it, and the PR lists every crate the floor held back — the signal
   to consider raising the floor.
2. **Mint a token** from the GitHub App, with `contents` and `pull-requests`
   write on this repository and nothing else. It lives an hour.
3. **Check what it signs.** The commit is made only on top of the current
   `dev`; if `dev` moved in the meantime the run fails, and the next one tries
   again. `Cargo.lock` is parsed as TOML, and every source must be crates.io.
4. **Commit through the Git database API** — blob, tree, commit with `dev` as
   parent, then the branch, in one ref update. Through the API because both
   rulesets require signatures and GitHub signs a commit an app creates there;
   a `git push` would be unsigned. The job reads `verification.verified` back
   and **fails** if it is not `true`, because an unsigned commit opens a PR
   whose checks all pass and whose merge stays blocked with nothing failing.
5. **Open or refresh the PR**, with the update list as its body, and enable
   auto-merge for exactly that commit. GitHub still waits for every required
   check, and the merge is the app's, so it starts CI on `dev`.

**Gotchas**

- **Auto-merged at once, because Cargo already waited.** None of the gates
  recognises a malicious crate that compiles; the 48 hours are the defence, as
  they are for Dependabot's updates. Until Cargo could hold back young releases
  itself, the PR waited three days after it was opened, with a daily job that
  looked at its age; before that it waited for a human and sat for weeks.
- A PR that stays red is rebuilt the next Monday, and the watchdog reports one
  that stays open.
- The token comes from the `maintenance` **environment**, which only `main` may
  use. Scheduled runs always start from the default branch, so that costs
  nothing — but it means the workflow does nothing until it has been released,
  and a manual run must be started on `main`. *Re-run failed jobs* reuses the
  old base commit and fails; start a new run instead. The same holds for
  `security-updates.yml` and `tool-pins.yml`.
- With `GITHUB_TOKEN` instead, the PR would run no checks at all: events it
  creates start no workflow. That is the whole reason for the app.
- `maintenance/lockfile` is in `auto-pr.yml`'s `branches-ignore`. Without that
  entry auto-pr would delete it on sight (it matches no prefix) — and since an
  app token *does* start workflows, it would actually run.
- The branch is rebuilt from current `dev` each week and moved with a force
  update. It is this job's alone; do not push to it by hand.
- `cargo update` resolves and writes the lockfile; it compiles nothing and runs
  no build script, so no crate's code runs in the job that holds the token.

## `security-updates.yml` — repairing what a scan reports

Every 12 hours, and by hand from `main`, it checks `dev`: `Cargo.lock` against
RustSec, the `:dev` image against Trivy's fixable critical and high findings.
Suppressed findings do not count. If a fixed release exists,
`scripts/security-update.sh` moves only the affected crates, or the base image
to the rebuilt digest of the same tag, and nothing else. The PR comes from
`maintenance/security`, is signed like the lockfile's and merges by itself.

- **A fix waits 48 hours, a critical one does not.** Critical is what Trivy or
  the GitHub Advisory Database calls critical. An unknown severity counts as not
  critical; a lookup that fails, fails the run.
- **A fresh release is the second choice.** Also for a critical finding, a
  release older than 48 hours is taken if it fixes it.
- **What it cannot fix it leaves:** no release yet, or one that needs a change
  in `Cargo.toml` or a newer Rust. The daily scans stay red then, and the
  watchdog reports them.
- The base image is found by the tag in front of the digest in the
  `Dockerfile`, which is why Distroless is pinned as `latest@sha256:…`. GCR
  reports no tag push time, so only a critical finding moves that pin by
  itself; anything else is the maintainer's, through Dependabot.
- The job that scans and resolves has no key; the job that signs compares the
  `Dockerfile`, `Cargo.lock` and `binary-pins.env` with `dev` first and refuses
  anything but another digest of the same image tag and crates from crates.io.
  `binary-pins.env` is empty here: the image downloads no program.

## `security-release.yml` — not waiting for Friday

Compares the published release with `dev` (`scripts/security-release-due.sh`).
If `dev` no longer has a finding the release still has, it calls
`release-dispatch.yml` for a patch release, with the same rules and gates as the
weekly one. `dev-catchup.yml` starts it within the hour once a `dev` commit with
changed dependencies is green; it also runs every 12 hours on its own.

**A finished feature on `dev` that is not released yet holds it.** The run then
fails and the watchdog reports it: releasing is the maintainer's decision. There
is no way around `dev` on purpose — `main` changes only through it — which is
why a feature stays on its branch until it is finished. A test image of that
branch is one manual `ci.yml` run away (`image: true`).

## `tool-pins.yml` — the tools Dependabot cannot see

**Runs** Wednesdays and manually. Dependabot reads `uses:` lines and Dockerfile
`FROM`s, not a `cargo install --version`, a `docker run` image or a
`container:` image. Those three pins — `cargo-llvm-cov`, the actionlint image,
the Semgrep image — therefore live in `.github/tool-pins.env`, and every job
that needs one reads it through `scripts/tool-pins.sh get <NAME>`, which fails
the job on a missing or malformed value.

- **`look`** checks out `dev` without a credential and runs
  `scripts/tool-pins.sh update`: `cargo-llvm-cov` and actionlint move to their
  newest stable release that has been out for 48 hours, Semgrep to the version
  its `latest` tag points to. Images get the digest of their multi-arch index.
  No environment; the token reads this repository and public release lists.
- **`propose`** takes the `maintenance` environment, commits the file through
  the Git database API (signed by GitHub, like the lockfile PR), and opens or
  refreshes the PR from `maintenance/tool-pins`. If an open PR already holds
  exactly that file, it leaves it alone; a PR the maintainer closed is offered
  again the next week. It checks the file it got from `look` before signing
  it: comments and the three pins, each once, in their strict form.

**Gotchas**

- **Why a file, not the workflows.** An app may only change
  `.github/workflows/` with the Workflows permission, which the maintenance
  app deliberately lacks ([`ci-cd.md`](ci-cd.md)). The pins moved out of the
  workflows instead of the app gaining a right.
- **Never merged by itself.** The tools run in CI as third-party code, Semgrep
  with the right to upload to the Security tab — the same class as a
  third-party action. Read the release notes for anything a job parses
  (`scripts/test-report.sh` reads `cargo-llvm-cov`'s coverage table), then
  merge.
- The answers of crates.io, GitHub and Docker Hub are untrusted: only a value
  matching a strict version, digest or date pattern is used, and a pin only
  ever moves forward. A failed lookup leaves the pin and warns in the run log.
- `release.yml`'s test report reads the pin from the tag it builds. A tag from
  before the file existed has none, so re-running such a release needs the old
  pin by hand.
- The watchdog reports the PR when it stays open longer than ten days, and the
  workflow when its newest run failed.

## `release.yml` — Release, SBOM, and next-cycle prep

**Runs on** a `v*.*.*` tag push (created by `ci.yml`'s `tag`), or manually
via `workflow_dispatch` with an existing tag.

1. **`resolve`** — validates the tag and splits it into `tag` and `version`.
   Both triggers land here, so no later job has to know which one fired, and the
   dispatch input is validated once before it reaches a shell, a checkout and a
   registry reference.
2. **`test-report`** (`contents: read`) — re-runs the full suite with coverage at
   the tag and uploads `test-report.md` and `test-summary.md`. It is a separate
   job because it runs cargo, and the job that attaches the report can write to
   the repository. Report generation is best-effort: a formatting bug must not
   withhold a Release whose tests passed.
3. **`image`** (`contents: read`) — reads the digest recorded in the tag,
   refuses the release if the registry now resolves the version to anything
   else, generates a CycloneDX SBOM from that **digest** with trivy-action and
   uploads it as an artefact. A separate job because trivy-action installs and
   runs Trivy — third-party code that must not share a job with a write token.
4. **`github-release`** (`contents: write`) — refuses a tag that is not on
   `main`, then creates the Release: notes from the version's `CHANGELOG.md`
   section, container pull commands, the manifest digest (best-effort), and the
   test summary if there is one. `0.x` and any `-prerelease` are flagged
   pre-release. The Release is created as a **draft**, gets the test report
   and the SBOM from the two read-only jobs, and is published only then, so
   immutable releases never see an upload after publishing. A re-run refreshes
   a leftover draft and leaves a published Release alone. Its only actions are
   `actions/checkout` and `actions/download-artifact`.
5. **`prepare-dev`** — skips historical tags before minting the app token.
   If the tag still points to the tip of `main`, the job merges `main` back
   into `dev` and opens an
   **auto-merging PR into `dev`** (merge commit, for the ancestry) that reopens
   a fresh `## [Unreleased]` through `scripts/reopen-changelog.sh`, repoints the
   compare links, and bumps the workspace version through
   `scripts/set-workspace-version.sh`. Both commits — the back-merge and the
   housekeeping — are made locally and recreated through the Git database API
   by `scripts/push-signed.sh`, so GitHub signs them as the release app. It
   writes only to a `release/*` branch, which `auto-pr.yml` ignores.

**Gotchas**

- Never hand-push a `v*` tag; it would produce a Release around every gate.
- Steps read `needs.resolve.outputs.tag`, not `github.ref_name` or `github.sha`.
  On a dispatch the latter two describe the branch the button was pressed on,
  which would make "refuse tags that are not on main" vacuous and the test report
  describe code the release does not contain.
- `prepare-dev` pushes and opens its PR with the release app's token, so the PR
  triggers CI; a `GITHUB_TOKEN` PR would not. Without the app the job fails
  after the Release is out, and the housekeeping is done by hand.
- The version bump writes `Cargo.toml` **and** `Cargo.lock`. Bumping only the
  manifest makes every `--locked` job fail before a test runs.
- **A clean merge of `main` is not a correct changelog.** The release renames
  `dev`'s `## [Unreleased]` to `## [x.y.z]`, and git attaches anything merged
  into `dev` during the release to the renamed heading — no conflict, wrong
  section. `reopen-changelog.sh` therefore copies main's section verbatim and
  moves every line `dev` has beyond it into the new `## [Unreleased]`.
- A failed merge says whether it was a conflict, and in which files. Before,
  every failure read as one — after v1.1.0 a signing failure did.

## `release-dispatch.yml` — one-click release, and the weekly automatic patch

**Runs on** a weekly schedule (Fridays) for an automatic patch release, and on
manual `workflow_dispatch` with a `bump` input
(`patch`/`minor`/`major`), **started on `main`**. It releases `dev` regardless —
it checks `dev` out — but its job takes the `release` environment, which admits
`main` and `v*.*.*` tags only, so a run started on `dev` gets no secrets.

- The first step asserts `github.actor == github.repository_owner`; anyone else
  gets a hard error.
- Computes the next version from the higher of the last `v*` tag and the top
  changelog version, read through the validating
  `scripts/changelog-version.sh`.
- Refuses an **empty** `## [Unreleased]` and an already-existing tag. A version
  that documents nothing is worse than no release: the changelog is what tells an
  operator whether to upgrade.
- Stamps the changelog and the workspace version, then opens an auto-merging PR
  into `main` with `--merge`, not `--squash` — `dev → main` is the one place this
  repository keeps history.
- The commit, the branch and the PR use a one-hour token of the release app,
  minted just before the step that uses it; the checkout carries no credential.
  The commit is made locally and recreated through the Git database API by
  `scripts/push-signed.sh`, so GitHub signs it as the app. Without the app the
  job fails before anything is pushed.

- **On the schedule, or when `security-release.yml` calls it**, the owner
  check is skipped — both run `main`'s copy of the file, which only a reviewed
  merge changes. Anyone who may start `security-release.yml`, `dev-catchup.yml`
  included, can therefore start such a release; it is still only the patch the
  checks below allow. Then
  `scripts/auto-release-check.sh` decides first, before any token is minted.
  It releases a patch only when, since the newest tag, `Cargo.lock`, the
  Dockerfile's `FROM` lines or `binary-pins.env` changed and every other changed file is on an
  allowlist that ships nothing (changelog, docs, Markdown, `.github/`,
  `.claude/`, `scripts/`; renames count as delete plus add); no release PR
  into `main` is open and `main` is the newest tag's commit; and the newest push or dispatch run of `ci.yml` and
  `security.yml` on `dev` succeeded for `dev`'s head. It then adds a
  `Dependencies updated` entry under `### Changed` listing the crates (old →
  new) and base images that moved. Otherwise it logs why and stops, green.

From the merge on, the normal path takes over. It is an entry point, not a second
release path: it produces the same PR the manual flow does, and every gate still
runs on it.

## `dev-catchup.yml` — runs the merge did not start

Hourly (and by hand), it reads `dev`'s head commit and checks whether `ci.yml`
and `security.yml` each have a push or dispatch run on `dev` for it. Where one
has none, it starts it with `gh workflow run --ref dev`. `workflow_dispatch` is
the one event the recursion guard exempts, so this works with `GITHUB_TOKEN`,
and the dispatched `ci.yml` run publishes `:dev` and `:x.y.z-dev` and attests
them like a push would.

- **Why it exists:** the auto-merge gotcha above. An auto-merged Dependabot bump
  is the only routine way a commit reaches `dev` without a run.
- **A run of any result counts.** A failed run is for a human, or `ci-triage`,
  to read; restarting it every hour would only hide it.
- **A commit younger than 15 minutes is left alone**, so a push run that GitHub
  has not listed yet is not doubled. The next hour picks it up.
- **What its token can do:** `actions: write`, `contents: read` and
  `pull-requests: read`. The job runs `gh` and nothing from the repository, no
  third-party action. In `ci.yml` a dispatch publishes only on `dev`; on any
  other ref it runs the gates alone unless `image: true` asks for a test image
  of a work branch, and `tag` never runs on a dispatch.
- **The schedule runs from `main`'s copy** of the file, like every scheduled
  workflow, so it took effect with the first release that contained it.

Two more steps, in the same job and with the same token:

- **Look again at updates that were too young.** Nothing on GitHub happens when
  a release turns 48 hours old, so an open Dependabot PR that
  `dependabot-auto-merge.yml` passed over for its age is re-run once it is due.
  For an action update the PR's CI is started again first.
- **Start `security-release.yml`** for a green `dev` head whose dependencies
  differ from `main`, once per commit.

## Related

- [`ci-cd.md`](ci-cd.md) — why the pipeline is shaped this way, and the repository settings it needs
- [`releasing.md`](releasing.md) — the release runbook, both paths
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — branching and commit conventions

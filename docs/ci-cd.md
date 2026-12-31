# CI/CD and repository setup

The branch model, the pipeline's shape, and the repository configuration it
depends on. Each workflow explained one by one is
[`workflows.md`](workflows.md); cutting a release is
[`releasing.md`](releasing.md).

## Branch model

```text
feature/my-feature
       │  pull request (squash)
       ▼
      dev  ──────────────── push → :dev + :x.y.z-dev
       │  pull request (merge commit)
       ▼
      main ──────────────── push → :latest + :x.y.z, then tag vX.Y.Z
```

| Branch | Purpose | Protected |
|---|---|:---:|
| `main` | Releases | yes |
| `dev` | Integration | yes |
| `feature/*` `fix/*` `chore/*` `docs/*` `test/*` | Work | no |

No direct pushes to `main` or `dev`. Everything goes through a pull request,
including Dependabot's — which is why every ecosystem sets `target-branch: dev`.
A bump merged straight into `main` is a change `dev` never saw, so the next
release PR would silently revert it.

## Pipeline shape

```text
── Source ────────────────────────────────────────────────────────────────
  check ─┬ test (stable + beta·canary) ─┐
         ├ supply-chain ────────────────┤
         ├ msrv ────────────────────────┤
         ├ coverage ────────────────────┤
         └ version-gate ────────────────┤
                                        ▼
                                   SOURCE GATE
── Image ───────────────────────────────┼─────────────────────────────────
                                        ▼
             build (per arch, native) → image.tar artefact
                ├ scan  (Trivy + SBOM, on the artefact)
                └ integration (load + compose, on the artefact)
                                        ▼
                                    IMAGE GATE
── Release (push events only) ──────────┼─────────────────────────────────
                                        ▼
             push (per arch) → skopeo by digest → digest artefact
                                        ▼
             publish → manifest, ghcr mirror, staging cleanup
                                        ▼
             attest → signed build provenance for the manifest digest
                                        ▼
             tag → annotated git tag, pushed as the release app (main only)
                                        ▼
                              release.yml (Release + SBOM + housekeeping PR)
```

**The gates are the stage boundaries**, not a verdict beside them: `build`
depends on `source-gate` and `push` on `image-gate`, so each stage's membership
is written down exactly once, in that gate's `needs`. `build` used to re-list
the five source jobs, which made the gate's list a second copy of the same set
— and a job wired into only one of the two would either block the merge after
the build had already started, or gate nothing at all.

**The image is built exactly once per architecture** and uploaded as a tarball.
`scan`, `integration` and `push` all consume *that same artefact*, so the bytes
scanned, tested and published are byte-identical. `push` reaches a registry only
behind `image-gate`, which covers `scan` **and** `integration`, and `publish`
needs `push` — so nothing unscanned can be pushed.

**`coverage` hangs off `check`, not off `test`**, so it runs alongside the two
toolchain legs. `cargo llvm-cov --all` runs the whole suite itself, instrumented,
so waiting for `test` bought no extra confidence — only the duration of a full
suite on the critical path, part of it spent waiting on the beta leg, which
`continue-on-error` forbids from blocking anything. The cost is a coverage run
that is also spent on a red push; both jobs are still in `source-gate`, so
neither stops blocking.

Job display names carry a `Source ·` / `Image ·` / `Release ·` / `Security ·`
/ `Branch ·` prefix. GitHub has no stages of its own — the run graph is drawn from `needs`
alone — so the prefixes are what makes the job list group by stage, and each
gate writes its members and their results to the run summary. The three **gate**
names deliberately carry no prefix; see "Repository settings" below.

CI runs on **every** pull request, not only those targeting `main` or `dev`. It
was once scoped to those two, so feature branches had no gate — which is how
`feature/refactoring` and `dev` diverged into two different "CI fixes", one of
which silently dropped the keep-alive in `run()` and left the daemon exiting at
startup.

**Publish lives in `ci.yml` on purpose.** As its own workflow it triggered on
`push` in parallel with CI and depended on nothing, so a commit with failing
tests still shipped `:latest` — every documented gate was bypassable on the only
path that reaches users. A `workflow_run` trigger would fix the ordering and
introduce a subtler trap: `github.ref` there resolves to the default branch, so
every `github.ref == 'refs/heads/dev'` check silently reads false. A job with
`needs` has neither problem.

## Jobs per trigger

| Job | any PR | push dev | push main | push tag `v*` |
|---|:---:|:---:|:---:|:---:|
| Source · Format & Lint | yes | yes | yes | — |
| Source · Tests (stable) | yes 🚫 | yes | yes | — |
| Source · Tests (beta, canary) | yes | yes | yes | — |
| Source · Supply-chain (cargo-deny) | yes 🚫 | yes | yes | — |
| Source · MSRV (`rust-version` toolchain) | yes 🚫 | yes | yes | — |
| Source · Code Coverage | yes 🚫 | yes | yes | — |
| Source · Version gate | yes 🚫† | ➖ | yes 🚫 | — |
| Security · Semgrep · ShellCheck · Actionlint | yes 🚫* | yes | yes | — |
| Image · Build (per arch, native) | yes 🚫 | yes | yes | — |
| Image · Trivy SARIF + SBOM | yes | yes | yes | — |
| Image · Trivy blocking scan | yes 🚫 | yes 🚫 | yes 🚫 | — |
| Image · System integration test | yes 🚫 | yes | yes | — |
| Release · Publish → Docker Hub + ghcr | — | `:dev` + `:x.y.z-dev` | `:latest` + `:x.y.z` | — |
| Release · Attest provenance | — | yes | yes | — |
| Release · Tag (`vX.Y.Z`, release app) | — | — | new version only | — |
| GitHub Release + housekeeping PR | — | — | — | yes |
| Branch · Publish test image (ghcr only) | — | — | — | — |

🚫 blocks · 🚫* Semgrep blocks only on ERROR-severity findings; ShellCheck and
actionlint block on any finding · 🚫† enforced only on a PR whose base is `main`
· ➖ runs as a deliberate no-op rather than skipping, because `Source gate`
counts anything that is not `success` as a failure.

A `workflow_dispatch` of `ci.yml` on `dev` — by hand, or by `dev-catchup.yml`
for a commit whose push started nothing — runs the "push dev" column. On any
other ref a dispatch runs the gates and publishes nothing, except that on a
`feature/`, `fix/` or `chore/` branch with `image: true` it pushes a test image
of that branch to ghcr.io (`Branch · Publish test image`).

**Everything marked 🚫 blocks through one of the three gates**, never by being
named in the ruleset itself — "Repository settings" below says why, and which
two jobs are deliberately in no gate.

**`ci.yml` does not run on tags at all** — the whole `v*` column is
`release.yml`'s. It used to run there, and that is what made every release build
twice: `publish` pushes the tag, the tag started `ci.yml` again, and the second
run republished `:x.y.z` from a rebuild while `release.yml` was already writing
notes and an SBOM about the first. The tag is the pipeline's output. Whatever
`main` built, scanned and integration-tested is what ships, and `release.yml`
checks the tag's recorded digest against the registry before it publishes
anything.

## What can reach a credential

Two shapes are worth knowing when editing a workflow here.

**No job runs `cargo` with a write token.** `actions/checkout` persists its token
into `.git/config`, and `cargo` compiles and executes `build.rs` and proc-macros
from every dependency in the tree. Every checkout therefore sets
`persist-credentials: false` except the one in `ci.yml`'s `tag`, which runs
nothing but the push. `release.yml`'s `prepare-dev` and `release-dispatch.yml`
write too, but git never holds a token there: they commit locally and
`scripts/push-signed.sh` recreates the commits through the Git database API with
the app token, from the environment; neither runs cargo. `release.yml` is split into `test-report` (`contents: read`, runs cargo,
uploads an artefact) and `github-release` (`contents: write`, downloads it) for
exactly this reason. If you add a cargo step, it belongs in the first job.
The SBOM follows the same shape for the same reason: trivy-action installs and
runs Trivy, so it runs in `image` (`contents: read`), and `github-release` only
uploads the file. Until 2026-12 it ran inside `github-release`, under a comment
saying that job ran no third-party code.

**Cargo is not the only third-party code, which is the harder half.** `publish`
runs no cargo and still ran four third-party actions — `download-artifact`,
`metadata-action`, `setup-buildx-action`, `login-action` — after a credentialed
checkout, each with `.git/config` in reach, while a comment in the file asserted
that nothing between the checkout and the push executed third-party code. That
was F-11 of the 2026-08-12 pass. `publish` now checks out once, credential-free,
and the push lives in the separate `tag` job, where the app token is minted
first and only `actions/checkout` runs between it and the push. **When a job
needs a write token, take it as late as it is needed** — an action is somebody
else's code just as much as a `build.rs` is, and it is easier to add without
noticing.

**Credentials go through stdin or a file, never argv.** `/proc/<pid>/cmdline` is
readable by every process on the runner. `skopeo login --password-stdin` with
`REGISTRY_AUTH_FILE` replaces `--dest-creds`. For staging cleanup, `jq` reads
the token directly from the step environment and pipes JSON to `curl --data @-`.
The session token goes to `curl -K -` after a format check.

**Permissions are least-privilege per job.** The default is `contents: read`.
`publish` needs `packages: write` for the ghcr mirror and nothing beyond read on
the repository, and so does `branch-image` for a test image, with `GITHUB_TOKEN`
alone and no environment; `tag` holds `contents: read` and writes with the release app's
token, which is minted with `contents: write` alone; the Trivy and Semgrep jobs
need `security-events: write` for the SARIF upload, and in `security.yml` that
permission is scoped to the Semgrep job alone
— ShellCheck and actionlint only read the tree. `dev-catchup.yml` holds
`actions: write` and `pull-requests: read` to dispatch `ci.yml`,
`security.yml` and `security-release.yml` and to rerun a Dependabot PR's checks,
and runs nothing but `gh`. `security-updates.yml` scans and resolves with a
read-only token and no environment; only its `propose` job takes the
maintenance app's key, and it checks out nothing. `watchdog.yml` holds `issues: write` besides reads of Actions,
pull requests and contents, and runs only `actions/checkout` and its own script;
`image-scan.yml` only reads.

### Where the secrets live

**In environments, never at repository level.** A repository secret is readable
by a workflow run started from *any* branch of the repository, using *that
branch's* copy of the workflow file. Whoever can push a branch can therefore push
one whose workflow prints the secret — base64 defeats the log masking — with no
pull request, no review and no ruleset in the way, because the rulesets protect
`dev` and `main`, not the pushing of a feature branch. An environment hands its
secrets only to a job running on a ref its deployment rule admits.

| Environment | Secrets | Admits | Jobs |
|---|---|---|---|
| `registry` | `DOCKERHUB_TOKEN` | `dev`, `main` | `ci.yml` `push` and `publish` |
| `release-tag` | `RELEASE_APP_PRIVATE_KEY` | `main` | `ci.yml` `tag` |
| `release` | `RELEASE_APP_PRIVATE_KEY` | `main`, tags `v*.*.*` | `release-dispatch.yml`, also when `security-release.yml` calls it; `release.yml` `prepare-dev` |
| `maintenance` | `MAINTENANCE_APP_PRIVATE_KEY` | `main` | `lockfile-maintenance.yml`, `security-updates.yml`, `tool-pins.yml` |

Each job takes one environment, so each environment holds what its jobs need and
nothing more. The tag push has an environment to itself because it is the one
step a tag ruleset has to tell apart from everything else: `release-tag` admits
only `main`, so only a run on `main` can mint the release app's token. Until the
tag push moved there, `publish` picked `release` or `registry` by ref, and the
Docker Hub token was stored in both; it now lives in `registry` alone. The
release app's key, in turn, is stored twice: the two PR jobs need it in
`release`, and the tag push needs it in `release-tag`. Rotating it is
**two updates**.

What this does and does not protect against:

- **Fork pull requests were never the risk.** A `pull_request` run from a fork
  receives no secrets in a public repository and a read-only `GITHUB_TOKEN`, and
  no workflow here uses `pull_request_target`, `workflow_run` or
  `issue_comment`. That was true before environments, too.
- **A push credential alone no longer reaches the registry token.** `dev` and
  `main` are ruleset-protected, so getting code into a run that holds
  `DOCKERHUB_TOKEN` means getting a change merged through the gates.
- **The tag rule is what keeps `release` closed.** A tag push runs
  `release.yml` from the *tagged commit*, and `github-release`'s "the tag must be
  on main" check lives in that same file — so anyone able to push a tag could
  push one on a commit carrying an edited `release.yml`. The pipeline's tag is
  pushed by the release app, not with `RELEASE_PAT`, which acted as the
  maintainer; that makes it an identity a tag ruleset can single out. A ruleset
  on `refs/tags/v*` restricts creation, update and deletion to that app — the
  setup is under the `release-tag` environment in
  [Repository settings](#repository-settings--maintainer-by-hand).
- **One release app, on purpose.** Its key sits in `release` and in
  `release-tag`, so `release-tag` admitting only `main` separates nothing: any
  job that reaches `release` can mint a token that passes the tag ruleset. With
  auto-merge, no required review, and required checks defined by the pull
  request's own copy of the workflows, holding the key amounts to write access
  to `main`. A second app — one for tags, one for pull requests — would not
  change that reach, because both environments admit only `main` (and `release`
  also release tags, which only the app can create): reaching either key already
  means running code that was merged to a protected branch, at which point the
  attacker writes to `main` anyway. That branch is not only `main`:
  `prepare-dev` and `release-dispatch` check out `dev` and run its
  `scripts/*.sh` with the app token, so a change merged to `dev` reaches the key
  at the next release — and since 2026-12 that release can come by itself
  within a week (`release-dispatch.yml`'s schedule). `dev` sits behind the same rulesets, so the bar is the
  same. Decided in 2026-12 as not worth a second app to
  install, configure and rotate. Revisit it if either environment ever admits a
  ref that is not merged code.
- **A merged pull request runs with what its branch is allowed.** Changes under
  `.github/` are the ones that reach the jobs holding secrets; read them as such.
- **Nothing in the repository defends against a stolen admin credential**, which
  can change environments and rulesets themselves.

## Source scanning

| Tool | Layer | Finds | Blocks |
|---|---|---|---|
| `cargo deny` | dependencies | RustSec advisories, licences, banned crates, unknown registries | every PR and push; into `dev` only advisories the change introduces |
| Semgrep `p/rust` · `p/secrets` | source | unsafe patterns, taint flows, hardcoded secrets | ERROR severity |
| ShellCheck | `scripts/*.sh` | quoting and expansion bugs | severity ≥ warning |
| actionlint | workflows | unknown inputs, bad `needs`, shell errors in `run:` | any finding |
| Trivy | image | OS and library CVEs | fixable CRITICAL/HIGH; into `dev` only those the new image adds; the published `:latest` and `:dev` again daily (`image-scan.yml`) |

Semgrep runs twice: a full pass to SARIF that never blocks, and a blocking pass
on ERROR severity. GitHub code scanning ignores SARIF's `suppressions` property,
so a `nosemgrep`-suppressed finding would stay open in the Security tab forever —
the upload therefore strips suppressed results, and the in-code
`// nosemgrep: <rule>` comment with its reasoning is the single source of truth
for an accepted finding.

**`deny.toml` must stay parseable, not merely present.** `severity-threshold`,
`unlicensed` and `copyleft` were removed in cargo-deny ≥ 0.14 and CI installs the
latest release — so the config failed to *load*, and the supply-chain gate was
not running at all while reporting nothing. Repairing it immediately surfaced
four real advisories. If you edit it, run `cargo audit-all` locally: a config
error and a clean scan look very different, and only one of them is good news.

### Suppressed image findings

`scan` blocks on **fixable** CRITICAL/HIGH only. A gate that blocks on findings
nobody can act on is a gate that gets switched off — and the distroless base
carries unfixable LOW/MEDIUM CVEs (17 when counted on 2026-08-02) that stay
visible as open alerts on purpose ([R4](risks.md)).

`.trivyignore.yaml` is read by the blocking scan only, so a suppressed finding
still reaches the Security tab. It is meant to stay close to empty, and its
rules say what an entry has to bring: an `expired_at`, and an argument why the
vulnerable code cannot be reached in huginn's deployment. What it holds today is
in the file, each entry with its reasoning.

Into `dev`, both gates compare with the base and fail only on what the change
adds; the release into `main` stays strict. Without that, a finding on
something `dev` already carried held every update off `dev`, the one fixing it
included — see [`workflows.md`](workflows.md#ciyml--quality-gates-and-publish) for the
mechanics.

## Architectures

`linux/amd64` and `linux/arm64`, each built and integration-tested on its
**native** runner (`ubuntu-latest` and `ubuntu-24.04-arm`). No QEMU — emulation
had made the arm64 build the pipeline's dominant cost.

`publish` assembles the multi-arch manifest from the two digests and mirrors it
to ghcr with `skopeo copy --all`, which copies the manifest list and every blob,
so both registries carry byte-identical images from one build.

## Releasing

The full runbook, both paths, is [`releasing.md`](releasing.md). The shape:

1. The version comes from `CHANGELOG.md`. The **version gate** enforces valid
   SemVer, agreement with `Cargo.toml`'s workspace version, and strictly greater
   than every `v*` tag by SemVer precedence on PRs into `main` and pushes to it.
2. Merging into `main` publishes the image and creates the tag `vX.Y.Z` — no new
   bytes, only tags on already-scanned digests. The tag is annotated with the
   manifest digest.
3. The tag push starts `release.yml` — and **only** `release.yml`; `ci.yml`
   ignores tags, so nothing rebuilds. It verifies the recorded digest against the
   registry, then creates the GitHub Release, SBOM and test report. Only a tag
   at the tip of `main` gets an auto-merging housekeeping PR into `dev`.

**Never hand-push a `v*` tag.** The pipeline creates them after every gate.

### Why the tag is pushed by an app

GitHub does not start a workflow from an event that `GITHUB_TOKEN` created — the
recursion guard. A tag pushed with the built-in token fires nothing, so
`release.yml` never runs: the image, the mirror and the tag ship, and the
Release, the SBOM, the test report and the housekeeping PR do not. muninn.io hit
exactly this at its v0.1.0. The guard covers `GITHUB_TOKEN` only, so the `tag`
job pushes with a one-hour token of the release app, which does start
`release.yml`. It used to push with `RELEASE_PAT`, which works just as well for
that but acts as the maintainer, and no tag ruleset can then tell the pipeline's
tag from a hand-pushed one.

There is no fallback to `GITHUB_TOKEN` any more: without the app, `tag` fails
where it used to push a tag that silently started nothing. The image is out by
then either way — rerun the job once the app is in place, or finish the release
by hand (below).

### Driving `release.yml` by hand

`release.yml` has a `workflow_dispatch` entry point taking an existing tag. It
can finish an older Release without changing `dev`. The publication steps
read the tag, use `gh release view` to avoid duplicate releases and upload
assets with `--clobber` while the release is still a draft.

## Repository settings — maintainer, by hand

Deliberately not automated. Changing repository settings, secrets or rulesets is
outside what an agent does here (`AGENTS.md` §3), so this is the checklist.

**Branch protection is two rulesets** (Settings → Rules → Rulesets), not classic
branch protection: one on `refs/heads/dev`, one on `refs/heads/main`. Neither has
a bypass actor, so the maintainer goes through a pull request as well.

Both rulesets:

- require a pull request before merging — with no approving review, this being a
  solo project, and a reviewer nobody can be would block every merge;
- require exactly **three** status checks, each a fan-in job that runs no build
  and no test of its own:
  - `Source gate` — covers `check`, `test`, `supply-chain`, `msrv`, `coverage`, `version-gate`
  - `Image gate` — covers `build`, `scan`, `integration`
  - `Security gate` — covers `shellcheck`, `actionlint`, `semgrep`
- require signed commits;
- disallow force pushes and deletion.

They differ in two rules:

- **Up to date before merging:** required on `main`, not on `dev`. Neither
  GitHub's auto-merge nor Dependabot updates a branch that is merely behind, so
  on `dev` every auto-merged update PR waited for the next merge to pass it by
  — a lockfile PR could sit for a week. The release into `main` stays strict.
- **Merge method:** `main` permits only a merge commit, per the branch model
  above. `dev` permits a squash, which feature branches use, and a merge
  commit, which only the housekeeping PR after a release uses: it carries
  `main`'s release commits into `dev`'s ancestry, and a squash would discard
  exactly that (`release.yml`, the step that opens it).

Those three membership lists are a reader's aid. The authority is each gate's
`needs` in the workflow, and that is the only copy that can be wrong without
anybody noticing — which is the whole point of the arrangement.

### Picking the three names

GitHub's name field suggests every check it has **seen recently** on the
repository, not what the workflows produce today. The list therefore mixes three
kinds of entry and marks none of them:

- **the three gates** — the only ones to pick;
- **stage members**, recognisable by the `·` in the name: `Source · Version
  gate`, `Source · Format & Lint`, `Image · Trivy scan linux/amd64`. These are
  real and would report — and adding one is still wrong. It is already covered
  by its gate, and a second required list maintained by hand is precisely the
  failure the gates removed;
- **names that no longer exist**: `Version gate`, `Format & Lint`, `Trivy scan
  linux/amd64` and the rest of the pre-stage naming, still offered because they
  ran here recently. Picking one blocks every pull request indefinitely, because
  it never reports again.

`version-gate` is the trap in that list. It is named "gate" and is **not** one of
the three: it is an ordinary source-stage job that validates the release
version, and `Source gate` covers it. Anyone counting gates by name counts four.

Old names age out of the picker by themselves once they leave GitHub's recent
history. Until then, ignore everything that is not one of the three.

Take the entries attributed to **GitHub Actions**. The picker shows the app
beside each name and the ruleset stores it (`integration_id`), which pins the
requirement to the workflow meant to satisfy it — Semgrep and Trivy post check
runs from their own apps, so name alone is not unique.

**Verify the result instead of trusting the click-through.** Both rulesets must
come back with the same three lines:

```bash
gh api repos/joshua-schnabel/huginn.io/rulesets -q '.[].id' | while read -r id; do
  gh api "repos/joshua-schnabel/huginn.io/rulesets/$id" \
    -q '"\(.name):", (.rules[]
        | select(.type == "required_status_checks")
        | .parameters.required_status_checks[] | "  \(.context)")'
done
```

### Why three names instead of nine

A check that is not in the required set is an *indicator*: it runs, it goes
visibly red, and it stops nobody. Keeping that set in step with `ci.yml` by hand
is the failure this replaces, and it had already happened here — `ShellCheck`
and `Actionlint` ran on every push and pull request for several releases while a
PR could merge straight past them, and the fix was recorded in this very file as
a one-line ruleset change that nobody made. The version gate was in the same
position and merely got away with it, because `build` happened to list it in
`needs`.

Each gate derives its verdict from its own `needs` — the same list the pipeline
must maintain anyway to order itself. A job added to `needs` is covered the
moment it is added, rather than the moment somebody remembers to edit a
repository setting that is invisible from the code.

Four consequences worth knowing before anyone changes this:

- **The three gate names are a fixed surface.** `build` and `push` now depend on
  their gate, and the ruleset names it, so the string appears in two places that
  cannot see each other. Rename a required check and it never reports again —
  and a check that never reports blocks every pull request indefinitely. This is
  why the gates alone carry no `Source ·` / `Image ·` / `Security ·` prefix.
- **`if: always()` on each gate is load-bearing.** Without it, a gate whose
  dependency failed is *skipped* rather than failed — and GitHub counts a
  skipped required check as satisfied. The gate would be green by absence in
  exactly the case it exists for. It is also what makes the gate safe to depend
  on: a job that can never be skipped always resolves to a real verdict, so
  `build` and `push` are skipped precisely when their stage did not pass.
- **`Tests (beta)` still does not block.** Its leg carries `continue-on-error`,
  so it reports `success` to `needs` even when it fails. It stays a canary.
- **`push` and `publish` are deliberately in no gate.** Both are `push`-only, so
  on a pull request they report `skipped`, and the gates treat anything that is
  not `success` as a failure.

> **Changing the ruleset is a manual step, and its order matters.** The gate
> jobs must exist on the default branch and have reported once before they are
> made required — a required check that never reports blocks every pull request
> indefinitely. Merge first, then swap the required set.

**If a gate ever has to be renamed**, that same rule turns it into three moves
rather than an edit: land the rename so the new name reports once, add the new
name to the required set *beside* the old one, then remove the old. Done as a
single edit it leaves a window in which the required name is one that no run
produces, and the repository locks itself. The cheaper answer is not to rename
them at all, which is why the gates carry no stage prefix and both workflows say
so at the job.

**The image jobs are required, deliberately.** `Image gate` waits on `build`, so
a documentation-only PR waits for two container builds, and an advisory
published that morning against something in the image blocks a branch that never
touched the image — that happened on 2026-08-06. The decision is that this is
the right way round: a finding that blocks is a finding someone looks at, and
the alternative lets a fixable CRITICAL reach `dev` and be caught one step
later, at `publish`.

**Everything else that runs, blocks.** `ShellCheck` and `Actionlint` block
through `Security gate`; the version gate blocks through `Source gate` rather
than by being listed in `build`'s `needs`. That transitive route is gone on
purpose — `build` names only the gate now, so there is one list of the source
stage instead of two that can drift.

**Enable "Allow auto-merge"** (Settings → General → Pull Requests). Both
`dependabot-auto-merge.yml` and the release housekeeping PR queue their merges
with `gh pr merge --auto`, which does nothing without it.

**Enable both "Allow merge commits" and "Allow squash merging"** (same page).
The branch model uses one of each: `feature/* → dev` squashes, `dev → main`
keeps a merge commit, and `release-dispatch.yml` asks for `--merge` explicitly.
The housekeeping PR a release opens into `dev` merges with a merge commit too,
to carry `main`'s release commits into `dev`'s ancestry.
With merge commits disabled the release PR is opened but auto-merge warns and
you merge it by hand.

**Leave "Allow GitHub Actions to create and approve pull requests" off**
(Settings → Actions → General → Workflow permissions), which is the default on
new repositories. It grants `GITHUB_TOKEN` the right to open *and approve* pull
requests. Approval grants nothing while the rulesets require no review, which is
exactly why switching it off costs nothing and closes the path for the day they
do. Nothing here needs it: the release PR and the housekeeping PR are opened
with the release app's token, the lockfile, security-update and tool-pin PRs
with the maintenance app's, and neither app is GitHub Actions. No job falls back to `GITHUB_TOKEN` for a PR.

**Allow only the actions the workflows use** (Settings → Actions → General →
Actions permissions). "Require actions to be pinned to a full-length commit SHA"
is on, and it fixes *which commit* runs — not *whose code* it is: with "Allow all
actions" any public action runs the moment a workflow names it. So:

- **Allow joshua-schnabel, and select non-joshua-schnabel, actions and reusable
  workflows**, with **Allow actions created by GitHub** ticked — that covers
  `actions/*` and `github/codeql-action`.
- **Allow actions by Marketplace verified creators** stays **off**; it would be
  nearly as broad as before.
- **Allow specified actions and reusable workflows**:

  ```text
  dtolnay/rust-toolchain@*, Swatinem/rust-cache@*, aquasecurity/trivy-action@*, aquasecurity/setup-trivy@*, docker/setup-buildx-action@*, docker/metadata-action@*, docker/login-action@*, docker/build-push-action@*, dependabot/fetch-metadata@*
  ```

`@*` admits every version, so Dependabot's bumps keep working; the SHA pin
decides which one runs. Only a *new* action needs an entry, and without one its
job fails at "Set up job", naming the action. **`aquasecurity/setup-trivy`
appears in no workflow** — `trivy-action` is a composite action that calls it
(and `actions/cache`) internally — and without it every Trivy scan fails. The
other composite action, `dtolnay/rust-toolchain`, calls none; the rest run on
Node and call none either. Check the result with
`gh api repos/<owner>/huginn.io/actions/permissions/selected-actions`.

**Enable immutable releases** (Settings → General → Releases). A published
Release's assets and tag can then no longer be changed, and GitHub attaches a
release attestation of its own. `release.yml` creates the Release as a draft,
uploads the test report and the SBOM, and only then publishes it — publishing
first and uploading after is what failed at v0.2.0, when this setting refused
the SBOM. A re-run leaves a published Release alone; a mistake in one is fixed
by the next version.

**Verifying an image.** `ci.yml`'s `attest` job has GitHub sign SLSA build
provenance for every manifest `publish` creates, `:dev` included, and `tag`
waits for it. A Docker Hub tag can be overwritten by anyone holding
`DOCKERHUB_TOKEN`; an image pushed that way has no provenance from this
repository:

```bash
gh attestation verify oci://docker.io/<user>/huginn:<version> --repo joshua-schnabel/huginn.io
```

The attestation is keyed by digest, so the ghcr mirror verifies the same way.
It is not pushed to the registry: that would need the registry credential in
the job that holds `id-token: write`.

**After the first publish**, set the `huginn` package in GitHub → Packages to
**Public**; it defaults to private, and `docker pull ghcr.io/…` would need auth.

**Repository variables**

| Name | Value | Needed for |
|---|---|---|
| `DOCKERHUB_USERNAME` | the Docker Hub account owning `<user>/huginn` | `push`, `publish`, the ghcr mirror |

**Secrets** — each in the environment named, never at repository level; see
[Where the secrets live](#where-the-secrets-live) for why.

| Name | Environment | Needed for | Consequence if absent |
|---|---|---|---|
| `DOCKERHUB_TOKEN` | `registry` | pushing the image | `push` fails with a message naming it; nothing is published |
| `RELEASE_APP_PRIVATE_KEY` | `release-tag` **and** `release` | the release tag push; the release-dispatch PR and the housekeeping PR | in `release-tag`: `tag` fails at the token step; the image is already published, the tag and with it `release.yml` are not. In `release`: `release-dispatch.yml` fails before pushing anything, `prepare-dev` after the Release is out, leaving the housekeeping to be done by hand. Set up as described under the `release-tag` environment below |

**The `registry`, `release` and `release-tag` environments** (Settings →
Environments). No required reviewers on any of them — each release is already a
deliberate act, and a review click on every `dev` push would be switched off
within a week.

- `registry`: deployment branches **`dev`** and **`main`**.
- `release`: deployment branch **`main`**, plus a **tag** rule `v*.*.*` —
  `release.yml` runs on the tag push, whose ref is the tag, not a branch. It
  also needs the variable `RELEASE_APP_CLIENT_ID`, the same value as in
  `release-tag`.
- `release-tag`: deployment branch **`main`** only — `tag` runs only on a push
  to `main`. Details below.

Moving a secret from repository level into an environment, without a gap:
create the environment and set the secret there first, check it arrived —
`gh secret list --env release` lists the names — and only then delete the
repository secret. In the other order the jobs that need it fail until it is
set again.

**The `maintenance` environment** (Settings → Environments), for the job of
`lockfile-maintenance.yml` and `security-updates.yml` that opens the PR — not
the one that resolves or scans, which runs without an environment — and
`tool-pins.yml`'s `propose`, not its `look`. Its
deployment-branch rule allows **`main` only** —
a scheduled run always starts from the default branch, so nothing legitimate is
turned away, and a workflow file edited on a feature branch cannot reach the
key. No required reviewers: the jobs run unattended, and their PRs merge by
themselves once the required checks pass — the 48-hour wait comes before the
proposal, in Cargo and in the update scripts, not after it.

| Kind | Name | Value |
|---|---|---|
| variable | `MAINTENANCE_APP_CLIENT_ID` | the GitHub App's **Client ID** (not its numeric App ID — `actions/create-github-app-token` has deprecated that input) |
| secret | `MAINTENANCE_APP_PRIVATE_KEY` | the whole `.pem`, `BEGIN` and `END` lines included |

**The GitHub App** behind it (Settings → Developer settings → GitHub Apps), owned
by your account and installed on **this repository only** — on *All
repositories* the same key would reach every one of them. Repository
permissions **Contents: write** and **Pull requests: write**, nothing else, and
in particular not *Workflows*: neither a lockfile update nor a tool-pin bump
touches `.github/workflows/` — the tool pins were moved into
`.github/tool-pins.env` for exactly that reason — and without that permission
a stolen key cannot either.
Webhook **inactive** — the app reacts to nothing. The private key is the
long-lived secret; rotate it by generating a new one on the app's page and
deleting the old.

Why an app and not a personal access token: the PR has to start the required
checks, which a `GITHUB_TOKEN`-created PR does not, and both an app token and a
PAT can. The app token is scoped to one repository and two permissions and
expires in an hour; a PAT acts as you. The release pipeline used one,
`RELEASE_PAT`, until its tag push and its two PRs moved to the release app.

**The `release-tag` environment** (Settings → Environments), for `ci.yml`'s
`tag` job. Deployment-branch rule **`main` only**, no required
reviewers — the merge into `main` is the deliberate act.

| Kind | Name | Value |
|---|---|---|
| variable | `RELEASE_APP_CLIENT_ID` | the release app's **Client ID** (not the numeric App ID) |
| secret | `RELEASE_APP_PRIVATE_KEY` | the whole `.pem`, `BEGIN` and `END` lines included |

**The release app** is a GitHub App of its own, not the maintenance app: the
tag ruleset is meant to admit exactly one identity, and the maintenance app's
key sits in a different environment for a different job. Owned by your account,
installed on **this repository only**, repository permissions **Contents:
write** and **Pull requests: write**, nothing else — not *Workflows*. Webhook
**inactive**. Each job mints only what it uses: `tag` asks for
`permission-contents: write` alone, the two PR jobs add
`permission-pull-requests: write`. The tag push and the release PRs share the
app because they are one release, run from the same two refs; a second app
would add a key and a bypass question without separating anything an attacker
could reach on one ref and not the other.

**Then the tag ruleset** (Settings → Rules → Rulesets → New tag ruleset), once a
release has gone through with the app: target `v*`, restrict **creations**,
**updates** and **deletions**, and put only the release app on the bypass list.
That is the step that closes the gap described under
[Where the secrets live](#where-the-secrets-live). Waiting for one release first
means the app has proved it can push the tag before anything else is locked out.

**Commit signing needs no key.** Both branch rulesets carry
`required_signatures`. The release jobs commit locally, unsigned, and
`scripts/push-signed.sh` recreates the commits through the Git database API with
the release app's token; GitHub signs a commit an app creates there when it
carries no author or committer of its own, so they arrive signed and verified as
the app. The script checks `verification.verified` on every commit and moves the
branch only when all of them are. `lockfile-maintenance.yml`,
`security-updates.yml` and `tool-pins.yml` do the same with the maintenance app. Until 2026-12 the release jobs signed with a GPG key
registered on the maintainer's account, from `GPG_PRIVATE_KEY` and
`GPG_PASSPHRASE` in `release`; with those gone, no credential in the pipeline
acts as the maintainer.

`GITHUB_TOKEN` is built in and needs no setup. It carries the ghcr mirror and
the branch test images (`packages: write`), the SARIF uploads (`security-events: write`) and the
watchdog issue (`issues: write`).

Use a Docker Hub **access token**, not the account password, with Read, Write
and **Delete**. Delete is required: `publish` removes the two `staging-*` tags
once the multi-arch manifest points at their digests. Create one for this
pipeline alone, so that it can be revoked without breaking anything else.

**That token cannot be limited to this image.** A Docker Hub personal access
token reaches every repository of the account; limiting one to named
repositories takes an organization access token, which needs a paid
organization plan. Whoever stole this token could therefore overwrite or delete
the account's other images too. What limits the risk:

- it exists only in the `registry` environment, which admits `dev` and `main`
  alone ([where the secrets live](#where-the-secrets-live)), and no workflow
  hands it to a pull-request run;
- `dev` and `main` are ruleset-protected, so reaching a run that holds it means
  getting a change merged through the gates — merged, not necessarily reviewed:
  the rulesets require no approval, and GitHub's own action bumps auto-merge;
- an image built and pushed with a stolen token carries no provenance from
  this repository, so `gh attestation verify` rejects it (*Verifying an image*,
  above). That helps only whoever runs the check, and not against a tag
  repointed at an older genuine digest, which still verifies; it does nothing
  for the account's other images.

## Dependencies

Every update waits 48 hours unless it fixes a critical vulnerability — the
policy of the pipeline standard (its ADR-0006), decided on 2026-12-28.
Dependabot opens grouped PRs per ecosystem against `dev`, with a 2-day
cooldown: cargo and docker weekly, github-actions monthly (below). A major gets
a PR of its own and waits for review. `dependabot-auto-merge.yml` auto-merges
patch and minor bumps of crates and base images — a crate PR only once every
crate it adds to `Cargo.lock` is 48 hours old, because the cooldown covers only
the version Dependabot picks; a base image's bump read from the Dockerfile's
diff, because `fetch-metadata` misreads a `FROM` with tag and digest. GitHub
Actions updates come monthly, in two groups. **GitHub's own** (`actions/*`,
`github/*`) are auto-merged like crates; **third-party actions wait for review**:
an action runs inside the jobs that hold `DOCKERHUB_TOKEN` and the release app's
key, and a compromised release would otherwise run there unread. The exception
is a patch or minor that fixes a known vulnerability, which
`scripts/action-update.sh` confirms from the Advisory Database before it is
queued. What waits for the maintainer is assigned to them.

`security-updates.yml` checks `dev` every 12 hours against RustSec and Trivy
and moves only what a fixable critical or high finding affects; a critical fix
does not wait. Once `dev` fixes something the published release still has,
`security-release.yml` starts a patch release then, not on Friday.

**Automatic patch releases.** Every Friday `release-dispatch.yml` releases a
patch on its own when, since the last release, `Cargo.lock`, the
`Dockerfile`'s `FROM` lines or `binary-pins.env` moved on `dev`, nothing else that ships did, no
release is in flight, and CI and Security are green for `dev`'s head. It
writes the changelog entry itself. Source, any `Cargo.toml`, `config/`,
`.cargo/`, the suppression files or any other Dockerfile line wait for the
maintainer; so does every minor or major. Documentation, `.github/`,
`.claude/` and `scripts/` ride along — so an auto-merged action bump reaches
`main`'s credentialed workflows within a week without a human step, which the
maintainer accepted with the decision on GitHub's own actions. The price,
accepted on 2026-12-17: dependency code reaches the published image with nobody
having read it. The 48-hour waits and the gates — strict on the release into
`main` — lower that risk; they do not recognise a well-disguised malicious
crate.

Dependabot's cargo updates reach **direct** dependencies only, and it learns of
advisories from the GitHub Advisory Database, which does not carry every RustSec
one. `lockfile-maintenance.yml` covers the rest: a weekly full `cargo update`,
held to the MSRV floor and to releases at least 48 hours old, opened as one
signed PR into `dev` that merges by itself once the required checks pass.

Dependabot does **not** update `container:` or `docker run` references
(dependabot-core#5819), nor a `cargo install --version`. The Semgrep and
actionlint images and the `cargo-llvm-cov` version are therefore pinned in
`.github/tool-pins.env`, and `tool-pins.yml` proposes their bumps weekly as a
PR the maintainer merges.

## Local equivalents

```bash
cargo fmt-check && cargo lint && cargo lint-code && cargo t-all && cargo audit-all && cargo cov-ci
shellcheck --severity=warning scripts/*.sh
actionlint
docker compose -f docker-compose.integration.yml up -d --build && bash scripts/integration-test.sh
```

Run them before pushing. The image jobs take tens of minutes, and a red pipeline
is a slower way to learn that `cargo fmt` was not run.

## Related

- [`workflows.md`](workflows.md) — each workflow, job by job
- [`releasing.md`](releasing.md) — the release runbook
- [`hardening.md`](hardening.md) — what the pipeline is protecting
- [`testing.md`](testing.md) — what the test jobs actually run

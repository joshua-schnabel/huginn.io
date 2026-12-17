# Roadmap

What is left, and what is deliberately not being done. What already shipped is in
[`CHANGELOG.md`](../CHANGELOG.md); why it was built that way is in
[`adr/`](adr/).

## Where things stand

huginn works. Eight probe types, InfluxDB with a bounded retry queue, an optional
debug UI, an optional Prometheus endpoint, a distroless nonroot image built for
`linux/amd64` and `linux/arm64`, and a pipeline that builds, scans,
integration-tests and publishes one artefact.

**Several releases have shipped.** The current version is the topmost
`## [x.y.z]` heading in [`CHANGELOG.md`](../CHANGELOG.md) — read it there rather
than from a number written into this sentence, which would be wrong the morning
after the next release. The image is published to Docker Hub and mirrored
byte-identically to ghcr.

The release path was repaired along the way: the tag is pushed by an app
rather than with `GITHUB_TOKEN` so `release.yml` actually fires, the version bump writes
`Cargo.toml` and `Cargo.lock` together so `--locked` jobs do not fail on the
release PR, and `ci.yml` no longer runs on tags — which is what stopped every
release building twice. See [`ci-cd.md`](ci-cd.md).

**A stable major version has shipped**, so the surfaces in
[`versioning.md`](versioning.md) are promises now rather than intentions: the
config schema, the CLI, the InfluxDB schema, the container contract, probe
semantics and the Prometheus metric names cannot change incompatibly without a
major version. What is left below is additive or corrective, and none of it
touches those surfaces.

## Next

**Decide the two base-image suppressions before they lapse on 2027-01-31.**
`.trivyignore.yaml` suppresses CVE-2026-84782 (libssl3) and CVE-2026-136270
(glibc) in the distroless base, with the reachability argument at each entry:
huginn links neither libssl nor libcrypto and speaks no DTLS, and the glibc
flaw needs a privilege-gaining exec that nonroot, `no-new-privileges` and no
process spawning rule out. It has been extended once already, because distroless had
not rebuilt by the first expiry. Either a rebuilt base image has landed by then
— Dependabot's docker group proposes it, and the entries are deleted — or the
runtime moves to a base without OpenSSL, which removes this whole class of alert
rather than this one.

**Follow rustls off *ring*.** rustls deprecated `ring::default_provider()` for
lacking post-quantum key exchange; the TLS probe still uses it, behind one
`#[expect(deprecated)]` in `tls.rs`, because reqwest calls the same function
for the InfluxDB writer and a second crypto backend would be the larger change.
Move both together, once reqwest offers aws-lc-rs as its default or rustls drops
*ring*.

**Bump the two scanner images by hand.** The actionlint and Semgrep images in
`security.yml` are pinned by digest, and Dependabot does not update `container:`
or `docker run` references (`dependabot.yml` says why), so nothing proposes a
new version. Last checked on 2026-12-12: Semgrep moved to the release `latest`
pointed at, actionlint was already current. Semgrep's rules are fetched at scan
time, so an old image still scans with current rules; actionlint's checks are in
the image. Check again quarterly; the comment at the Semgrep pin says how.

## Self-maintenance

The goal, set by the maintainer on 2026-12-17: the project keeps itself current,
and a person is involved only when something is wrong. An analysis of the
pipeline and its run history that day found it does not do so yet. Between
2026-08-16 and 2026-10-29, and again between 2026-11-01 and 2026-12-11, no
update reached `dev`. Nothing below is built. The order is the proposed order,
one pull request per group.

### 1. Remove the deadlocks

- [ ] **A pull request fails only on advisories it introduces.** `cargo deny
  check` in `ci.yml` fails every pull request once an advisory hits a crate
  already on `dev`, including the ones that have nothing to do with it, and
  Dependabot does not propose transitive crates. `h2` (RUSTSEC-2026-0258) did
  this in autumn, `chrono` and `url` in November. Compare advisories with the
  base branch; keep bans, licences and sources blocking as they are.
  `advisories.yml` keeps reporting what is already there. The Trivy gate has the
  same shape: a new fixable CVE in the base image blocks everything. So do the
  two expiry checks, on 2027-01-31 (see [Next](#next)).
- [ ] **Recognise Docker bumps.** `dependabot-auto-merge.yml` trusts
  fetch-metadata's `update-type`, which is wrong when `FROM` carries a tag and a
  digest: `null` or `semver-major` for a minor bump of `rust`. #132 was green
  for 26 days and #100 was green too; neither had auto-merge enabled. Derive
  the bump from the `FROM` lines, and treat a digest-only change as a patch.
- [ ] **Merge the lockfile PR after a cooldown.** `lockfile-maintenance.yml`
  leaves it to a person because `cargo update` has no cooldown. Enabling
  auto-merge once the proposed lockfile is three days old gives it the wait
  Dependabot's updates get. The weekly rebuild must not reset or bypass that
  wait, and the workflow's "Not auto-merged" comment and PR text change with it.
- [ ] **Deprecations warn instead of failing.** Clippy's `-D warnings` turned a
  `rustls` deprecation into a red #129 and #136. Allow only `deprecated` through
  as a warning. `AGENTS.md` §5, `.cargo/config.toml` and the advisory summary in
  `advisories.yml` name the same command.
- [ ] **Stop requiring up-to-date branches on `dev`** (repository setting, the
  maintainer's to change). The ruleset is strict, and neither GitHub's
  auto-merge nor, by its documentation, Dependabot updates a branch that is
  merely behind. #78 waited 22 hours after #77 merged, probably for this reason.
  `main` stays strict.

### 2. Report problems, and only problems

- [ ] **A daily watchdog that maintains one issue**, assigned to the maintainer,
  updated in place and closed when the problem is gone. `advisories.yml` was
  red 24 days running, from 2026-11-18 to 2026-12-11, and the only signal was
  one mail per run. It covers: an update PR open too long, a red `dev`, an
  advisory with no fix, a suppression close to its expiry, a failed release.
- [ ] **Scan the published image on a schedule.** Trivy runs only on a push or a
  pull request, so a CVE published afterwards goes unseen until the next one.

### 3. Get updates to users

- [ ] **A weekly patch release when only dependencies or the base image moved**
  and `dev` is green. `release-dispatch.yml` needs the owner to start it and
  refuses an empty `## [Unreleased]`, which is exactly what dependency bumps
  leave. The workflow writes the changelog entry itself. Features on `dev` still
  wait for the maintainer, and so does raising the MSRV, which is never a patch.

### Decisions still open

- [ ] **Automatic releases at all.** The price is that dependency code reaches
  the published image with nobody having read it. The cooldown and the gates
  lower that risk; they do not recognise a well-disguised malicious crate.
- [ ] **GitHub Actions updates.** They are never auto-merged, on purpose (#121).
  Proposed: a separate Dependabot group for `actions/*` and `github/*` that
  auto-merges, and third-party actions once a month for review, because some run
  in jobs that hold credentials.

Scheduled workflows run from `main`, so each of these, like `dev-catchup.yml`,
takes effect only after a release.

## Pipeline hardening

From a review of the workflows and the repository settings on 2026-12-12. It
found no way for a fork pull request, or a branch that was never merged, to
reach a secret. What it did find is below, most serious first. It is not
recorded as a pass in [`security-audit.md`](security-audit.md); an item that is
fixed leaves this list, and its CHANGELOG entry carries the reasoning. All
six findings are done: the SBOM out of the write-token job, release commits
signed by the app, build provenance and immutable releases, one release app
recorded as a decided trade in [`ci-cd.md`](ci-cd.md#where-the-secrets-live),
`lockfile-maintenance.yml` split, and `publish`'s digest files validated. What
remains is below.

**Accepted, and worth a second look now that the above is done.** Dependabot
auto-merges patch and minor updates of crates and base images, and the dispatch
release merges itself, so no person reads dependency code before it ships; the
cooldown only buys time. `cargo-deny` is installed unpinned in `ci.yml` and
`advisories.yml` and decides a required gate. Both are deliberate and say so
where they are configured.

**Not checked, because the API does not show it:** the scope of the Docker Hub
token (it needs delete rights for the staging tags, so it is at least
read-write-delete), which repositories the two apps are installed on, and the
protection of the maintainer's own account.

## Not planned

- **Persisting the retry queue to disk.** It would turn a stateless container
  into one with a volume, to cover a case where the orchestrator is already
  restarting things. [ADR-0004](adr/0004-bounded-retry-queue.md).
- **Configuration reload.** Change the YAML, restart the process.
- **Alerting or notification.** huginn measures and writes; deciding what is
  worth waking someone for belongs in InfluxDB or Prometheus, where the rules
  and the silencing already exist.
- **A second, verifying TLS probe** — a genuinely different question, but not one
  anyone has asked for yet. [ADR-0006](adr/0006-tls-probe-skips-verification.md).

## Related

- [`risks.md`](risks.md) — the open risks these items come from
- [`releasing.md`](releasing.md) — how a release gets cut
- [`versioning.md`](versioning.md) — what a version number promises

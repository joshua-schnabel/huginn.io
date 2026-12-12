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

**Cut a release.** Everything above the topmost `## [x.y.z]` heading in
[`CHANGELOG.md`](../CHANGELOG.md) is unreleased, and it carries the dependency
updates that close the advisories `advisories.yml` reports against `main`. It is
also the first release that has to prove the signed housekeeping commit: the
last one failed at signing because the key's passphrase was not in `release`.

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

## Pipeline hardening

From a review of the workflows and the repository settings on 2026-12-12. It
found no way for a fork pull request, or a branch that was never merged, to
reach a secret. What it did find is below, most serious first. None of it is
recorded in [`security-audit.md`](security-audit.md) yet; an item that is fixed
moves there with its reasoning.

**Take the SBOM out of `github-release`.** That job holds `contents: write`, and
its comment in `release.yml` says it "runs no third-party code". It runs
`aquasecurity/trivy-action` for the SBOM, which installs a Trivy binary through
a script and restores both the binary and the database from the Actions cache.
With `contents: write` and no required review, that code can rewrite a release
and its assets, and merge any pull request whose checks are green. It is F-11's
shape again. Generate the SBOM in a job of its own with `contents: read`, hand
it over as an artefact like the test report, and make the comment true.

**Stop signing as the maintainer.** `release-dispatch.yml` and `prepare-dev`
sign their commits with `GPG_PRIVATE_KEY`, a key registered on the maintainer's
account: the release and housekeeping commits are authored, committed and
verified under that account. With `RELEASE_PAT` gone it is the last credential in the
pipeline that acts as a person, and whoever reads it out of `release` can
produce verified commits under that name anywhere on GitHub. Create the commits
through the Git database API with the release app's token instead, the way
`lockfile-maintenance.yml` already does — GitHub then signs them as the app —
and delete both GPG secrets. `prepare-dev` is the harder half, because it
carries a merge commit. `AGENTS.md` §6 says no credential in the pipeline acts
as the maintainer; that sentence becomes true when this is done.

**Make a published image verifiable.** Docker Hub tags can be overwritten, and
`DOCKERHUB_TOKEN` is reachable from `dev` as well as `main`. The only anchor is
the digest in the tag's annotation and in the release notes, and a GitHub
Release can be edited after the fact. Two steps: a build provenance attestation
for the manifest digest in `publish`, and the repository's immutable-releases
setting. The second needs `release.yml` to attach the test report and the SBOM
before the release is published rather than after, or the uploads will be
refused.

**Decide whether one release app is enough.** The same key sits in `release`
and in `release-tag`, so restricting `release-tag` to `main` separates nothing:
any job that reaches `release` can mint a token that passes the tag ruleset.
Together with auto-merge, no required review, and required checks that are
defined by the pull request's own copy of the workflows, holding that key
amounts to write access to `main`. Either split it into a tagging app and a
pull-request app, or write the equivalence down in
[`ci-cd.md`](ci-cd.md#where-the-secrets-live) as the decided trade.

**Split `lockfile-maintenance.yml` into two jobs.** Its comment relies on the
app token being minted after `cargo update`, but ordering inside one job is not
isolation: the toolchain action and the toolchain it installs run earlier on
the same machine and could tamper with every later step. Run `cargo update` in
a job without an environment, pass `Cargo.lock` and the update log on as an
artefact, and keep the `maintenance` environment for a job that runs only `gh`
and `jq`.

**Validate the digest files in `publish`.** It downloads every artefact
matching `digests-*` and word-splits the file names into
`docker buildx imagetools create`. No practical attack was found, but any job
in the run can upload an artefact under that pattern. Require exactly one file
per architecture, each name sixty-four hex characters, before using them.

**Accepted, and worth a second look when the above is done.** Dependabot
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

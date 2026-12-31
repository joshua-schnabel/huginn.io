# Risks and open questions

Live document. Risks are removed when they are resolved, not when they stop being
mentioned — R1 went that way when the listener limits landed. Numbers are not
reused, so a gap means something was fixed, not lost.

Audit findings live in [`security-audit.md`](security-audit.md), closed and open
alike; what is below is what remains open by decision, plus the operational risks
no audit covered. A finding moves here only if a decision turns it into an
accepted risk — as F-09 of the 2026-08-12 pass did, into R7.

## R4 — Unfixable base-image CVEs stay open in the Security tab

**Severity: low · Status: accepted, monitored**

Debian package CVEs in the distroless base, all LOW/MEDIUM, none with a patched
version published upstream. They appear as open code-scanning alerts. (19 of
them when this was last counted, on 2026-08-12 — 6 MEDIUM, 13 LOW, none fixable;
it was 17 on 2026-08-02. The count moves with the base image and is not worth
chasing here; the Security tab has the current one.)

**Mitigation.** They are deliberately *not* filtered out — the open alert is the
audit trail. Only fixable CRITICAL/HIGH block the pipeline, so the gate stays
one people act on rather than one they switch off. `.trivyignore.yaml` holds
the few exceptions, each with an expiry and a reachability argument.

**Residual.** Unfixable today means blocking tomorrow: when Debian ships fixes,
the gate starts failing until the image is rebuilt. Dependabot moves the
digest weekly; `security-updates.yml` moves it within 12 hours for a critical
finding, the one case it can act on since GCR records no tag push time. That is intended, and it
makes image currency an operational duty. Since 2026-12 it fails the release
into `main` and not every pull request into `dev`, which blocks only what a
change adds — otherwise the base-image bump that fixes it would wait behind it
too.

One gap the gate cannot close by itself: Trivy calls a finding *fixed* as soon
as Debian has the patched package, and distroless rebuilds later. In between the
gate blocks on something no Dockerfile change can fix. Observed on 2026-10-30
with a HIGH in libssl3: the newest distroless digest still carried the
vulnerable version. The bridge is a `.trivyignore.yaml` entry with a short
expiry and a measured reachability argument — not waiting, which blocks every
release, and not a long suppression, which outlives the reason for it.

## R6 — A backend outage that outlives the process loses buffered results

**Severity: low · Status: accepted by design**

The retry queue is in memory. If huginn restarts while InfluxDB is down, whatever
was buffered is gone; and while it is down, `max_buffered_bytes` drops the oldest
batches.

**Mitigation.** The bound is configurable, drop-oldest keeps the newest data, and
the shutdown drain gives the writer a bounded window to flush before exit.

**Residual.** Bounded, known data loss during a long outage.

**Not planned to change.** Persisting the queue turns a stateless container into
one with a volume, to cover a case where the orchestrator is already restarting
things — [ADR-0004](adr/0004-bounded-retry-queue.md).

## R7 — A connection flood denies the listener it floods

**Severity: low · Status: accepted by design**

The connection cap that closed [F-03](security-audit.md#f-03) bounds memory by
making excess peers wait for a permit, and permits free only when the
header-read deadline expires. So a peer that can reach an enabled listener can
hold its 256 permits with slow request heads and make legitimate requests to
*that listener* wait — measured on 2026-08-12 under a 4 000-connection
half-open flood, three of five timed out.

**Mitigation.** The permits are per listener, which is what keeps this narrow:
during the same flood the other two listeners answered in 0.3–4 ms throughout,
the container stayed healthy and `huginn healthcheck` kept exiting 0 — so a
flood of a published debug port cannot fail the container's HEALTHCHECK and make
an orchestrator restart a working monitor. Probing, batching and the InfluxDB
writer are untouched: measurement continues throughout. The deadline was cut
from ten seconds to three, which shortens the denial in proportion.

**Residual.** An optional, off-by-default, loopback-by-default debug surface can
be made unresponsive by whoever can already reach it. The debug UI is
unauthenticated by decision anyway
([ADR-0009](adr/0009-debug-ui-stays-unauthenticated.md)), so an attacker in that
position can already read everything it serves.

**Not planned to change.** The alternative to waiting is refusing, and refusing
requires per-peer accounting on a socket that is meant to be small. Bounding
memory at the cost of latency here is the right way round — the failure that
matters is the monitor dying, and it no longer can. F-09 of the 2026-08-12 pass.

## Related

- [`security-audit.md`](security-audit.md) — the closed findings and the method
- [`hardening.md`](hardening.md) — the mitigations referenced above
- [`roadmap.md`](roadmap.md) — what is planned about all this

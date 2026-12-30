# ── Stage 1: Build ────────────────────────────────────────────────────────
# Keep at or above rust-version in the workspace Cargo.toml. That floor was
# set by the hickory-resolver release required for RUSTSEC-2026-0119 (the one
# before it pinned a vulnerable hickory-proto); see AGENTS.md §6.
#
# Pinned by digest, with the tag kept in front of it. Every GitHub Action in
# this repository is pinned to a 40-character SHA because a tag is movable and a
# compromised upstream would otherwise reach CI with no Dependabot PR; a base
# image tag is movable in exactly the same way, and it is the one that ends up
# inside the artefact people run. The `tag@digest` form keeps the version
# readable — and Dependabot updates both halves together, so this does not
# freeze the builder in place.
FROM rust:1.100-slim@sha256:bdf548b9314415469f081d13981d641e7720fb716ca288af2006993cdf8fd819 AS builder

WORKDIR /build

# Cache dependencies before copying source
COPY Cargo.toml Cargo.lock ./
COPY crates/huginn-core/Cargo.toml   crates/huginn-core/Cargo.toml
COPY crates/huginn-probes/Cargo.toml crates/huginn-probes/Cargo.toml
COPY crates/huginn-influx/Cargo.toml crates/huginn-influx/Cargo.toml
COPY crates/huginn-web/Cargo.toml    crates/huginn-web/Cargo.toml
COPY huginn/Cargo.toml           huginn/Cargo.toml

# Dummy source files to cache the dependency layer
RUN mkdir -p crates/huginn-core/src   && echo "pub fn _f(){}" > crates/huginn-core/src/lib.rs \
 && mkdir -p crates/huginn-probes/src && echo "pub fn _f(){}" > crates/huginn-probes/src/lib.rs \
 && mkdir -p crates/huginn-influx/src && echo "pub fn _f(){}" > crates/huginn-influx/src/lib.rs \
 && mkdir -p crates/huginn-web/src    && echo "pub fn _f(){}" > crates/huginn-web/src/lib.rs \
 && mkdir -p huginn/src           && echo "fn main(){}"   > huginn/src/main.rs \
 && cargo build --release --locked \
 && rm -rf crates/*/src huginn/src

# Real build — touch source files so cargo detects them as newer than the
# dummy artifacts from the dependency-caching step above.
COPY . .
RUN find . -name "*.rs" -exec touch {} \; && cargo build --release --locked

# ── Stage 2: Runtime (distroless — no shell, no package manager) ──────────
# Digest-pinned for the same reason as the builder, and it matters more here:
# these bytes ship. `cc-debian12` has no version tag to speak of, so before this
# the runtime layer was whatever the tag pointed at on the day of the build, and
# two builds of one commit could differ. `latest` stays in front of the digest
# because it is what the digest was taken from: the security update job reads
# the tag to find a newer digest of it, and the standard asks for tag@digest
# (IMG-08). R4 in docs/risks.md makes keeping this
# current an operational duty; Dependabot moves the digest, security-updates.yml
# moves it for a critical finding, and the Trivy gate is what says when it must.
FROM gcr.io/distroless/cc-debian12:latest@sha256:e5d81ddde149641e2a9ba55be4545bc125c67de07508b03ba4c22e6eb0ded5aa

COPY --from=builder /build/target/release/huginn /usr/local/bin/huginn
COPY config/config.example.yaml /etc/huginn/config.yaml

# Run as non-root
USER nonroot:nonroot

# 9116 = debug UI, 9464 = Prometheus /metrics (both optional, off by default).
# The liveness listener (health.port, 9115 by default) is deliberately NOT
# exposed: it is bound to 127.0.0.1 and is only ever reached from inside this
# container's network namespace, which is where HEALTHCHECK runs.
EXPOSE 9116 9464

# The binary checks itself. Distroless has no shell and no curl, so there is
# nothing else here that could make an HTTP request — which is why `healthcheck`
# is a subcommand rather than a CMD wrapping some tool.
#
# Exec form, so no shell is required to parse it. It reads the same config as
# the daemon (HUGINN_CONFIG, or the ENTRYPOINT's path by default), so the two
# cannot disagree about which port to use.
#
# start-period covers config load and the bind; the check itself only ever waits
# on loopback, so the timeout is short on purpose — a slow answer here means the
# runtime has stopped scheduling, which is the thing worth reporting.
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/huginn", "--config", "/etc/huginn/config.yaml", "healthcheck"]

ENTRYPOINT ["/usr/local/bin/huginn", "--config", "/etc/huginn/config.yaml"]

# syntax=docker/dockerfile:1.7@sha256:a57df69d0ea827fb7266491f2813635de6f17269be881f696fbfdf2d83dda33e
#
# Hermetic Wesley toolchain image for gh-wait:
#   Generates Draft 2020-12 JSON Schema, Parley-vous Rust message types, and
#   the standalone Wesley CLI Rust parser/types from spec/gh-wait.graphql and
#   spec/gh-wait-cli.graphql completely offline (--network=none).
#
# The only steps that use the network install pinned versions/revisions from
# crates.io and GitHub. Every codegen step runs with `--network=none` as an
# ordinary user and reads only the SDLs.

# rust:1 on Debian bookworm, 1.100.0.
FROM rust@sha256:75d26c23c24cc6ea1cdabf0714a6bff8fd7bf3248716043fd7ae86dac7f41b94 AS fetch
ARG WESLEY
ARG WESLEY_PARLEY_VOUS
ARG WESLEY_CLI_REV
SHELL ["/bin/bash", "-eu", "-o", "pipefail", "-c"]
RUN --network=none test -n "${WESLEY}" && test -n "${WESLEY_PARLEY_VOUS}" && test -n "${WESLEY_CLI_REV}"
# The network is used here and nowhere in `generate`.
RUN cargo install wesley-cli --locked --version "=${WESLEY}" --root /opt/generators \
 && cargo install wesley-parley-vous --locked --version "=${WESLEY_PARLEY_VOUS}" --root /opt/generators \
 && cargo install --git https://github.com/flyingrobots/wesley-cli --rev "${WESLEY_CLI_REV}" --locked wesley-cli-bin --root /opt/generators

# Same base image so the binaries meet the C library they were linked against.
FROM rust@sha256:75d26c23c24cc6ea1cdabf0714a6bff8fd7bf3248716043fd7ae86dac7f41b94 AS generate
SHELL ["/bin/bash", "-eu", "-o", "pipefail", "-c"]
COPY --from=fetch /opt/generators/bin/wesley /opt/generators/bin/wesley-parley-vous /opt/generators/bin/wesley-cli /usr/local/bin/
RUN --network=none useradd --create-home --uid 10001 generate && mkdir /work && chown generate /work
USER generate
WORKDIR /work
COPY --from=spec --chown=generate gh-wait.graphql spec/gh-wait.graphql
COPY --from=spec --chown=generate gh-wait-cli.graphql spec/gh-wait-cli.graphql
# Hermetic from here: no network. Prove only loopback is present, lower the
# Parley-vous SDL once, emit JSON Schema + Rust message types, and emit the
# standalone Wesley CLI Rust parser/types from spec/gh-wait-cli.graphql.
RUN --network=none test "$(ls /sys/class/net)" = lo \
 && mkdir -p out/schemas out/rust/cli \
 && wesley schema lower --schema spec/gh-wait.graphql --json > ir.json \
 && wesley-parley-vous json-schema --ir ir.json --out out/schemas \
 && wesley-parley-vous rust --ir ir.json --out out/rust/messages.rs \
 && wesley-cli generate spec/gh-wait-cli.graphql --target rust --out-dir out/rust/cli

FROM scratch AS out
COPY --from=generate /work/out/ /

# syntax=docker/dockerfile:1.7@sha256:a57df69d0ea827fb7266491f2813635de6f17269be881f696fbfdf2d83dda33e
#
# Generates gh-wait's JSON Schema and TypeScript message types from spec/gh-wait.graphql
# hermetically. The SDL is the single source of truth; this image is the only thing that turns
# it into schemas/generated/gh-wait.snapshot.schema.json and src/generated/messages.ts.
#
# The one step that uses the network is installing the two pinned crates from crates.io, each at
# the exact version named in package.json `config` (`wesley`, `wesleyParleyVous`) with `--locked`.
# Every step after it runs with `--network=none` as an ordinary user and reads only the SDL.
#
# Build through `bun run generate` (scripts/generate.ts):
#   docker build -f spec/generate/Dockerfile --build-context spec=spec \
#     --build-arg WESLEY=... --build-arg WESLEY_PARLEY_VOUS=... \
#     --target out --output type=local,dest=DIR spec/generate

# rust:1 on Debian bookworm, 1.100.0.
FROM rust@sha256:75d26c23c24cc6ea1cdabf0714a6bff8fd7bf3248716043fd7ae86dac7f41b94 AS fetch
ARG WESLEY
ARG WESLEY_PARLEY_VOUS
SHELL ["/bin/bash", "-eu", "-o", "pipefail", "-c"]
RUN --network=none test -n "${WESLEY}" && test -n "${WESLEY_PARLEY_VOUS}"
# The network is used here and nowhere below.
RUN cargo install wesley-cli --locked --version "=${WESLEY}" --root /opt/generators \
 && cargo install wesley-parley-vous --locked --version "=${WESLEY_PARLEY_VOUS}" --root /opt/generators

# Same base image so the binaries meet the C library they were linked against.
FROM rust@sha256:75d26c23c24cc6ea1cdabf0714a6bff8fd7bf3248716043fd7ae86dac7f41b94 AS generate
SHELL ["/bin/bash", "-eu", "-o", "pipefail", "-c"]
COPY --from=fetch /opt/generators/bin/wesley /opt/generators/bin/wesley-parley-vous /usr/local/bin/
RUN --network=none useradd --create-home --uid 10001 generate && mkdir /work && chown generate /work
USER generate
WORKDIR /work
COPY --from=spec --chown=generate gh-wait.graphql spec/gh-wait.graphql
# Hermetic from here: no network. Prove only loopback is present, lower the SDL once,
# and render the JSON Schema and TypeScript message definitions from that IR.
RUN --network=none test "$(ls /sys/class/net)" = lo \
 && mkdir -p out/schemas out/generated \
 && wesley schema lower --schema spec/gh-wait.graphql --json > ir.json \
 && wesley-parley-vous json-schema --ir ir.json --out out/schemas \
 && wesley-parley-vous typescript --ir ir.json --out out/generated/messages.ts

FROM scratch AS out
COPY --from=generate /work/out/ /

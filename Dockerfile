# syntax=docker/dockerfile:1

# A container image for the `trello` CLI.
#
#   docker build -t trello-cli .
#   docker run --rm -e TRELLO_API_KEY -e TRELLO_API_TOKEN trello-cli boards --fields name,url
#
# See README.md ("Docker") for credentials, config, and file transfers.

# Keep in step with rust-toolchain.toml.
ARG RUST_VERSION=1.95.0

FROM rust:${RUST_VERSION}-slim-bookworm AS build
WORKDIR /src
# Only what the release binary needs; see .dockerignore.
COPY . .
# Cache the registry and target directory across builds. The binary is
# copied out because the cached target directory is not part of the layer.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --bin trello \
    && install -D -m 0755 target/release/trello /out/trello

# Distroless: glibc, libgcc, CA certificates, and a non-root user, with no
# shell or package manager. The CLI verifies TLS against these certificates.
FROM gcr.io/distroless/cc-debian12:nonroot

LABEL org.opencontainers.image.title="trello" \
      org.opencontainers.image.description="Command-line client for the Trello REST API" \
      org.opencontainers.image.licenses="MIT"

COPY --from=build /out/trello /usr/local/bin/trello

# The nonroot user (65532) owns /home/nonroot. The config file lives at
# /home/nonroot/.config/trello/config.toml; mount a volume there to keep
# profiles between runs.
ENV HOME=/home/nonroot
# Relative paths for uploads and downloads resolve here; mount a host
# directory to exchange files.
WORKDIR /work
USER nonroot

ENTRYPOINT ["/usr/local/bin/trello"]
CMD ["--help"]

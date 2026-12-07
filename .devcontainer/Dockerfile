# Pin the base image and Rust toolchain so local and CI builds match.
FROM mcr.microsoft.com/devcontainers/rust:2.1.7-1-bookworm

ARG RUST_VERSION=1.100.0

RUN rustup toolchain install "${RUST_VERSION}" \
        --profile minimal \
        --component clippy,rustfmt \
    && rustup default "${RUST_VERSION}"

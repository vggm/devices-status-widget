# Build image: Rust on Linux producing Windows executables (x86_64-pc-windows-gnu).
FROM rust:1-bookworm
RUN apt-get update \
 && apt-get install -y --no-install-recommends gcc-mingw-w64-x86-64 \
 && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-pc-windows-gnu \
 && rustup component add clippy rustfmt
ENV CARGO_TARGET_DIR=/target
WORKDIR /work

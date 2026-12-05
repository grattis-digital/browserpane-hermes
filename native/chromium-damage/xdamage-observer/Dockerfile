# Builds and checks the diagnostic XDamage observer only. This never fetches,
# builds or launches Chromium and is not part of any product image.
FROM rust:1.93-bookworm@sha256:7c4ae649a84014c467d79319bbf17ce2632ae8b8be123ac2fb2ea5be46823f31 AS build
RUN apt-get update && apt-get install -y --no-install-recommends \
    libx11-dev libxdamage-dev xvfb x11-utils x11-xserver-utils \
    && rm -rf /var/lib/apt/lists/*
RUN rustup component add clippy rustfmt
WORKDIR /observer
# Named inputs only, so a local target/ directory never enters the build.
COPY native/chromium-damage/xdamage-observer/Cargo.toml native/chromium-damage/xdamage-observer/Cargo.lock \
    native/chromium-damage/xdamage-observer/xvfb-check.sh ./
COPY native/chromium-damage/xdamage-observer/src ./src
RUN cargo fmt --all --check && cargo test --locked --offline \
    && cargo clippy --locked --offline --all-targets -- -D warnings \
    && RUSTDOCFLAGS='-D warnings' cargo doc --locked --offline --no-deps \
    && cargo build --locked --offline --release
USER 10000:10000
# Software X server only: synthetic repaints on a fresh Xvfb, no GPU or browser.
RUN sh xvfb-check.sh /observer/target/release/bph-xdamage-observer

FROM scratch AS artifacts
COPY --from=build /observer/target/release/bph-xdamage-observer /bph-xdamage-observer

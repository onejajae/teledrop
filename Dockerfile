FROM --platform=$BUILDPLATFORM node:26-trixie-slim AS assets
WORKDIR /ui
COPY ui/package*.json ./
COPY ui/scripts/ scripts/
RUN npm ci --ignore-scripts --omit=optional && node scripts/vendor.mjs

FROM rust:1-trixie AS build
WORKDIR /src
COPY rust-toolchain.toml ./
RUN rustup toolchain install --no-self-update
COPY Cargo.toml Cargo.lock ./
# Keep compiled dependencies in a reusable layer. Drop the stub and its
# fingerprints so every source or embedded template change builds the real app.
RUN mkdir src && echo 'fn main() {}' > src/main.rs \
    && cargo build --locked --release \
    && cargo clean --release --package teledrop \
    && rm src/main.rs
COPY src/ src/
COPY templates/ templates/
COPY locales/ locales/
RUN cargo build --frozen --release && mkdir -p /runtime/share

FROM debian:trixie-slim
WORKDIR /app
ENV SHARE_DIRECTORY=/app/share \
    TELEDROP_ASSETS=/app/ui/wwwroot
# Use the same non-root UID for the share directory and server process.
COPY --from=build --chown=1654:1654 /runtime/ /app/
COPY --from=build /src/target/release/teledrop /usr/local/bin/teledrop
COPY ui/wwwroot/ ui/wwwroot/
COPY --from=assets /ui/wwwroot/ ui/wwwroot/
VOLUME ["/app/share"]
EXPOSE 8080
USER 1654:1654
ENTRYPOINT ["teledrop"]

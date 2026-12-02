FROM --platform=$BUILDPLATFORM node:24-bookworm-slim AS assets
WORKDIR /ui
COPY ui/package*.json ./
COPY ui/scripts/ scripts/
RUN npm ci --ignore-scripts --omit=optional && node scripts/vendor.mjs

FROM rust:1.100-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
COPY templates/ templates/
COPY locales/ locales/
RUN cargo build --locked --release && mkdir -p /runtime/share

FROM debian:bookworm-slim
WORKDIR /app
ENV SHARE_DIRECTORY=/app/share \
    TELEDROP_ASSETS=/app/ui/wwwroot \
    TELEDROP_LISTEN=0.0.0.0:8080
# Keep the UID used by the previous image for existing bind mounts.
COPY --from=build --chown=1654:1654 /runtime/ /app/
COPY --from=build /src/target/release/teledrop /usr/local/bin/teledrop
COPY ui/wwwroot/ ui/wwwroot/
COPY --from=assets /ui/wwwroot/ ui/wwwroot/
VOLUME ["/app/share"]
EXPOSE 8080
USER 1654:1654
ENTRYPOINT ["teledrop"]

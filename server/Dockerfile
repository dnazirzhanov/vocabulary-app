# One image: the web app and the one program that serves it, answers the API and assesses recordings.
# Built from the repository's root: docker build -f server/Dockerfile .
FROM node:24-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
# Public values, baked into the bundle at build time (the publishable key is safe in a browser).
ARG VITE_SUPABASE_URL
ARG VITE_SUPABASE_PUBLISHABLE_KEY
ENV VITE_AUTH_MODE=supabase VITE_SUPABASE_URL=$VITE_SUPABASE_URL VITE_SUPABASE_PUBLISHABLE_KEY=$VITE_SUPABASE_PUBLISHABLE_KEY
RUN npm run build

FROM rust:1-slim-trixie AS server
WORKDIR /repo/server
# rust-toolchain.toml names the version, here as on every computer.
COPY server/rust-toolchain.toml ./
RUN rustup toolchain install
# The libraries first, with nothing of ours: this layer is built again only when they change.
COPY server/Cargo.toml server/Cargo.lock ./
COPY server/crates/core/Cargo.toml crates/core/
COPY server/crates/kit/Cargo.toml crates/kit/
COPY server/crates/app/Cargo.toml crates/app/
RUN mkdir crates/core/src crates/kit/src crates/app/src \
    && touch crates/core/src/lib.rs crates/kit/src/lib.rs \
    && echo 'fn main() {}' > crates/app/src/main.rs \
    && cargo build --release --locked
COPY server/ ./
# Built into the program: the course, the questions, the reading library.
COPY content/ /repo/content/
COPY web/public/reading/ /repo/web/public/reading/
RUN touch crates/*/src/*.rs && cargo build --release --locked

FROM debian:trixie-slim
# ffmpeg turns recordings (WebM, MP4) into the sound Azure's speech service takes. yt-dlp asks
# YouTube for captions (ADR 0100); pinned, and checked against its published digest.
ARG YT_DLP=2026.11.23
ARG YT_DLP_SHA256=249ddb058234276bc449b9cd9492aad9f133bda5923c61a9e39983ae114ef17d
ADD --chmod=755 --checksum=sha256:${YT_DLP_SHA256} \
    https://github.com/yt-dlp/yt-dlp/releases/download/${YT_DLP}/yt-dlp_linux /usr/local/bin/yt-dlp
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates ffmpeg \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 app
COPY --from=server /repo/server/target/release/slovar /usr/local/bin/slovar
COPY --from=web /web/dist /srv/web
USER app
ENV ENVIRONMENT=production AUTH_MODE=jwt WEB_DIST=/srv/web
EXPOSE 8000
CMD ["slovar"]

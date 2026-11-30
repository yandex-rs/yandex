# syntax=docker/dockerfile:1
# A small image that serves a folder of galleries:
#   docker run --rm -p 127.0.0.1:8787:8787 -v "$PWD/galleries:/data" ghcr.io/yandex-rs/yandex

FROM rust:1-alpine3.23 AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY docs/public/logo.svg docs/public/logo.svg
# musl targets link statically, so the binary needs nothing from the base image.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --bin yandex \
    && cp target/release/yandex /usr/local/bin/yandex

FROM alpine:3.23
LABEL org.opencontainers.image.title="yandex" \
      org.opencontainers.image.description="Archive Yandex Images results and browse them in an offline gallery" \
      org.opencontainers.image.source="https://github.com/yandex-rs/yandex" \
      org.opencontainers.image.documentation="https://yandex-rs.github.io/yandex/" \
      org.opencontainers.image.licenses="MIT"
# The base image already has the root certificate bundle that HTTPS needs.
RUN adduser -D -H -u 10001 yandex && mkdir /data && chown yandex:yandex /data
COPY --from=build /usr/local/bin/yandex /usr/local/bin/yandex
USER yandex
WORKDIR /data
VOLUME /data
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=3s CMD wget -q -O /dev/null http://127.0.0.1:8787/ || exit 1
ENTRYPOINT ["yandex"]
# The server listens on all container interfaces; publish it on 127.0.0.1 only.
CMD ["--serve", "--bind", "0.0.0.0", "--output", "/data"]

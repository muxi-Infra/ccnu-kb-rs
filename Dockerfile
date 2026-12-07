FROM rust:1-slim AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential pkg-config cmake \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
RUN cargo build --release --locked

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /data/tantivy \
    && chown -R 10001:10001 /data

COPY --from=builder /src/target/release/ccnu-kb /usr/local/bin/ccnu-kb

USER 10001
EXPOSE 8000
ENTRYPOINT ["/usr/local/bin/ccnu-kb"]
CMD ["serve"]

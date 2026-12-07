FROM rust:1-bookworm AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential pkg-config cmake curl ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
ENV CARGO_NET_RETRY=10
ENV CARGO_HTTP_TIMEOUT=300
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
RUN cargo build --release --locked \
    && mkdir -p /empty/tantivy

FROM gcr.io/distroless/cc-debian12

COPY --from=builder /src/target/release/ccnu-kb /usr/local/bin/ccnu-kb
COPY --from=builder --chown=10001:10001 /empty /data

USER 10001
EXPOSE 8000
HEALTHCHECK --interval=10s --timeout=3s --retries=3 CMD ["/usr/local/bin/ccnu-kb", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/ccnu-kb"]
CMD ["serve"]

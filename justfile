set shell := ["bash", "-uc"]

export CARGO_HOME := justfile_directory() + "/.cargo-home"

default: check

fmt:
    cargo fmt --all -- --check

fmt-fix:
    cargo fmt --all

lint:
    cargo clippy --all-targets -- -D warnings

test:
    cargo test --all

check: fmt lint test

build:
    cargo build --release

run:
    cargo run -- serve

openapi:
    cargo run -- openapi

services:
    docker compose up -d postgres qdrant minio

app:
    docker compose up -d --build app

up:
    docker compose up -d --build

down:
    docker compose down

ps:
    docker compose ps

logs:
    docker compose logs -f app

import:
    docker compose run --rm --entrypoint /usr/local/bin/ccnu-kb worker import --scope core --skip-vectors

reembed:
    docker compose run --rm --entrypoint /usr/local/bin/ccnu-kb worker reembed

verify:
    docker compose run --rm --entrypoint /usr/local/bin/ccnu-kb worker verify

counts:
    docker compose run --rm --entrypoint /usr/local/bin/ccnu-kb worker counts

prune-vectors:
    docker compose run --rm --entrypoint /usr/local/bin/ccnu-kb worker prune-vectors

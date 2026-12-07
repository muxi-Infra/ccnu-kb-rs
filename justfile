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

up:
    docker compose up -d --build

down:
    docker compose down

logs:
    docker compose logs -f app

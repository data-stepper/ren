set shell := ["bash", "-lc"]

default:
    @just --list

web:
    cd crates/ren-web && trunk build --release

web-dev:
    cd crates/ren-web && trunk serve --port 8080

build: web
    cargo build --release -p ren

run: web
    cargo run -p ren

dev:
    cargo run -p ren -- serve

check:
    cargo fmt --all --check
    cargo clippy -p ren -p ren-types --all-targets -- -D warnings
    cargo test -p ren -p ren-types

fmt:
    cargo fmt --all

test:
    cargo test -p ren -p ren-types

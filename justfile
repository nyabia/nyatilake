# Windows에서는 sh 없이 cmd.exe로 실행한다(레시피마다 셸 의존 문법 없음).
set windows-shell := ["cmd.exe", "/C"]

default:
    @just --list

# 앱은 호스트에서 Dioxus CLI로 실행합니다. 서버와 WASM 모두 stable로 빌드합니다.
dev:
    dx serve @client --wasm-split @server --server --no-default-features --features server

db-up:
    docker compose up -d --wait
    docker compose exec -T silo mc mb --ignore-existing dev/nyatilake

db-down:
    docker compose down

db-logs:
    docker compose logs -f postgres

db-shell:
    docker compose exec postgres psql -U nyatilake -d nyatilake

db-migrate: db-up
    cargo run --no-default-features --features server -- migrate

fmt:
    cargo fmt --all

# Agent hooks pass one JSON event on stdin and receive the result on stdout.
agent-hook:
    @python -B scripts/agent_hook_events.py

check:
    cargo check --no-default-features --features server
    cargo check --no-default-features --features web --target wasm32-unknown-unknown

lint:
    cargo run -q -p nyatilake-lints
    python scripts/check-ui-disclosures.py
    cargo clippy --no-default-features --features server -- -D warnings
    cargo clippy --no-default-features --features web --target wasm32-unknown-unknown -- -D warnings

test:
    cargo test --workspace --no-default-features --features server

build:
    dx build --platform web @client --wasm-split

docs:
    python scripts/check_docs.py

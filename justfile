default:
    @just --list

# 앱은 호스트에서 Dioxus CLI로 실행합니다.
dev:
    #!/usr/bin/env bash
    set -eu
    nightly_compiler="$(rustup which --toolchain nightly rustc)"
    stable_compiler="$(rustup which --toolchain stable rustc)"
    host="$("$stable_compiler" -vV | sed -n 's/^host: //p')"
    target_flags="CARGO_TARGET_${host^^}_RUSTFLAGS"
    target_flags="${target_flags//-/_}"
    for name in RUSTC CARGO_BUILD_RUSTC RUSTFLAGS CARGO_ENCODED_RUSTFLAGS "$target_flags"; do
        if [[ -n "${!name:-}" ]]; then
            printf 'just dev: unset %s so the server and WASM compilers stay separate\n' "$name" >&2
            exit 1
        fi
    done
    server_path="${nightly_compiler%/*}:$PATH"
    # DX 0.7.10's rustc wrapper ignores Cargo's compiler path and runs `rustc`
    # from PATH; restrict the nightly PATH to Cargo's server child processes.
    toml_string() {
        local value="$1"
        value="${value//\\/\\\\}"
        value="${value//\"/\\\"}"
        value="${value//\'/\\u0027}"
        value="${value//$'\n'/\\n}"
        value="${value//$'\r'/\\r}"
        value="${value//$'\t'/\\t}"
        printf '"%s"' "$value"
    }
    compiler_toml="$(toml_string "$nightly_compiler")"
    path_toml="$(toml_string "$server_path")"
    RUSTUP_TOOLCHAIN=stable dx serve @client --wasm-split @server --server --target "$host" --no-default-features --features server "--cargo-args=--config=build.rustc='$compiler_toml' --config=env.PATH.value='$path_toml' --config=env.PATH.force=true --config=target.$host.rustflags='[\"-Zcodegen-backend=cranelift\"]'"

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

check:
    cargo check --no-default-features --features server
    cargo check --no-default-features --features web --target wasm32-unknown-unknown

lint:
    cargo run -q -p nyatilake-lints
    python3 scripts/check-ui-disclosures.py
    cargo clippy --no-default-features --features server -- -D warnings
    cargo clippy --no-default-features --features web --target wasm32-unknown-unknown -- -D warnings

test:
    cargo test --workspace --no-default-features --features server

build:
    dx build --platform web @client --wasm-split

docs:
    python3 scripts/check_docs.py

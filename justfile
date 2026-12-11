# List available recipes.
default:
    @just --list

# Format all workspace Rust code.
fmt:
    cargo fmt --all

# Fast inner-loop check: formatting and strict Clippy.
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Run unit, integration, and documentation tests.
test:
    cargo test --workspace --all-targets --all-features --locked
    cargo test --workspace --doc --all-features --locked

# Check architecture boundaries, LOC budgets, and locale hygiene.
health:
    python3 -B tools/check_health.py

# Run public-source hygiene and tooling script tests.
public-source:
    python3 -B tools/check_public_source.py
    python3 -B -m unittest discover -s tools/tests -v

# Full local verification matching CI checks.
ci: check test health public-source

# Run native host and PTY acceptance tests (requires local tools).
native:
    cargo test --workspace --all-targets --all-features --locked -- --ignored

# Audit dependencies for advisories, bans, licenses, and sources.
deny:
    cargo deny --all-features --locked check

# Build the optimized release binary.
release:
    cargo build --release --locked

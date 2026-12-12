set shell := ["bash", "-euo", "pipefail", "-c"]

# List available recipes.
default:
    @just --list

# Run the full strict quality gate (mirrors CI).
ci: fmt-check toml-check typos cpd shear deny vet clippy doc hack test doctest

# Run fast local checks (formatting, lints, tests).
check: fmt-check toml-check clippy test

# Format Rust sources and TOML manifests in place.
fmt:
    cargo fmt --all
    taplo fmt

# Verify Rust formatting without modifying files.
fmt-check:
    cargo fmt --all -- --check

# Verify TOML formatting without modifying files.
toml-check:
    taplo fmt --check

# Run strict Clippy across all crates, targets, and features.
clippy:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Build workspace docs with rustdoc warnings denied.
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked

# Check all feature combinations with cargo-hack.
hack:
    cargo hack check --workspace --feature-powerset --locked

# Detect unused or misplaced Cargo dependencies.
shear:
    cargo shear

# Check advisories, licenses, bans, and registry sources.
deny:
    cargo deny --locked check

# Verify supply-chain crate audits against supply-chain/.
vet:
    cargo vet --locked

# Check source spelling.
typos:
    typos

# Check copy-paste duplication across crates/.
cpd:
    jscpd crates/

# Run unit and integration tests with cargo-nextest.
test:
    cargo nextest run --workspace --locked

# Exercise the compiled CLI, TypeScript examples and media exports on a GPU.
test-cli:
    cargo build --locked --bin studio
    node --test tests/*.test.mjs

# Run Rust documentation tests.
doctest:
    cargo test --workspace --doc --locked

# Run mutation testing on changes relative to main (CPU-testable crates).
mutants-diff base="origin/main":
    git diff {{ base }}...HEAD > /tmp/studio-mutants.diff
    cargo mutants --in-diff /tmp/studio-mutants.diff \
        -p understudy-build-device \
        -p understudy-build-optics \
        -p understudy-build-chrome \
        -p understudy-build-stage \
        -p understudy-build-qc \
        -- --locked

# Run mutation testing on a single package (e.g. `just mutants understudy-build-optics`).
mutants package:
    cargo mutants -p {{ package }} -- --locked

# Build an auditable release binary with embedded SBOM metadata.
build-auditable:
    cargo auditable build --release --locked --bin studio

# Install required third-party CLI tools via cargo-binstall.
setup-tools:
    cargo binstall -y \
        cargo-nextest \
        cargo-deny \
        cargo-shear \
        cargo-vet \
        cargo-hack \
        cargo-mutants \
        cargo-auditable \
        taplo-cli \
        typos-cli \
        jscpd

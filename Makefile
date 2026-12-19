# gh-to-forgejo. `make` builds (after gc), `make test` runs every test.
GC_DAYS ?= 14
GC_DOCKER_KEEP ?= 40GB
export GC_DAYS

.PHONY: build release test lint fmt fmt-check check gc gc-incremental gc-build-dir dry-run help
.DEFAULT_GOAL := build

build: gc ## Debug build (runs gc first)
	cargo build --workspace

release: gc ## Optimised binary at target/release/gh-to-forgejo
	cargo build --release --locked -p gh-to-forgejo

test: gc-incremental ## All tests (deterministic: local mock servers, no network)
	cargo test --workspace --locked

lint: gc-incremental ## Clippy, warnings are errors
	cargo clippy --workspace --all-targets --locked -- -D warnings

fmt: ## Format
	cargo fmt --all

fmt-check: ## Check formatting
	cargo fmt --all --check

check: fmt-check lint test ## What CI runs

dry-run: ## Show what a sync would do, changing nothing (needs the env vars in README)
	cargo run -q -p gh-to-forgejo -- --dry-run

gc: gc-incremental gc-build-dir ## Prune stale target/ output and Docker build cache; never fails
	@if command -v cargo-sweep >/dev/null; then \
		cargo sweep --time $(GC_DAYS) >/dev/null || true; \
	else \
		echo "gc: cargo-sweep is not installed (cargo install cargo-sweep --locked)"; \
	fi
	@if docker info >/dev/null 2>&1; then \
		docker builder prune -f --max-used-space $(GC_DOCKER_KEEP) >/dev/null || true; \
	else \
		echo "gc: Docker is not running; build cache not pruned"; \
	fi

gc-incremental: ## Cap target/*/incremental; skips a profile that is building
	@scripts/gc-incremental.sh

gc-build-dir: ## Prune build/<crate>/<hash>/ dirs idle for GC_DAYS
	@scripts/gc-build-dir.sh

help: ## List targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "%-16s %s\n", $$1, $$2}'

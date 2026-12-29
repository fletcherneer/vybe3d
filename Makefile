# vybe3d developer entry points. Run `make help` for the list.
#
# The original Bryce 3D CD image is needed once, to extract assets and the original program
# (both stay out of git). Override the paths if yours differ:
#   make run ISO=~/Downloads/Bryce3DCD.iso DATA=/somewhere/else

ISO  ?= Bryce3DCD.iso
DATA ?= re/extracted

# rustup installs cargo here; make sure it's found even in a fresh shell.
export PATH := $(HOME)/.cargo/bin:$(PATH)

STAMP := $(DATA)/.extracted

.PHONY: help run dev extract reextract build test bench lint fmt decompile clean clean-data

help: ## Show this help
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk 'BEGIN{FS=":.*## "}{printf "  make %-10s %s\n", $$1, $$2}'

run: $(STAMP) ## Build (release) and launch the vybe3d app, extracting the CD first if needed
	VYBE_DATA="$(DATA)" cargo run --release -p vybe-app

dev: $(STAMP) ## Launch a debug build (faster to compile, slower to run)
	VYBE_DATA="$(DATA)" cargo run -p vybe-app

extract: $(STAMP) ## Extract the CD and the installed Bryce program from $(ISO) into $(DATA)

$(STAMP): $(ISO)
	@test -f "$(ISO)" || { echo "error: $(ISO) not found (set ISO=path/to/Bryce3DCD.iso)"; exit 1; }
	cargo run --release -p vybe-tools -- extract "$(ISO)" "$(DATA)"
	@touch "$@"

reextract: clean-data extract ## Wipe and redo the extraction

build: ## Build everything (release)
	cargo build --release --workspace

test: ## Run all tests (CD-based tests skip if nothing is extracted)
	cargo test --workspace

# Capped where systemd can, so a runaway test can't take the machine down.
CAP := $(shell command -v systemd-run >/dev/null 2>&1 && echo systemd-run --user --scope -q -p MemoryMax=12G -p MemorySwapMax=0)

bench: ## Test everything and compare renders with Bryce's, live in the browser (docs/testing.md)
	cargo build --release -p vybe-bench
	$(CAP) target/release/vybe-bench $(ARGS)

lint: ## Format check and clippy with warnings as errors
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings

fmt: ## Format the code
	cargo fmt --all

decompile: $(STAMP) ## Re-run headless Ghidra analysis (needs Ghidra + JDK in ~/tools)
	re/ghidra/analyze.sh

clean: ## Remove build output
	cargo clean

clean-data: ## Delete extracted CD data
	rm -rf "$(DATA)"

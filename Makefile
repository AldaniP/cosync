# CoSync developer tasks.
#
# Deliberately plain shell instead of a build-tool crate: the project targets
# machines with very little free disk, and every extra tool is another thing to
# install and keep updated.
#
# `make help` lists the targets.

CARGO ?= cargo
CARGO_FLAGS ?= --workspace
TARGET_DIR ?= target

.DEFAULT_GOAL := help
.PHONY: help fmt fmt-check lint test check build release clean run sizes demo wan-demo share-demo pair-demo management-demo restart-demo fetch

help: ## Show this help
	@grep -hE '^[a-zA-Z_-]+:.*?## ' $(MAKEFILE_LIST) \
		| awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}'

fetch: ## Fetch dependencies for host only (saves disk from other OS crates)
	$(CARGO) fetch --target x86_64-apple-darwin

demo: ## Run two nodes and show them discovering and pairing
	sh scripts/lan-demo.sh

wan-demo: ## Run two nodes with the local network off, over the relay
	sh scripts/wan-demo.sh

share-demo: ## Run two nodes and transfer files with SHA-256 validation
	sh scripts/share-demo.sh

pair-demo: ## Pair two devices over the relay with a shared code
	sh scripts/pair-demo.sh

management-demo: ## Prove that files land in Downloads/cosystem and that a forgotten device must re-pair
	@echo "Quit the CoSync menu bar app first."
	sh scripts/management-demo.sh

restart-demo: ## Prove that a relay link recovers after one side restarts
	sh scripts/restart-demo.sh

fmt: ## Format the workspace
	$(CARGO) fmt --all

fmt-check: ## Check formatting without writing
	$(CARGO) fmt --all -- --check

lint: ## Run clippy with warnings as errors
	$(CARGO) clippy $(CARGO_FLAGS) --all-targets -- -D warnings

test: ## Run the test suite
	$(CARGO) test $(CARGO_FLAGS)

check: fmt-check lint test ## Everything CI runs

build: ## Build the debug binaries
	$(CARGO) build $(CARGO_FLAGS)

release: ## Build optimised binaries (stripped, size optimised)
	$(CARGO) build $(CARGO_FLAGS) --release

run: ## Run the CLI
	$(CARGO) run -p cosync-daemon --

package-macos: ## Package macOS Menu Bar into minimal .app bundle with ad-hoc signing
	sh scripts/package-macos.sh

download-apk: ## Download the compiled release APK directly from GitHub Actions CI
	bash scripts/download-apk.sh

sizes: ## Report binary sizes and the size of the build cache
	@echo "== binaries =="
	@ls -lh $(TARGET_DIR)/release/cosync $(TARGET_DIR)/release/cosync-macos \
		$(TARGET_DIR)/release/cosync-windows.exe 2>/dev/null \
		|| echo "(release binaries not built yet)"
	@echo
	@echo "== build cache =="
	@du -sh $(TARGET_DIR) 2>/dev/null || echo "(no target dir yet)"
	@echo
	@echo "== free disk =="
	@df -h . | tail -1

clean: ## Remove build artefacts
	$(CARGO) clean

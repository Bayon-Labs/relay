# Relay's everyday commands. `make help` lists them.

FEATURES := --features gpui_platform/runtime_shaders
CARGO    := cargo

.PHONY: help run install test lint clean native voice-setup voice

help: ## List the commands
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  make %-12s %s\n", $$1, $$2}'

run: native ## Build a debug Relay.app and run it
	$(CARGO) build -p vidpipe-app $(FEATURES)
	crates/app/macos/bundle-macos.sh debug
	target/debug/Relay.app/Contents/MacOS/vidpipe

install: native ## Build a release Relay.app and install it in /Applications
	$(CARGO) build --release -p vidpipe-app $(FEATURES)
	crates/app/macos/bundle-macos.sh release
	ditto target/release/Relay.app /Applications/Relay.app
	@echo "Installed /Applications/Relay.app"

test: ## Run every test
	$(CARGO) test --workspace $(FEATURES)

lint: ## Clippy and rustfmt check
	$(CARGO) clippy --workspace --all-targets $(FEATURES) -- -D warnings
	$(CARGO) fmt --all --check

native: ## Build the Dub's native tools (needs cmake)
	native/build.sh

voice-setup: native ## Download the Dub's voice models (about 1.7 GB)
	$(CARGO) run --quiet -p vidpipe-engine-voxpocket -- --install

SCRIPT ?= crates/engine-voxpocket/examples/scene.txt

voice: ## Speak a Khmer script: make voice SCRIPT=scene.txt [ARGS="--redo 3"]
	$(CARGO) run --quiet -p vidpipe-engine-voxpocket -- "$(SCRIPT)" $(ARGS)

clean: ## Delete build output (it's large)
	$(CARGO) clean

PROJECT ?= $(CURDIR)
GPUI_GHOSTTY_DIR ?= $(abspath ../gpui-ghostty)
LOG_LINES ?= 50
DEFAULT_FARCASTER_DATA_DIR := $(if $(XDG_DATA_HOME),$(XDG_DATA_HOME),$(HOME)/.local/share)/farcaster
LOG_FILE ?= $(if $(FARCASTER_DATA_DIR),$(FARCASTER_DATA_DIR),$(DEFAULT_FARCASTER_DATA_DIR))/logs/farcaster.log
TAIL_ARGS ?= -n $(LOG_LINES)
BUMP ?= patch
CARGO_CLEAN_MIN_MIB ?= 1024
CARGO_CLEAN_DRY_RUN ?= 0

.PHONY: run test measure e2e debug release release-local release-debug release-preview release-publish bundle bundle-relaunch package logs cargo-clean check check-flake build-nix

run:
	cargo run -- "$(PROJECT)"

test:
	sh scripts/test.sh

measure:
	FARCASTER_PERF_TRACE=1 sh scripts/test.sh --bin farcaster -- \
		--nocapture --test-threads=1 switch_perf_tests writer_perf_tests offscreen_perf_tests

e2e:
	HARNESS="$(HARNESS)" CASE="$(CASE)" \
		sh scripts/e2e.sh

debug:
	DEBUG=true cargo run -- "$(PROJECT)"

release:
	cargo run --release -- "$(PROJECT)"

release-local:
	cargo \
		--config 'paths = ["$(GPUI_GHOSTTY_DIR)/crates/gpui-ghostty"]' \
		run --release -- "$(PROJECT)"

release-debug:
	DEBUG=true cargo run --release -- "$(PROJECT)"

release-preview:
	cargo release "$(BUMP)" --package farcaster

release-publish:
	cargo release "$(BUMP)" --package farcaster --execute

bundle:
	BUNDLE_FORMATS="$(BUNDLE_FORMATS)" PROJECT="$(PROJECT)" ./scripts/bundle.sh

bundle-relaunch:
	BUNDLE_FORMATS="$(BUNDLE_FORMATS)" PROJECT="$(PROJECT)" ./scripts/bundle.sh --relaunch

package:
	@test -n "$(FORMAT)" || (echo "usage: make package FORMAT=app|dmg|appimage|deb|pacman" >&2; exit 1)
	BUNDLE_FORMATS="$(FORMAT)" ./scripts/bundle.sh

logs:
	@tail $(TAIL_ARGS) "$(LOG_FILE)"

# Preview with make cargo-clean CARGO_CLEAN_DRY_RUN=1.
cargo-clean: export CARGO_CLEAN_MIN_MIB := $(CARGO_CLEAN_MIN_MIB)
cargo-clean: export CARGO_CLEAN_DRY_RUN := $(CARGO_CLEAN_DRY_RUN)
cargo-clean:
	@set -eu; \
	case "$$CARGO_CLEAN_MIN_MIB" in \
		''|*[!0-9]*) echo 'CARGO_CLEAN_MIN_MIB must be a nonnegative integer' >&2; exit 2 ;; \
	esac; \
	case "$$CARGO_CLEAN_DRY_RUN" in \
		0) set -- ;; \
		1) set -- --dry-run ;; \
		*) echo 'CARGO_CLEAN_DRY_RUN must be 0 or 1' >&2; exit 2 ;; \
	esac; \
	found=0; \
	for dir in crates/*/target workgraph/target; do \
		[ -d "$$dir" ] && [ ! -L "$$dir" ] && [ ! -L "$${dir%/target}" ] || continue; \
		usage=$$(du -sk "$$dir"); \
		mib=$$(printf '%s\n' "$$usage" | awk -v min="$$CARGO_CLEAN_MIN_MIB" '$$1 > min * 1024 {printf "%.1f", $$1 / 1024}'); \
		[ -n "$$mib" ] || continue; \
		found=1; \
		printf '%s (%s MiB)\n' "$$dir" "$$mib"; \
		CARGO_BUILD_BUILD_DIR="$$PWD/$$dir" cargo clean --offline --target-dir "$$dir" "$$@"; \
	done; \
	if [ "$$found" = 0 ]; then printf 'No crate targets exceed %s MiB.\n' "$$CARGO_CLEAN_MIN_MIB"; fi

check:
	cargo fmt --check
	$(MAKE) test
	cargo check
	cargo clippy --all-targets -- -D warnings

check-flake:
	nix flake check

build-nix:
	nix build --print-build-logs .#default

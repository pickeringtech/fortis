# Fortis from a checkout. `make` builds it, `make hello` runs a first program, and `make help` lists the rest.
# Nothing here is hidden: each target is the one command that CONTRIBUTING.md explains.
.DEFAULT_GOAL := build
.PHONY: build hello install test help
.PHONY: compile

PYTHON ?= python3
PREFIX ?= $(HOME)/.local
CARGO_BUILD = cargo build --release --manifest-path compiler/Cargo.toml
# touched after each build: a source newer than it means there is something to build
BUILT = compiler/target/release/.built

build: compile ## build Fortis (the first time takes a few minutes)
	@echo "Fortis is built. Run a first program with: make hello"

# Cargo decides what to build. It shows its progress when a source has changed; when none has, only what is wrong.
compile:
	@command -v $(PYTHON) >/dev/null 2>&1 && $(PYTHON) -I -c 'import sys; sys.exit(sys.version_info < (3, 12))' || { echo "Fortis needs Python 3.12 or later: https://www.python.org/downloads/" >&2; exit 1; }
	@command -v cargo >/dev/null 2>&1 || { echo "Fortis is built with Rust. Install it from https://rustup.rs, open a new terminal and run make again." >&2; exit 1; }
	@if [ -e $(BUILT) ] && [ -z "$$(find compiler -path compiler/target -prune -o -newer $(BUILT) -print)" ]; then $(CARGO_BUILD) --quiet; else $(CARGO_BUILD) && { touch $(BUILT) 2>/dev/null || :; }; fi

hello: compile ## run a first program, examples/01_hello.ft
	@bin/fortis run examples/01_hello.ft

install: build ## put the fortis command in PREFIX/bin (~/.local/bin unless you set PREFIX)
	@mkdir -p "$(PREFIX)/bin"
	@ln -sf "$(CURDIR)/bin/fortis" "$(PREFIX)/bin/fortis"
	@echo "$(PREFIX)/bin/fortis runs this checkout. Keep the checkout where it is."

test: ## run the quick checks before you send a change (CONTRIBUTING.md)
	@$(PYTHON) -I conformance/tools/gate.py --tier quick

help: ## list these targets
	@sed -nE 's/^([a-z]+):[^#]*## (.*)/  make \1|\2/p' $(MAKEFILE_LIST) | while IFS='|' read -r target does; do printf '%-16s %s\n' "$$target" "$$does"; done

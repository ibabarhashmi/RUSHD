CARGO ?= cargo
export PATH := $(HOME)/.cargo/bin:$(PATH)

.PHONY: check build test clippy eval doctor handoff handoff-check aar install clean release-check

## check — the acceptance gate. Fails on any red command.
check:
	@./scripts/gate.sh

## release-check — the release gate: the acceptance gate plus the whole-product journey.
## It needs a provider key in the environment, and it costs money: the journey
## calls a real model for every scenario.
release-check: check
	@./scripts/e2e-whole.sh

build:
	$(CARGO) build --release

test:
	$(CARGO) test

clippy:
	$(CARGO) clippy --all-targets -- -D warnings

eval:
	$(CARGO) run --release -- eval all

doctor:
	$(CARGO) run --release -- doctor --strict

## handoff — write HANDOFF.md from real state (run at 60% context).
handoff:
	@./scripts/handoff.sh

## handoff-check — the hard gate: stale handoff fails.
handoff-check:
	@$(CARGO) run --release -- handoff --check

aar:
	$(CARGO) run --release -- aar

## install — put the binary where the harness plugin looks for it.
install: build
	@mkdir -p "$(HOME)/.rushd/bin"
	@cp target/release/rushd "$(HOME)/.rushd/bin/rushd"
	@echo "installed $(HOME)/.rushd/bin/rushd"

clean:
	$(CARGO) clean

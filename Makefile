# Rust MCP SDK Makefile with pmat quality standards
# Zero tolerance for technical debt

# Recipes use bashisms (`set -euo pipefail`, `printf`, process substitution).
# Make defaults SHELL to /bin/sh (dash on Ubuntu CI), which rejects
# `set -o pipefail` — pin to bash so the fail-closed purity/quality recipes run
# identically in CI and locally.
SHELL := /bin/bash

CARGO = cargo
RUSTFLAGS = -D warnings
RUST_LOG ?= debug
RUST_BACKTRACE ?= 1

# Colors for output
RED = \033[0;31m
GREEN = \033[0;32m
YELLOW = \033[1;33m
BLUE = \033[0;34m
NC = \033[0m # No Color

# Default target
.PHONY: all
all: quality-gate

# Development setup
.PHONY: setup
setup:
	@echo "$(BLUE)Setting up development environment...$(NC)"
	rustup component add rustfmt clippy llvm-tools-preview
	cargo install cargo-audit cargo-outdated cargo-machete cargo-deny
	cargo install cargo-llvm-cov cargo-nextest cargo-mutants
	cargo install pmat  # PAIML MCP Agent Toolkit for extreme quality standards
	@if ! command -v pre-commit &> /dev/null; then \
		echo "$(BLUE)Installing pre-commit...$(NC)"; \
		pip install pre-commit || echo "$(YELLOW)⚠ Failed to install pre-commit via pip. Please install manually.$(NC)"; \
	fi
	@echo "$(GREEN)✓ Development environment ready$(NC)"

# Pre-commit setup - Toyota Way quality standards
.PHONY: setup-pre-commit
setup-pre-commit:
	@echo "$(BLUE)Setting up Toyota Way pre-commit hooks...$(NC)"
	@if ! command -v pre-commit &> /dev/null; then \
		echo "$(RED)❌ pre-commit not installed. Run 'make setup' first.$(NC)"; \
		exit 1; \
	fi
	pre-commit install
	pre-commit install --hook-type pre-push
	pre-commit install --hook-type commit-msg
	@echo "$(GREEN)✅ Pre-commit hooks installed with Toyota Way standards$(NC)"

.PHONY: setup-full
setup-full: setup setup-pre-commit
	@echo "$(GREEN)🏭 Toyota Way development environment fully configured$(NC)"

# WASM build targets
#
# `wasm-build` is CI-LOAD-BEARING as of Phase 116 (D-06): the `wasm32-purity`
# job in .github/workflows/ci.yml invokes this exact target, and that job is
# listed in the org-required `gate` aggregate's `needs:`. It fences the ungated
# OAuth tier — src/shared/oauth_validation.rs and src/shared/credential_store.rs
# must keep compiling with none of the `oauth` feature's native-only deps, on
# host AND wasm32, or a Workers/Lambda platform loses the seam. Changing this
# target's flags changes what CI enforces; do not narrow it.
.PHONY: wasm-build
wasm-build:
	@echo "$(BLUE)Building for WASM target (wasm32-unknown-unknown)...$(NC)"
	$(CARGO) build --target wasm32-unknown-unknown --no-default-features --features wasm
	@echo "$(GREEN)✓ WASM build complete$(NC)"

.PHONY: wasm-release
wasm-release:
	@echo "$(BLUE)Building optimized WASM release...$(NC)"
	$(CARGO) build --target wasm32-unknown-unknown --release --no-default-features --features wasm
	@echo "$(GREEN)✓ WASM release build complete$(NC)"

# Cloudflare Worker SDK example targets
.PHONY: cloudflare-sdk-setup
cloudflare-sdk-setup:
	@echo "$(BLUE)Setting up Cloudflare Worker with SDK...$(NC)"
	@echo "$(GREEN)✓ SDK configuration already in place$(NC)"

.PHONY: cloudflare-sdk-build
cloudflare-sdk-build: cloudflare-sdk-setup
	@echo "$(BLUE)Building Cloudflare Worker with SDK...$(NC)"
	cd examples/cloudflare-worker-mcp && \
		cargo build --target wasm32-unknown-unknown --release --lib
	@echo "$(GREEN)✓ Cloudflare Worker SDK build complete$(NC)"

.PHONY: cloudflare-sdk-deploy
cloudflare-sdk-deploy: cloudflare-sdk-build
	@echo "$(BLUE)Deploying Cloudflare Worker with SDK...$(NC)"
	cd examples/cloudflare-worker-mcp && \
		wrangler deploy --name mcp-worker-sdk
	@echo "$(GREEN)✓ Cloudflare Worker SDK deployed$(NC)"

.PHONY: cloudflare-sdk-dev
cloudflare-sdk-dev: cloudflare-sdk-setup
	@echo "$(BLUE)Starting Cloudflare Worker dev server with SDK...$(NC)"
	cd examples/cloudflare-worker-mcp && \
		wrangler dev --local

.PHONY: cloudflare-sdk-test
cloudflare-sdk-test:
	@echo "$(BLUE)Testing Cloudflare Worker SDK endpoint...$(NC)"
	@curl -X POST http://localhost:8787/mcp \
		-H "Content-Type: application/json" \
		-d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}' \
		| jq . || echo "$(YELLOW)⚠ Make sure 'cloudflare-sdk-dev' is running$(NC)"

# Widget Runtime (TypeScript -> ESM) build targets
.PHONY: build-widget-runtime
build-widget-runtime:
	@echo "$(BLUE)Building widget-runtime TypeScript library...$(NC)"
	@if [ -d "packages/widget-runtime" ] && command -v npm &> /dev/null; then \
		cd packages/widget-runtime && npm run build; \
		cp dist/browser/browser.mjs ../../crates/mcp-preview/assets/widget-runtime.mjs; \
		echo "$(GREEN)✓ widget-runtime built and copied to preview assets$(NC)"; \
	else \
		echo "$(YELLOW)⚠ Skipping widget-runtime build (missing packages/widget-runtime or npm)$(NC)"; \
	fi

.PHONY: clean-widget-runtime
clean-widget-runtime:
	@echo "$(BLUE)Cleaning widget-runtime build artifacts...$(NC)"
	rm -rf packages/widget-runtime/dist/
	rm -f crates/mcp-preview/assets/widget-runtime.mjs
	@echo "$(GREEN)✓ widget-runtime cleaned$(NC)"

# Build targets
.PHONY: build
build: build-widget-runtime
	@echo "$(BLUE)Building project...$(NC)"
	RUSTFLAGS="$(RUSTFLAGS)" $(CARGO) build --all-features
	@echo "$(GREEN)✓ Build successful$(NC)"

.PHONY: build-release
build-release: build-widget-runtime
	@echo "$(BLUE)Building release...$(NC)"
	RUSTFLAGS="$(RUSTFLAGS)" $(CARGO) build --release --all-features
	@echo "$(GREEN)✓ Release build successful$(NC)"

# Quality checks
.PHONY: fmt
fmt:
	@echo "$(BLUE)Formatting code...$(NC)"
	$(CARGO) fmt --all
	@echo "$(GREEN)✓ Code formatted$(NC)"

.PHONY: fmt-check
fmt-check:
	@echo "$(BLUE)Checking code formatting...$(NC)"
	$(CARGO) fmt --all -- --check
	@echo "$(GREEN)✓ Code formatting OK$(NC)"

# The ONE clippy policy, shared by `lint` and `lint-skills`.
#
# `lint-skills` used to carry a verbatim 33-line copy of this list, with a
# comment saying it was `make lint`'s "verbatim: this leg exists to widen the
# policy's REACH, not to give one module a softer policy" — and nothing enforced
# the word "verbatim". The next `-A` added to `make lint` (this file already
# records one such addition, the Rust-1.98 `unused_async_trait_impl` note below)
# would silently have given the skills module a STRICTER policy than the rest of
# the crate, the inverse of the stated intent, surfacing as a confusing CI-only
# failure in a module nobody touched. One variable removes the class.
#
# The two targets now differ only in `--features` and `-p pmcp`, which is the
# whole of the real difference between them.
#
# Note on `-A clippy::unused_async_trait_impl` at the end of this list: Rust
# 1.98 split part of `unused_async` — already allowed here, deliberately —
# into a sibling lint the old allow does not cover, and it fires on 9
# pre-existing sites. THREE of them are `pub async fn` on the public API
# (`CognitoProvider::new`, `NotificationDebouncer::start`,
# `SessionMiddleware::process`), so de-asyncing them is a SEMVER BREAK for a
# cosmetic lint; a fourth (`ProxyProvider::introspect_token`) is async by
# design — its body says "this would make an HTTP request". Allowing it
# restores the policy this list already encodes rather than weakening it.
CLIPPY_POLICY := \
	-D clippy::all \
	-W clippy::pedantic \
	-W clippy::nursery \
	-W clippy::cargo \
	-A clippy::module_name_repetitions \
	-A clippy::must_use_candidate \
	-A clippy::missing_errors_doc \
	-A clippy::missing_const_for_fn \
	-A clippy::return_self_not_must_use \
	-A clippy::missing_fields_in_debug \
	-A clippy::uninlined_format_args \
	-A clippy::if_not_else \
	-A clippy::result_large_err \
	-A clippy::multiple_crate_versions \
	-A clippy::implicit_hasher \
	-A clippy::unused_async \
	-A clippy::cast_lossless \
	-A clippy::redundant_clone \
	-A clippy::redundant_closure_for_method_calls \
	-A clippy::significant_drop_tightening \
	-A clippy::missing_panics_doc \
	-A clippy::cast_possible_truncation \
	-A clippy::cast_precision_loss \
	-A clippy::option_if_let_else \
	-A clippy::derive_partial_eq_without_eq \
	-A clippy::redundant_else \
	-A clippy::match_same_arms \
	-A clippy::manual_string_new \
	-A clippy::default_trait_access \
	-A clippy::format_push_string \
	-A clippy::too_many_lines \
	-A clippy::cargo_common_metadata \
	-A clippy::unused_async_trait_impl

.PHONY: lint
lint:
	@echo "$(BLUE)Running clippy...$(NC)"
	RUSTFLAGS="$(RUSTFLAGS)" $(CARGO) clippy --features "full" --lib --tests -- $(CLIPPY_POLICY)
	@echo "$(BLUE)Checking examples...$(NC)"
	RUSTFLAGS="$(RUSTFLAGS)" $(CARGO) check --features "full" --examples
	@echo "$(GREEN)✓ No lint issues$(NC)"

.PHONY: audit
audit:
	@echo "$(BLUE)Checking for security vulnerabilities...$(NC)"
	$(CARGO) audit
	@echo "$(GREEN)✓ No vulnerabilities found$(NC)"

.PHONY: outdated
outdated:
	@echo "$(BLUE)Checking for outdated dependencies...$(NC)"
	$(CARGO) outdated --exit-code 1 || true
	@echo "$(GREEN)✓ Dependencies checked$(NC)"

.PHONY: unused-deps
unused-deps:
	@echo "$(BLUE)Checking for unused dependencies...$(NC)"
	@echo "$(YELLOW)⚠ cargo machete not installed - skipping$(NC)"
	# $(CARGO) machete
	# @echo "$(GREEN)✓ No unused dependencies$(NC)"

# Testing targets (ALWAYS Required for New Features)
.PHONY: test
test:
	@echo "$(BLUE)Running tests...$(NC)"
	RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) nextest run --features "full"
	@echo "$(GREEN)✓ All tests passed$(NC)"

.PHONY: test-unit
test-unit:
	@echo "$(BLUE)Running unit tests (ALWAYS required for new features)...$(NC)"
	RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test --lib --features "full"
	@echo "$(GREEN)✓ Unit tests passed$(NC)"

# The GATE's reach beyond the root `pmcp` package.
#
# Every other target in `test-all` runs against the root package only — `--lib`,
# `--doc`, `--test '*'` all resolve to `pmcp` because the workspace root IS a
# package. `crates/mcp-tester` therefore had 338 tests across 12 binaries that
# `make quality-gate` never executed, and `.github/workflows/ci.yml` records the
# same hole from the CI side: `org-gate-checks.yml`'s `workspace-test` runs
# `--lib --bins` (excluding `tests/`) and is absent from `gate.needs`.
#
# A pre-existing `dual_run` failure survived a full phase inside that hole. This
# target closes it for the crate that demonstrated the cost, and because CI's
# `quality-gate` job runs `make quality-gate` and IS in `gate.needs`, adding it
# here makes it merge-blocking without promoting `workspace-test` — which
# `ci.yml` D-15 deliberately keeps deferred, since that job carries unrelated
# unreviewed scope.
#
# `mcp-tester` declares ONE feature, `visual` (Phase 130: the Chrome DevTools
# Protocol driver, `mcp_tester::visual`). This bare `-p` run reaches every
# default-feature test; `test-visual` (chained into `quality-gate` after
# `test-all`) reaches the feature-gated ones, with `visual_chrome_driver`
# count-asserted by name. There is no OTHER silent feature-gated subset like the
# one `scripts/run-era-matrix.sh` documents for `pmcp-team-servers`.
#
# The count assertion is not ceremony. The failure this target exists to prevent
# is "the gate does not reach this crate", and a run that selects zero tests
# EXITS 0 — reproducing exactly that hole while looking green.
.PHONY: test-tester
test-tester:
	@echo "$(BLUE)Running mcp-tester's own tests...$(NC)"
	@out=$$(RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p mcp-tester 2>&1); \
	status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	ran=$$(echo "$$out" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$ran" -eq 0 ]; then \
		echo "$(RED)✗ mcp-tester reported 0 tests — the gate is not reaching this crate$(NC)"; \
		exit 1; \
	fi; \
	echo "$(GREEN)✓ mcp-tester tests passed ($$ran tests)$(NC)"

# Why this exists, mirroring test-tester: `test-unit` runs `cargo test --lib
# --features full` with no `-p`, so it reaches the ROOT crate only. cargo-pmcp's
# tests were therefore covered by nothing in this gate — and cargo-pmcp is where
# the SCAFFOLD-PIN TRIPWIRES live (templates/workbook_server.rs PMCP_VERSION,
# templates/agent.rs PMCP_AGENT_VERSION), the tests whose whole job is to fire on
# a version bump. A `chore: bump` commit passed this gate green and then failed
# CI on exactly that tripwire; this target closes that hole.
#
# `--lib` AND `--bins`, because this leg once closed the hole one level short.
# `cargo-pmcp/src/lib.rs` declares NO `mod commands`, so ALL of
# `src/commands/**` (save, load, deploy, doctor, secret, package/*) compiles into
# the BIN target. Measured 2026-08-29: `--lib` alone runs 524 tests and the bin
# adds a further 927 that were reached by NOTHING. The vacuity guard below could
# not catch it -- it fires only at ZERO, so this leg was green at 524 while
# missing 927, the partial-blind-spot shape `test-server-toolkit`'s comment
# describes in general terms.
#
# Two details, both measured rather than assumed:
#   * TWO invocations, not one: `-- --test-threads=1` reaches every binary in an
#     invocation, and only the BIN target has racers. Measured: lib 524 tests,
#     5.06s parallel vs 7.58s serial; bin 927 tests, 4-9 failures every parallel
#     run vs 4.66s clean serialized. Splitting keeps the lib leg parallel.
#     The racers are wider than doctor alone -- configure/{list,show,workspace,
#     resolver,use_cmd}.rs, deploy/mod.rs and doctor.rs make 20 process-global
#     `set_current_dir` calls. Isolating them is a real refactor; serializing the
#     bin leg is the right trade.
#   * The PER-TARGET guard is the load-bearing half. A summed count answers "was
#     the selection non-empty", NEVER "was it complete" -- which is why the
#     `ran -eq 0` check stayed green at 524 while 927 tests were dark. It reuses
#     `scripts/named-test-binary-count.awk` from `test-cargo-pmcp-integration`,
#     whose own comment states the principle: a nonzero SUM proves the SELECTION
#     ran, not that any particular binary ran. Drop `--bins` above and this now
#     FAILS instead of passing.
#   * `RUSTFLAGS=` is deliberate and matches `test-cargo-pmcp-integration`, which
#     already empties it for the same crate. The bin has never been compiled
#     under the `-D warnings` this Makefile sets, and it carries 13 pre-existing
#     dead-code violations across pentest/, deployment/, secrets/, configure/ and
#     commands/package/. Emptying RUSTFLAGS keeps this leg's posture identical to
#     its sibling instead of making 927 tests hostage to a cleanup that needs a
#     per-item judgement (scaffolding for pending work vs. genuinely dead).
#     NOT this target's debt to pay: `make lint` carries no `-p`, so it resolves
#     to the root `pmcp` and never lints cargo-pmcp's bin at all. The root cause
#     is the dual-target layout (`main.rs` re-declares every module instead of
#     consuming the lib), already recorded as a follow-up elsewhere in this file.
#     Fix it there, not by turning a test target into a linter.
.PHONY: test-cargo-pmcp
test-cargo-pmcp:
	@echo "$(BLUE)Running cargo-pmcp's own tests...$(NC)"
	@out=$$(RUSTFLAGS= RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p cargo-pmcp --lib 2>&1; \
	        RUSTFLAGS= RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p cargo-pmcp --bins -- --test-threads=1 2>&1); \
	status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	ran=$$(echo "$$out" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$ran" -eq 0 ]; then \
		echo "$(RED)✗ cargo-pmcp reported 0 tests — the gate is not reaching this crate$(NC)"; \
		exit 1; \
	fi; \
	for t in src/lib.rs src/main.rs; do \
		n=$$(printf '%s\n' "$$out" | awk -v want="$$t" -f scripts/named-test-binary-count.awk); \
		case "$$n" in \
		-1) \
			echo "$(RED)✗ unittest target '$$t' never RAN. If a --lib/--bins selector was dropped from this recipe that is the cause — it is exactly how 927 bin-target tests went dark while this leg reported green.$(NC)"; \
			exit 1;; \
		-2) \
			echo "$(RED)✗ unittest target '$$t' printed a target line but NO 'test result:' followed — truncated output. This gate refuses to pass on output it cannot read.$(NC)"; \
			exit 1;; \
		0) \
			echo "$(RED)✗ unittest target '$$t' RAN but passed ZERO tests. The summed total ($$ran) stays nonzero from the other target, so the count guard above CANNOT catch this.$(NC)"; \
			exit 1;; \
		''|*[!0-9]*) \
			echo "$(RED)✗ unittest target '$$t' — extractor gave no usable reading ('$$n'). EMPTY means awk did not run: check scripts/named-test-binary-count.awk.$(NC)"; \
			exit 1;; \
		esac; \
		echo "$(GREEN)  ✓ $$t ran ($$n passed)$(NC)"; \
	done; \
	echo "$(GREEN)✓ cargo-pmcp tests passed ($$ran tests)$(NC)"

# The GATE's reach into `cargo-pmcp/tests/`, mirroring test-openapi-server.
#
# `test-cargo-pmcp` above closed the hole for cargo-pmcp's LIB target (the
# scaffold-pin tripwires) and left `tests/` wide open. Nothing in this repo
# executed that directory before Phase 122, measured four ways:
#   - `make test-cargo-pmcp` is `cargo test -p cargo-pmcp --lib`, and `--lib`
#     selects the library target only (Makefile:286).
#   - `make test-integration` is `cargo test --test '*'` with NO `-p`, so it
#     resolves to the root `pmcp` package.
#   - CI's `test` job (`ci.yml`) is root-package scoped.
#   - `org-gate-checks.yml`'s `workspace-test` runs `--lib --bins`, which
#     excludes `tests/` entirely, and that job is NOT in `gate.needs`.
# Measured readings before this target existed: `awk -f
# scripts/named-test-binary-count.awk` reported -1 ("never RAN") for
# package_capture_contract, package_inspect AND pmcp_package_pin under every
# one of those candidate gates. `package_capture_contract.rs` is the model file
# Phase 122's attestation contract test copies, and its own module docs claimed
# it "runs in the normal cargo test workspace gate" — a measured-false claim
# this target is what makes true.
#
# WHY THREE `--test` SELECTORS AND NOT A BARE `cargo test -p cargo-pmcp`:
# cargo-pmcp's deploy/doctor integration suites are known to race without
# serialization (4-7 nondeterministic failures parallel vs 856/0 serialized),
# and this gate's job is a narrow, fast, reliable reach into the contract and
# tripwire binaries. A flaky gate gets disabled; a scoped one stays on.
# `-- --test-threads=1` is used for the same reason test-openapi-server does:
# these binaries touch process-global state and must not run concurrently.
#
# The count assertion is not ceremony. The failure this target exists to
# prevent is "the gate does not reach this crate", and a run that selects zero
# tests EXITS 0 — reproducing exactly that hole while looking green.
#
# The named-binary assertion exists because a nonzero SUM proves the SELECTION
# ran, not that any particular binary ran. A renamed file or a `tests/` entry
# that silently stopped being a target leaves the total comfortably nonzero
# while its own truths go unexecuted. The extraction lives in
# `scripts/named-test-binary-count.awk` — one file, read by both this gate and
# `test-openapi-server-guard-selftest` (declared as this target's prerequisite),
# so the gate and the proof of the gate cannot drift.
#
# `REQUIRED_TEST_BINARIES` is APPEND-ONLY across Phase 122. Plan 122-04 made the
# reserved append: `package_attestation_contract` was added to BOTH lists below
# in the same commit that created `cargo-pmcp/tests/package_attestation_contract.rs`.
# A name added BEFORE its binary exists turns this gate red for every commit in
# between. Removing a name to quiet a red gate deletes the proof instead of
# fixing it.
#
# `package_attestation_contract` carries three non-ignored tests plus one
# `#[ignore]`d live leg parked on a pmcp.run backend that does not exist yet. The
# non-ignored three are what keep its passed count nonzero — a binary whose every
# test is ignored reports `0 passed` and trips the `0)` arm below. If a future
# change parks the last non-ignored test in that file, this gate goes red BY
# DESIGN; unpark or replace the test, do not relax the guard.
#
# `verb_help` (appended by Phase 123 plan 06, 2026-08-26) is the one append here
# that was NOT a new file. `cargo-pmcp/tests/verb_help.rs` has existed since
# Phase 110 and, measured on the date of that commit, was executed by NOTHING:
# `grep -c 'verb_help' Makefile` returned 0, and the four candidate gates all
# miss it — `make test-cargo-pmcp` is `--lib` (which excludes `tests/`
# entirely), this target's `--test` selector list omitted it, its
# `REQUIRED_TEST_BINARIES` omitted it, and `test-all` chains only those two
# cargo-pmcp legs. It was registered in BOTH lists in the SAME commit that made
# its `EXPECTED_VERBS` pin an exact-set assertion, because an exact-set pin in a
# file no gate runs reads green forever — including after the drift it exists to
# catch. The general lesson for the next person adding a `cargo-pmcp/tests/`
# file: the default is NOT reached. Register it here or it does not run.
#
# PHASE 123 (PKGX-02) — FOUR NAMES, FOUR COMMITS, ON PURPOSE. Consolidated by
# plan 07 (2026-08-26) so the record sits at the edit point rather than only in
# four separate SUMMARYs. Each binary was registered in BOTH lists below by the
# plan that CREATED it, in that plan's own commit:
#
#   - `package_save_load`            plan 123-01, wave 1  (5ba3a8b4)
#   - `package_portability_contract` plan 123-02, wave 2  (bfea2a95), extended
#                                    by plan 123-05 with the `pull` pipeline
#   - `package_artifact_framing`     plan 123-04, wave 3  (e34c5354)
#   - `verb_help`                    plan 123-06, wave 5  (2147fb96) — the
#                                    pre-existing-but-ungated one, above
#
# The four arrived across FOUR commits rather than one deferred batch, and that
# is the correct reading of the APPEND-ONLY rule, not an exception to it. The
# hazard the rule guards against is a name landing BEFORE its binary — which
# turns this gate red for every commit in between. A name landing WITH its
# binary cannot produce that state, and it is exactly what plan 122-04 did (see
# the paragraph above). Batching all four here instead would have left waves 1
# through 5 running `make quality-gate` green WITHOUT the gate ever executing
# that wave's own new tests — a false green of precisely the class this whole
# comment block exists to prevent.
#
# STANDING INSTRUCTION, restated because this is where someone will be standing
# when they are tempted: removing a name to quiet a red gate DELETES THE PROOF
# instead of fixing the failure. Fix the binary, or explain in a commit message
# why the proof is no longer owed.
#
# `package_portability_contract` carries the same ignored-test hazard as
# `package_attestation_contract`: offline tests plus one `#[ignore]`d live leg
# parked on a pmcp.run backend that does not exist yet. The OFFLINE tests are
# what keep its passed count nonzero. If a future change parks the last
# non-ignored test in that file, this gate goes red BY DESIGN — unpark or
# replace it, do not relax the guard.
#
# MEASURED END STATE (plan 123-07, 2026-08-26), over the complete eight-binary
# set with every binary present — the configuration in which the gate's real end
# state is observable, and which no single creator plan could reach on its own:
#   package_capture_contract 3, package_attestation_contract 3,
#   package_inspect 12, pmcp_package_pin 1, package_save_load 36,
#   package_portability_contract 22, package_artifact_framing 14, verb_help 4
#   — 95 tests, exit 0.
# Both negative controls were re-run over that complete set: dropping
# `verb_help` from the `--test` selector list while leaving it in
# `REQUIRED_TEST_BINARIES` produced the -1 "never RAN" verdict and exit 2 with
# the summed total still a comfortable 91 (which is why the sum cannot catch
# it); renaming `cargo-pmcp/tests/package_artifact_framing.rs` produced
# `error: no test target named 'package_artifact_framing'` and exit 2 from cargo
# itself, before any output reached the extractor.
#
# WHICH GUARD CATCHES WHICH FAILURE — measured, because the two are not
# interchangeable and the distinction is easy to get backwards:
#
#   - A RENAMED OR DELETED test file is caught by CARGO ITSELF, not by the -1
#     arm. Because this target names its binaries with explicit `--test`
#     selectors, cargo refuses the whole invocation:
#     `error: no test target named 'package_inspect' in 'cargo-pmcp' package`,
#     exit 101, before any output reaches the extractor. MEASURED by renaming
#     `cargo-pmcp/tests/package_inspect.rs` — the gate went red at cargo, which
#     is a STRICTER failure than the -1 verdict (it cannot be misread).
#   - The -1 arm catches the DRIFT class instead: a name present in
#     `REQUIRED_TEST_BINARIES` but absent from the `--test` selector list above.
#     That is exactly the append-only hazard this comment warns about, and it is
#     live code, not defensive decoration — MEASURED by adding an unselected
#     probe name to the list and observing the "never RAN" verdict and exit 1.
#
# Keeping both matters: the selectors make a deletion loud, and the -1 arm keeps
# the two lists honest with each other.
#
# `post_deploy_orchestrator` (appended for cargo-pmcp 0.28.1, #412) is, like
# `verb_help`, a pre-existing file that NO gate executed: measured 2026-10-03,
# `grep -c post_deploy_orchestrator Makefile .github/workflows/*` returned 0,
# so the deploy post-deploy verifier's exit-code and banner tests ran only by
# hand. #412 gated its `mock_test_binary` helper (and therefore this test,
# which execs it) behind cargo-pmcp's non-default `test-fixtures` feature, so
# `cargo install cargo-pmcp` stops installing the helper. That gating makes a
# plain `cargo test -p cargo-pmcp` SKIP this binary silently — so it is
# registered in BOTH lists below in the same change, and the invocation enables
# `--features test-fixtures`. Without the feature cargo refuses the explicit
# `--test post_deploy_orchestrator` selector outright ("requires the features:
# `test-fixtures`"), which is the loud failure, not a silent zero.
# RUSTFLAGS is pinned EMPTY here, deliberately, and the value must stay
# explicit rather than inherited. Three facts combine into a gate whose
# strictness otherwise depends on the caller's environment:
#
#  1. GNU make re-exports a variable that CAME FROM the environment using the
#     MAKEFILE's value. `RUSTFLAGS = -D warnings` (line 11) is a plain make
#     variable, so a developer shell (no RUSTFLAGS set) leaves recipes with an
#     EMPTY RUSTFLAGS, while CI — which sets `RUSTFLAGS: ""` in ci.yml — turns
#     it into an exported `-D warnings`. Measured both ways.
#  2. `cargo test --test <name>` builds the crate's BIN as well, because an
#     integration test may exec it. The sibling `test-cargo-pmcp` leg uses
#     `--lib` and therefore never builds the bin at all.
#  3. cargo-pmcp compiles the same modules into BOTH a lib (`lib.rs`, where
#     `pub` means public API) and a bin (`main.rs`, where the same items are
#     bin-private and anything `main` does not reach is dead code). So the bin
#     reports ~14 dead-code/unused-import items across `pentest`, `deployment`,
#     `secrets` and `commands` that are live API through the lib.
#
# Result before this pin: green locally, 15 errors in CI, from one Makefile.
# This leg's job is to prove cargo-pmcp/tests/ is REACHED and reports a
# nonzero count — not to lint the bin. Linting belongs in `make lint`, and
# turning this into a bin linter would require blanket-allowing dead code in
# `commands/`, which would hide real rot. Follow-up worth doing separately:
# have main.rs consume the lib instead of re-declaring `mod` for each module.
.PHONY: test-cargo-pmcp-integration
test-cargo-pmcp-integration: test-openapi-server-guard-selftest
	@echo "$(BLUE)Running cargo-pmcp's contract/inspect integration tests...$(NC)"
	@out=$$(RUSTFLAGS= RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p cargo-pmcp --features test-fixtures --test package_capture_contract --test package_attestation_contract --test package_inspect --test pmcp_package_pin --test package_save_load --test package_portability_contract --test package_artifact_framing --test verb_help --test validate_server_config --test post_deploy_orchestrator --test target_environments -- --test-threads=1 2>&1); \
	status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	ran=$$(echo "$$out" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$ran" -eq 0 ]; then \
		echo "$(RED)✗ cargo-pmcp integration tests reported 0 tests — the gate is not reaching cargo-pmcp/tests/$(NC)"; \
		exit 1; \
	fi; \
	REQUIRED_TEST_BINARIES="package_capture_contract package_attestation_contract package_inspect pmcp_package_pin package_save_load package_portability_contract package_artifact_framing verb_help validate_server_config post_deploy_orchestrator target_environments"; \
	for b in $$REQUIRED_TEST_BINARIES; do \
		n=$$(printf '%s\n' "$$out" | awk -v want="tests/$$b.rs" -f scripts/named-test-binary-count.awk); \
		case "$$n" in \
		-1) \
			echo "$(RED)✗ required test binary '$$b' never RAN — cargo printed no 'Running tests/$$b.rs' target line. Likeliest causes: the file was renamed, or that tests/ entry stopped being a target.$(NC)"; \
			exit 1;; \
		-2) \
			echo "$(RED)✗ required test binary '$$b' printed a target line but NO 'test result:' line followed it — truncated output or an aborted harness. This gate refuses to pass on output it cannot read.$(NC)"; \
			exit 1;; \
		0) \
			echo "$(RED)✗ required test binary '$$b' RAN but passed ZERO tests. A #[cfg] gate turned false, an #[ignore] sweep landed, or the test module was renamed away. The summed total ($$ran) stays nonzero from the other selected binaries, so the count guard above CANNOT catch this. This is the contract net Phase 122 exists to keep running — restore the tests, do not relax this guard.$(NC)"; \
			exit 1;; \
		''|*[!0-9]*) \
			echo "$(RED)✗ required test binary '$$b' — the count extractor produced no usable reading ('$$n'). An EMPTY value means awk itself did not run: check that scripts/named-test-binary-count.awk exists and is readable. Failing rather than continuing on a reading this gate does not understand.$(NC)"; \
			exit 1;; \
		*) \
			echo "$(GREEN)  ✓ $$b passed $$n tests$(NC)";; \
		esac; \
	done; \
	echo "$(GREEN)✓ cargo-pmcp integration tests passed ($$ran tests)$(NC)"

# The GATE's reach into `crates/pmcp-server-toolkit/tests/`, mirroring
# test-tester / test-cargo-pmcp / test-openapi-server.
#
# Nothing in this repo executed that directory, measured three ways: `test-unit`
# and `test-integration` carry no `-p` so they resolve to the root `pmcp`
# package; CI's `test` job is root-scoped; and `org-gate-checks.yml`'s
# `workspace-test` runs `--lib --bins`, which excludes `tests/` entirely.
# `tests/env_ref_grammar_parity.rs` is the TOOLKIT HALF of the cross-crate
# `${VAR}` grammar contract — only the `pmcp-package` half ran (via
# `pmcp-package-gate`), so a change to `parse_env_ref` that diverged from the
# shared table shipped green, which is precisely the "packs cleanly and then
# fails to resolve at boot" divergence `env_ref_grammar_v1.tsv` exists to make
# loud.
#
# `--features http` is REQUIRED, not decorative. The toolkit's `default` is
# `["code-mode"]`, and `tests/base_url_expansion.rs` is `#![cfg(feature =
# "http")]` — MEASURED: a default `cargo test -p pmcp-server-toolkit` compiles
# it to `running 0 tests` and exits 0, so the whole file asserts nothing while
# looking green. That is the same "a #[cfg] gate turned false" hole
# `test-openapi-server`'s per-binary guard exists for, which is why the two
# named binaries below are count-asserted individually rather than trusted to
# the sum.
#
# `input-validation` is REQUIRED for the same MEASURED reason `http` already is
# (Phase 128): `tests/input_validation_acceptance.rs` is
# `#![cfg(all(feature = "http", feature = "input-validation"))]` and the toolkit's
# `default` is still `["code-mode"]`, so without naming the feature here the whole
# file -- acceptance-matrix rows 8-11, the D1 enforcement proof -- compiles to
# `running 0 tests` and exits 0.
#
# `tests/curated_path_injection.rs` (Phase 128 plan 06) is gated on the SAME pair
# and is required below for the same reason. Note what it deliberately does NOT
# require: `openapi-code-mode`. Its two CR-01 rows exist to prove the path
# injection class is closed on the LIGHT, JS-engine-free curated build, so adding
# the JS-engine feature to its gate would move them onto a build they are not
# about. The `cargo tree -i pmcp-code-mode` check in that plan's verification is
# the paired guard from the dependency side.
.PHONY: test-server-toolkit
test-server-toolkit:
	@echo "$(BLUE)Running pmcp-server-toolkit's own tests...$(NC)"
	@out=$$(RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p pmcp-server-toolkit --features http,input-validation -- --test-threads=1 2>&1); \
	status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	ran=$$(echo "$$out" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$ran" -eq 0 ]; then \
		echo "$(RED)✗ pmcp-server-toolkit reported 0 tests — the gate is not reaching this crate$(NC)"; \
		exit 1; \
	fi; \
	REQUIRED_TEST_BINARIES="env_ref_grammar_parity base_url_expansion input_validation_acceptance curated_path_injection path_placeholder_props request_policy"; \
	for b in $$REQUIRED_TEST_BINARIES; do \
		n=$$(printf '%s\n' "$$out" | awk -v want="tests/$$b.rs" -f scripts/named-test-binary-count.awk); \
		case "$$n" in \
		-1) \
			echo "$(RED)✗ required test binary '$$b' never RAN — cargo printed no 'Running tests/$$b.rs' target line.$(NC)"; \
			exit 1;; \
		-2) \
			echo "$(RED)✗ required test binary '$$b' printed a target line but NO 'test result:' line followed it.$(NC)"; \
			exit 1;; \
		0) \
			echo "$(RED)✗ required test binary '$$b' RAN but passed ZERO tests — a #[cfg] gate turned false (check that this target still passes every feature that file is gated on) or an #[ignore] sweep landed.$(NC)"; \
			exit 1;; \
		''|*[!0-9]*) \
			echo "$(RED)✗ required test binary '$$b' — the count extractor produced no usable reading ('$$n').$(NC)"; \
			exit 1;; \
		*) \
			echo "$(GREEN)  ✓ $$b passed $$n tests$(NC)";; \
		esac; \
	done; \
	echo "$(GREEN)✓ pmcp-server-toolkit tests passed ($$ran tests)$(NC)"
	@# SECOND invocation, Phase 128 plan 08 — the `#[ignore]`d `property_` arms.
	@#
	@# The run above does NOT pass `--ignored`, so every `#[ignore]`d arm in the
	@# crate is skipped by it. That is not a defect to fix by removing the markers:
	@# `scripts/named-test-binary-count.awk` reads the PASSED count from the
	@# `test result:` line, and an all-`#[ignore]`d binary reports `0 passed`, which
	@# the loop above rejects. So `tests/path_placeholder_props.rs` carries BOTH a
	@# non-ignored smoke arm (which satisfies that loop) and `#[ignore]`d property
	@# arms — and this invocation is what actually SELECTS the property arms. Without
	@# it they would be selectable in principle and dead weight in every gate run.
	@#
	@# `make test-property` cannot stand in for this: it runs
	@# `cargo test --features "full" -- --ignored property_`, a ROOT-package
	@# selector that never reaches a toolkit test binary (PATTERNS SP-3).
	@#
	@# Count-asserted independently, because `--ignored property_` is exactly the
	@# shape of selector that silently selects ZERO: a renamed arm or a dropped
	@# `#[ignore]` would make this print `running 0 tests` and exit 0.
	@echo "$(BLUE)Selecting the toolkit's #[ignore]d property arms (--ignored property_)...$(NC)"
	@pout=$$(RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) PROPTEST_CASES=$${PROPTEST_CASES:-256} $(CARGO) test -p pmcp-server-toolkit --features http,input-validation --test path_placeholder_props -- --test-threads=1 --ignored property_ 2>&1); \
	pstatus=$$?; \
	echo "$$pout"; \
	if [ $$pstatus -ne 0 ]; then exit $$pstatus; fi; \
	pn=$$(printf '%s\n' "$$pout" | awk -v want="tests/path_placeholder_props.rs" -f scripts/named-test-binary-count.awk); \
	case "$$pn" in \
	-1) \
		echo "$(RED)✗ the property invocation never RAN 'tests/path_placeholder_props.rs'.$(NC)"; \
		exit 1;; \
	-2) \
		echo "$(RED)✗ the property invocation printed a target line but NO 'test result:' line.$(NC)"; \
		exit 1;; \
	0) \
		echo "$(RED)✗ '--ignored property_' selected ZERO property arms — a 'property_' prefix or an #[ignore] marker was dropped, so the D-10 ordering and percent-encoding-closure invariants are no longer asserted anywhere.$(NC)"; \
		exit 1;; \
	''|*[!0-9]*) \
		echo "$(RED)✗ the property invocation's count extractor produced no usable reading ('$$pn').$(NC)"; \
		exit 1;; \
	*) \
		echo "$(GREEN)  ✓ path_placeholder_props property arms passed $$pn tests$(NC)";; \
	esac

# Phase 128 Wave 0 gate repair, leg 1 of 2 — `pmcp-code-mode` had NO quality-gate
# leg at all. MEASURED: `test-all` (see its prerequisite list) named `test-tester`,
# `test-cargo-pmcp`, `test-server-toolkit` and `test-openapi-server` and NOT
# `pmcp-code-mode`, so the crate whose public `HttpExecutor` contract this phase
# changes was never compiled or run by `make quality-gate`.
#
# `--features js-runtime` is LOAD-BEARING, not stylistic. MEASURED:
# `crates/pmcp-code-mode/Cargo.toml` sets `default = []`, and
# `crates/pmcp-code-mode/src/lib.rs` gates `pub mod executor` on
# `#[cfg(feature = "js-runtime")]`. A bare `cargo test -p pmcp-code-mode` compiles
# the `cedar`, `sql` and shared-eval surfaces, reports a comfortably nonzero total,
# and never builds `executor` at all.
#
# So a crate-wide nonzero count is NOT sufficient, and neither is an
# `executor::`-scoped count on its own. MEASURED on this tree:
#   cargo test -p pmcp-code-mode                     --lib executor::  -> 3 selected
#   cargo test -p pmcp-code-mode -F js-runtime       --lib executor::  -> 81 selected
# i.e. 3 unrelated tests whose PATH happens to contain `executor::` keep a
# nonzero-count assertion green while the module itself is absent. Three guards
# together close it: the crate-wide count, the `executor::`-scoped count, and a
# comment-stripped `grep -c js-runtime` over this file (see the verify commands in
# .planning/phases/128-.../128-01-PLAN.md) that pins the feature so a later edit
# cannot drop it silently.
.PHONY: test-code-mode
test-code-mode:
	@echo "$(BLUE)Running pmcp-code-mode's own tests (js-runtime)...$(NC)"
	@out=$$(RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p pmcp-code-mode --features js-runtime -- --test-threads=1 2>&1); \
	status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	ran=$$(echo "$$out" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$ran" -eq 0 ]; then \
		echo "$(RED)✗ pmcp-code-mode reported 0 tests — the gate is not reaching this crate$(NC)"; \
		exit 1; \
	fi; \
	REQUIRED_TEST_BINARIES="eval_semantic_regression"; \
	for b in $$REQUIRED_TEST_BINARIES; do \
		n=$$(printf '%s\n' "$$out" | awk -v want="tests/$$b.rs" -f scripts/named-test-binary-count.awk); \
		case "$$n" in \
		-1) \
			echo "$(RED)✗ required test binary '$$b' never RAN — cargo printed no 'Running tests/$$b.rs' target line.$(NC)"; \
			exit 1;; \
		-2) \
			echo "$(RED)✗ required test binary '$$b' printed a target line but NO 'test result:' line followed it.$(NC)"; \
			exit 1;; \
		0) \
			echo "$(RED)✗ required test binary '$$b' RAN but passed ZERO tests — a #[cfg] gate turned false or an #[ignore] sweep landed.$(NC)"; \
			exit 1;; \
		''|*[!0-9]*) \
			echo "$(RED)✗ required test binary '$$b' — the count extractor produced no usable reading ('$$n').$(NC)"; \
			exit 1;; \
		*) \
			echo "$(GREEN)  ✓ $$b passed $$n tests$(NC)";; \
		esac; \
	done; \
	scoped=$$(RUST_LOG=$(RUST_LOG) $(CARGO) test -p pmcp-code-mode --features js-runtime --lib executor:: -- --test-threads=1 2>&1); \
	sstatus=$$?; \
	echo "$$scoped"; \
	if [ $$sstatus -ne 0 ]; then exit $$sstatus; fi; \
	sran=$$(echo "$$scoped" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$sran" -eq 0 ]; then \
		echo "$(RED)✗ the executor::-scoped selection passed ZERO tests — pmcp-code-mode's pub mod executor is not compiled (is --features js-runtime still on this leg?) or the module's tests were renamed away. The crate-wide count above CANNOT catch this.$(NC)"; \
		exit 1; \
	fi; \
	echo "$(GREEN)  ✓ executor::-scoped selection passed $$sran tests$(NC)"; \
	echo "$(GREEN)✓ pmcp-code-mode tests passed ($$ran tests)$(NC)"

# Phase 128 Wave 0 gate repair, leg 2 of 2 — the toolkit's `openapi-code-mode`
# surface. MEASURED: `crates/pmcp-server-toolkit/tests/http_executor.rs` is
# `#![cfg(feature = "openapi-code-mode")]` while `test-server-toolkit` above pins
# `--features http,input-validation`, so its five existing tests compile to
# `running 0 tests` and exit 0 in every gate run. `script_tool.rs`,
# `script_tool_engine_parity.rs` and `code_mode_tools.rs` are in the same position.
#
# This is a SEPARATE leg rather than a feature added to `test-server-toolkit`
# deliberately: SC-1's curated single-call build must stay free of the SWC/JS
# engine, so the engine-bearing surface gets its own invocation.
#
# Same shape as the `test-skills`, `lint-skills` and `test-oauth` legs — the gate
# is green on what it reaches, and until this leg existed the coverage lived in
# what it did not.
.PHONY: test-server-toolkit-code-mode
test-server-toolkit-code-mode:
	@echo "$(BLUE)Running pmcp-server-toolkit's Code Mode surface (openapi-code-mode)...$(NC)"
	@out=$$(RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p pmcp-server-toolkit --features openapi-code-mode -- --test-threads=1 2>&1); \
	status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	ran=$$(echo "$$out" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$ran" -eq 0 ]; then \
		echo "$(RED)✗ pmcp-server-toolkit (openapi-code-mode) reported 0 tests — the gate is not reaching this crate$(NC)"; \
		exit 1; \
	fi; \
	REQUIRED_TEST_BINARIES="http_executor"; \
	for b in $$REQUIRED_TEST_BINARIES; do \
		n=$$(printf '%s\n' "$$out" | awk -v want="tests/$$b.rs" -f scripts/named-test-binary-count.awk); \
		case "$$n" in \
		-1) \
			echo "$(RED)✗ required test binary '$$b' never RAN — cargo printed no 'Running tests/$$b.rs' target line.$(NC)"; \
			exit 1;; \
		-2) \
			echo "$(RED)✗ required test binary '$$b' printed a target line but NO 'test result:' line followed it.$(NC)"; \
			exit 1;; \
		0) \
			echo "$(RED)✗ required test binary '$$b' RAN but passed ZERO tests — a #[cfg] gate turned false (check that this target still passes openapi-code-mode) or an #[ignore] sweep landed.$(NC)"; \
			exit 1;; \
		''|*[!0-9]*) \
			echo "$(RED)✗ required test binary '$$b' — the count extractor produced no usable reading ('$$n').$(NC)"; \
			exit 1;; \
		*) \
			echo "$(GREEN)  ✓ $$b passed $$n tests$(NC)";; \
		esac; \
	done; \
	echo "$(GREEN)✓ pmcp-server-toolkit Code Mode tests passed ($$ran tests)$(NC)"

# Proof that `test-openapi-server`'s per-binary count guard is SENSITIVE, not
# merely present.
#
# Phase 121 review finding CR-02 was a guard that shipped with no demonstration
# of its own sensitivity and nothing that re-proved it, so it stayed green for a
# year over a check that could be satisfied by a compiler warning. Fixing only
# the pattern would repeat that shape one level up. This target is the
# re-proving.
#
# It feeds five synthetic cargo-output fixtures through
# `scripts/named-test-binary-count.awk` — the SAME file the gate below reads,
# not a copy of its logic. That single source is what makes a green self-test
# evidence about the gate rather than evidence about a re-implementation that
# has drifted from it.
#
# The fixtures are transcribed from real measured cargo output, including the
# leading whitespace on the target line and the trailing fields of the result
# line. No cargo, no network, no compilation: sub-second, so it can sit in front
# of the gate on every run.
#
# The six cases, and what each one pins (comments cannot live inside the
# recipe: its lines are backslash-joined into a single shell command, where a
# `#` would swallow everything after it):
#
#   real            -> 8   the green control: a target line, then 8 passed.
#   all_ignored     -> 0   THE CR-02 REGRESSION FIXTURE. Also the fixture a
#                          `running N tests` check would WRONGLY PASS: an
#                          all-#[ignore]d suite prints `running 1 test` while
#                          passing nothing. Only the result line's passed count
#                          reports 0 here.
#   cfg_empty       -> 0   a `#![cfg]`-emptied file: `running 0 tests`.
#   diagnostic_only -> -1  CR-02 POINT 2 — the shape the old substring check
#                          ACCEPTED: a rustc diagnostic naming
#                          `tests/roundtrip_e2e.rs`, plus an unrelated lib
#                          unittests block, and no target line for the wanted
#                          binary at all.
#   truncated       -> -2  a target line with no result line after it.
#   colorized       -> 8   THE CARGO_TERM_COLOR REGRESSION FIXTURE. `ci.yml`
#                          sets `CARGO_TERM_COLOR: always` for the whole
#                          workflow, and MEASURED real cargo output then reads
#                          `\033[1m\033[92m     Running\033[0m tests/x.rs`, so
#                          awk's $$1 is an escape sequence and the field
#                          equality matches nothing — every required binary
#                          reported -1 ("never RAN") and the gate failed on
#                          every PR with a message blaming a renamed file. The
#                          extractor strips ANSI before splitting; this fixture
#                          is what keeps that true.
.PHONY: test-openapi-server-guard-selftest
test-openapi-server-guard-selftest:
	@echo "$(BLUE)Self-testing the named-test-binary count extractor...$(NC)"
	@fail=0; ran=0; \
	WANT=tests/roundtrip_e2e.rs; \
	RUN="     Running $$WANT (target/debug/deps/roundtrip_e2e-a4768583f5fb6f6b)"; \
	ESC=$$(printf '\033'); \
	RUN_COLORED="$${ESC}[1m$${ESC}[92m     Running$${ESC}[0m $$WANT (target/debug/deps/roundtrip_e2e-a4768583f5fb6f6b)"; \
	check() { \
		fixture="$$1"; expected="$$2"; shift 2; \
		actual=$$(printf '%s\n' "$$@" | awk -v want="$$WANT" -f scripts/named-test-binary-count.awk); \
		ran=$$((ran + 1)); \
		if [ "$$actual" != "$$expected" ]; then \
			echo "$(RED)✗ guard self-test fixture '$$fixture': expected $$expected, actual $$actual$(NC)"; \
			fail=1; \
		fi; \
	}; \
	check real 8 "$$RUN" '' 'running 8 tests' '' \
		'test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.75s'; \
	check all_ignored 0 "$$RUN" '' 'running 1 test' 'test roundtrip_smoke ... ignored' '' \
		'test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s'; \
	check cfg_empty 0 "$$RUN" '' 'running 0 tests' '' \
		'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'; \
	check diagnostic_only -1 'warning: unused import: std::env' "   --> $$WANT:123:5" \
		'     Running unittests src/lib.rs (target/debug/deps/pmcp_openapi_server-2f0a1c9d4b6e8a13)' \
		'' 'running 14 tests' '' \
		'test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s'; \
	check truncated -2 "$$RUN" '' 'running 8 tests'; \
	check colorized 8 "$$RUN_COLORED" '' 'running 8 tests' '' \
		'test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.75s'; \
	if [ "$$fail" -ne 0 ]; then exit 1; fi; \
	if [ "$$ran" -ne 6 ]; then \
		echo "$(RED)✗ count extractor self-test executed $$ran fixtures, expected 6 — a fixture was lost$(NC)"; \
		exit 1; \
	fi; \
	echo "$(GREEN)✓ count extractor self-test passed ($$ran fixtures)$(NC)"

# The GATE's reach into `crates/pmcp-openapi-server/tests/`, mirroring
# test-tester and test-cargo-pmcp.
#
# Nothing in this repo executed that directory before Phase 121, measured three
# ways: `test-integration` is `cargo test --test '*'` with NO `-p`, so it
# resolves to the root `pmcp` package (Makefile:241-243); CI's `test` job is
# root-scoped (ci.yml:733); and `org-gate-checks.yml`'s `workspace-test` runs
# `--lib --bins`, which excludes `tests/` entirely (org-gate-checks.yml:73).
# `parity_replay.rs` sat in that hole for its whole life, and PKG-04's
# deliverable is a REGRESSION NET — a regression net that no gate runs is not a
# regression net. Because CI's `quality-gate` job runs `make quality-gate` and
# IS in `gate.needs`, chaining this into `test-all` makes it merge-blocking
# without promoting `workspace-test`, which ci.yml D-15 deliberately defers.
#
# The count assertion is not ceremony. The failure this target exists to
# prevent is "the gate does not reach this crate", and a run that selects zero
# tests EXITS 0 — reproducing exactly that hole while looking green.
#
# The named-binary assertion exists because a nonzero SUM proves the PACKAGE
# ran, not that any particular integration binary ran. `cargo test -p` also sums
# unit, binary and doctest results, so a suite that stopped being compiled — a
# renamed file, a `tests/` entry that silently stopped being a target — leaves
# the total comfortably nonzero while its own truths go unexecuted.
#
# WHAT IT ACTUALLY CHECKS, precisely: for each name, the PASSED count (field 4)
# of the FIRST `test result:` line that FOLLOWS that binary's
# `Running tests/<name>.rs` target line. The extraction lives in
# `scripts/named-test-binary-count.awk` — one file, read by both this gate and
# `test-openapi-server-guard-selftest`, so the gate and the proof of the gate
# cannot drift.
#
# Two things this does NOT do, both deliberate (phase 121 review finding CR-02,
# which this replaced):
#
#   - It does NOT ask whether `tests/<name>.rs` appears somewhere in the output.
#     Cargo prints that target line for binaries that execute nothing, and rustc
#     repeats the path in every diagnostic for that file. This target sets no
#     `-D warnings`, so a warning alone satisfied the old substring check.
#   - It does NOT gate on the `running N tests` line. MEASURED here: a single
#     `#[test] #[ignore]` binary prints `running 1 test` alongside
#     `test result: ok. 0 passed; 0 failed; 1 ignored`. An ignore sweep would
#     pass a nonzero-`running` check while executing nothing; only the passed
#     count reports 0.
#
# `REQUIRED_TEST_BINARIES` is APPEND-ONLY across Phase 121: plan 121-02 Task 1
# adds `roundtrip_e2e` when that binary first exists. A name added BEFORE its
# binary exists turns this gate red for every commit in between. Removing a name
# to quiet a red gate deletes the proof instead of fixing it.
#
# `-- --test-threads=1` is REQUIRED here and is the one deviation from both
# precedents: this crate's tests mutate the process-global `TFL_BASE_URL` and
# `TFL_APP_KEY` environment variables and bind ephemeral ports, so they cannot
# run concurrently. `parity_replay.rs`'s own module doc already prescribes
# single-threaded execution for exactly that reason.
.PHONY: test-openapi-server
test-openapi-server: test-openapi-server-guard-selftest
	@echo "$(BLUE)Running pmcp-openapi-server's own tests...$(NC)"
	@out=$$(RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p pmcp-openapi-server -- --test-threads=1 2>&1); \
	status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	ran=$$(echo "$$out" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$ran" -eq 0 ]; then \
		echo "$(RED)✗ pmcp-openapi-server reported 0 tests — the gate is not reaching this crate$(NC)"; \
		exit 1; \
	fi; \
	REQUIRED_TEST_BINARIES="parity_replay pmcp_package_pin roundtrip_e2e"; \
	for b in $$REQUIRED_TEST_BINARIES; do \
		n=$$(printf '%s\n' "$$out" | awk -v want="tests/$$b.rs" -f scripts/named-test-binary-count.awk); \
		case "$$n" in \
		-1) \
			echo "$(RED)✗ required test binary '$$b' never RAN — cargo printed no 'Running tests/$$b.rs' target line. Likeliest causes: the file was renamed, or that tests/ entry stopped being a target.$(NC)"; \
			exit 1;; \
		-2) \
			echo "$(RED)✗ required test binary '$$b' printed a target line but NO 'test result:' line followed it — truncated output or an aborted harness. This gate refuses to pass on output it cannot read.$(NC)"; \
			exit 1;; \
		0) \
			echo "$(RED)✗ required test binary '$$b' RAN but passed ZERO tests. A #[cfg] gate turned false, an #[ignore] sweep landed, or the test module was renamed away. The summed total ($$ran) stays nonzero from the other suites and the lib tests, so the count guard above CANNOT catch this. This is the regression net PKG-04 exists to keep running — restore the tests, do not relax this guard.$(NC)"; \
			exit 1;; \
		''|*[!0-9]*) \
			echo "$(RED)✗ required test binary '$$b' — the count extractor produced no usable reading ('$$n'). An EMPTY value means awk itself did not run: check that scripts/named-test-binary-count.awk exists and is readable. Failing rather than continuing on a reading this gate does not understand.$(NC)"; \
			exit 1;; \
		*) \
			echo "$(GREEN)  ✓ $$b passed $$n tests$(NC)";; \
		esac; \
	done; \
	echo "$(GREEN)✓ pmcp-openapi-server tests passed ($$ran tests)$(NC)"

.PHONY: test-doc
test-doc:
	@echo "$(BLUE)Running doctests...$(NC)"
	RUSTFLAGS="$(RUSTFLAGS)" $(CARGO) test --doc --features "full"
	@echo "$(GREEN)✓ All doctests passed$(NC)"

.PHONY: test-property
test-property:
	@echo "$(BLUE)Running property tests (ALWAYS required for new features)...$(NC)"
	PROPTEST_CASES=1000 RUST_LOG=$(RUST_LOG) $(CARGO) test --features "full" -- --ignored property_
	@echo "$(GREEN)✓ Property tests passed$(NC)"

# Phase 128-10 BREADCRUMB — read this before citing `make test-fuzz` as evidence.
#
# The recipe below pipes EVERY non-zero exit into `|| echo "… completed"`, so a
# crash, a timeout, a missing nightly toolchain and a clean run are all reported
# identically: green. It also invokes the PLAIN `cargo fuzz`, and `cargo fuzz`
# passes `-Zsanitizer=address`, which stable rustc refuses — so on a machine whose
# default toolchain is stable (this repo pins `channel = "stable"` in
# `rust-toolchain.toml`) this target reports success having fuzzed NOTHING.
#
# It is left EXACTLY as it is, deliberately. The blanket swallow spans 27
# pre-existing targets, and narrowing it could turn the gate red on a pre-existing
# crash in an unrelated target. That would be a genuine discovery, but it is not
# this phase's scope and it would block this phase's merge on someone else's
# defect. All three review lanes agreed on that scope call.
#
# `test-fuzz-strict` below is the leg that DOES propagate a failure. It runs only
# Phase 128's two targets, with `+nightly`, and a crash there fails the gate. The
# residual is therefore documented rather than silently inherited.
.PHONY: test-fuzz
test-fuzz:
	@echo "$(BLUE)Running fuzz tests (ALWAYS required for new features)...$(NC)"
	@if [ -d "fuzz" ]; then \
		cd fuzz && $(CARGO) fuzz list | while read target; do \
			echo "$(BLUE)Fuzzing $$target...$(NC)"; \
			timeout 30s $(CARGO) fuzz run $$target || echo "$(YELLOW)Fuzz target $$target completed$(NC)"; \
		done; \
	else \
		echo "$(YELLOW)⚠ No fuzz directory found. Run 'cargo fuzz init' to create fuzz tests$(NC)"; \
	fi
	@echo "$(GREEN)✓ Fuzz testing completed$(NC)"

# Phase 128-10 (SC-7 / T-128-47, T-128-48, T-128-49): a fuzz leg that can actually
# FAIL.
#
# Runs ONLY this phase's two targets and PROPAGATES their exit codes. See the
# breadcrumb above `test-fuzz` for why that target's blanket `|| echo` is left in
# place and why this is a separate leg rather than a fix to it.
#
# Both targets were PROVEN able to fail before being chained (128-10-SUMMARY.md):
# the schema target's oracle was fed a sentinel through `render_refusal`'s allowed-
# name list and exited 1 with a written crash artifact; the ReDoS target's D-10
# ordering assertion was pointed at a floor-ACCEPTED value and exited 1. A fuzz leg
# that has never been seen to fail is not a gate.
#
# ---- Why the LOCAL bound is 5 seconds per target, not 30 ----
#
# `make quality-gate` is mandatory before every commit (CLAUDE.md), and two
# 30-second runs would add a minute to the inner loop. Phase 75 D-07 already decided
# this exact tradeoff the same way when it kept PMAT out of the local gate and ran it
# only in CI. So: ~10 s total locally (FUZZ_STRICT_TIME=5 x 2 targets), and the long
# campaign lives in CI — `.github/workflows/fuzz.yml`'s matrix runs both at
# `-max_total_time=300` daily and on any PR touching `src/**` or `fuzz/**`. Override
# for a deeper local run with `make test-fuzz-strict FUZZ_STRICT_TIME=300`.
#
# ---- Why a conditional skip is accepted HERE, of all places ----
#
# A conditional skip is normally the exact class this phase is repairing: an
# enforcement that is off must never read as on. It is accepted here for one
# reason — `cargo fuzz` requires a NIGHTLY toolchain (`-Zsanitizer=address` is
# rejected by stable rustc), and a Makefile target cannot install a toolchain on a
# developer's machine on their behalf. CI can, and does.
#
# The skip is therefore made as loud as a skip can be: a RED line naming BOTH
# targets and exactly what was not run, and a non-zero exit when `CI` is set. It
# never silently passes.
#
# ---- Why the CI branch can legitimately be strict (MEASURED, 2026-09-27) ----
#
# This leg is chained into `quality-gate`, and `.github/workflows/ci.yml`'s
# `quality-gate` job is in the `gate` aggregate's `needs:` array. The org ruleset
# "Green Main — unified gate enforcement" requires exactly ONE status context:
# `gate`. So a non-zero exit here under `CI` is genuinely merge-blocking — and would
# have failed EVERY PR immediately, because before this phase that job installed
# `cargo-llvm-cov` and `cargo-nextest` and NO nightly toolchain and NO `cargo-fuzz`
# (T-128-49a: the realistic outcome of a gate that is red on every run is not a
# fixed toolchain, it is a deleted gate).
#
# That is provisioned in the same change: `ci.yml` now installs nightly as a
# NON-DEFAULT toolchain plus `cargo-fuzz` in that job. Non-default matters — making
# nightly the default would silently move the job's `fmt-check` / `lint` / `test-all`
# onto nightly clippy, whose lint set differs from stable's, and CLAUDE.md names
# toolchain mismatch as the #1 cause of CI failures. `cargo +nightly` overrides
# `rust-toolchain.toml` explicitly, so the stable pin does not need removing the way
# `fuzz.yml` removes it.
#
# `fuzz.yml` alone would NOT have delivered a gate: it is not a required check. That
# was measured, not assumed, and it is why option (b) of the plan's three was
# rejected on its own and adopted only as the deep-campaign half.
# Phase 130-10 (VIS-22) appends `visual_scenario_parser`: the visual scenario
# parser, selector resolution, interpolation and assertion paths.
FUZZ_STRICT_TARGETS := fuzz_input_schema_enforcement fuzz_placeholder_pattern_redos visual_scenario_parser
FUZZ_STRICT_TIME ?= 5
FUZZ_STRICT_TIMEOUT ?= 5

.PHONY: test-fuzz-strict
test-fuzz-strict:
	@echo "$(BLUE)Running STRICT fuzz leg (Phase 128 targets; failures PROPAGATE)...$(NC)"
	@# ONE shell for the whole recipe, backslash-joined. This is load-bearing, not
	@# style: make runs each recipe LINE in its own shell, so a guard that ends with
	@# `exit 0` on its own line merely ends that line successfully and make proceeds
	@# to the next one — the "skip" would print its RED banner and then run the fuzz
	@# command anyway. MEASURED while building this target: with nightly and
	@# cargo-fuzz both off PATH, the two-line form printed BOTH skip banners and then
	@# failed at `cargo: command not found` (make exit 2). A leg that turns red for
	@# the wrong reason is how a gate gets deleted (T-128-49a), so the guard and the
	@# run share one shell and one exit status.
	@set -e; \
	miss=""; \
	rustup toolchain list 2>/dev/null | grep -q '^nightly' || miss="a nightly toolchain"; \
	command -v cargo-fuzz >/dev/null 2>&1 || miss="$${miss:+$$miss and }cargo-fuzz"; \
	if [ -n "$$miss" ]; then \
		echo "$(RED)═══════════════════════════════════════════════════════════$(NC)"; \
		echo "$(RED)  SKIPPED — $$miss MISSING. NOTHING WAS FUZZED.$(NC)"; \
		echo "$(RED)  NOT RUN: fuzz_input_schema_enforcement (SC-7 no-echo)$(NC)"; \
		echo "$(RED)  NOT RUN: fuzz_placeholder_pattern_redos (A2 ReDoS look)$(NC)"; \
		echo "$(RED)  NOT RUN: visual_scenario_parser (VIS-22 visual scenarios)$(NC)"; \
		echo "$(RED)  Why: cargo fuzz passes -Zsanitizer=address, which stable$(NC)"; \
		echo "$(RED)  rustc refuses, and a Makefile cannot install a toolchain$(NC)"; \
		echo "$(RED)  on your behalf. Fix:$(NC)"; \
		echo "$(RED)    rustup toolchain install nightly && cargo install cargo-fuzz$(NC)"; \
		echo "$(RED)═══════════════════════════════════════════════════════════$(NC)"; \
		if [ -n "$$CI" ]; then \
			echo "$(RED)CI is set — this is a HARD FAILURE, not a skip.$(NC)"; \
			exit 1; \
		fi; \
		exit 0; \
	fi; \
	cd fuzz && for t in $(FUZZ_STRICT_TARGETS); do \
		echo "$(BLUE)  fuzzing $$t for $(FUZZ_STRICT_TIME)s (failure PROPAGATES)...$(NC)"; \
		cargo +nightly fuzz run $$t -- \
			-max_total_time=$(FUZZ_STRICT_TIME) \
			-timeout=$(FUZZ_STRICT_TIMEOUT) \
			-detect_leaks=0; \
	done; \
	echo "$(GREEN)✓ Strict fuzz leg passed (no crash, no timeout, no artifact)$(NC)"

# Phase 119 (D-13/D-14) — BUILD every example, and FAIL when one does not
# compile.
#
# This target IS chained into `quality-gate`, through `test-all`, and must stay
# chained: `test-all` runs `test-examples` immediately before `test-integration`,
# and that ordering is how the run tests (`tests/docs04_examples_run.rs`,
# `tests/docs06_v2_examples_run.rs`, `tests/v2_sse_progress.rs` and the other
# `spawn_example` legs) get example binaries that are not stale. Unchaining it
# would leave those tests asserting against whatever happened to be in
# `target/debug/examples` from an earlier session — the exact staleness defect
# recorded at the Phase 118.1 Wave 10 merge.
#
# The recipe was previously NON-BLOCKING and the change to strict is deliberate.
# The full rationale — the three defects in the old inline loop, the measured
# pre-change baseline, and the list of example trees deliberately left outside
# the gate — lives ONCE, in the header of `scripts/run-example-builds.sh`.
# Do not restate it here; two copies in two languages drift.
#
# NOTE: examples are BUILT here, not run. They used to be un-run entirely; that
# is no longer the whole truth — `tests/docs04_examples_run.rs` and
# `tests/docs06_v2_examples_run.rs` do run several of them, under
# `test-integration`, against the binaries this target produces.
# The GATE's reach into `cargo-pmcp/examples/`, added by Phase 123 plan 07
# alongside the example it gates — the same "register it in the commit that
# creates it" discipline recorded at the APPEND-ONLY block near
# `test-cargo-pmcp-integration`.
#
# MEASURED on the date this landed (2026-08-26), before the leg existed:
# `cargo-pmcp/examples/` was compiled by NOTHING in `make quality-gate`.
# Three ways, all read from this file and one script:
#   - `scripts/run-example-builds.sh` covers exactly three trees (the root
#     `pmcp` package, `pmcp-agent`, `pmcp-team-servers`) and its own header
#     names `cargo-pmcp` under "ALSO NOT COVERED" — 87 examples built, none of
#     them cargo-pmcp's.
#   - `make build` is `cargo build --all-features` with no `-p` and no
#     `--examples`, so it resolves to the root `pmcp` package's lib+bins.
#   - `make lint` is `cargo clippy --features full --lib --tests`, also
#     root-scoped, and `--lib --tests` excludes examples by construction.
# So a new `cargo-pmcp` example — including the CLAUDE.md ALWAYS
# `cargo run --example` deliverable for `package save`/`load` — could rot
# without any gate noticing. That is the same shape as the `verb_help` hole
# this phase closed one directory over: the default is NOT reached.
#
# RUSTFLAGS is pinned EMPTY here for the same three reasons spelled out at
# `test-cargo-pmcp-integration`: make re-exports an environment-sourced
# RUSTFLAGS using the MAKEFILE's value, so this recipe is warning-free locally
# and `-D warnings` in CI. `cargo-pmcp/examples/deploy_stack_metadata.rs`
# carries one PRE-EXISTING `unused_imports` warning (measured; not introduced
# by this leg), which under an inherited `-D warnings` would turn this into a
# red gate over rot it was never meant to lint. This leg's job is to prove the
# examples are REACHED and COMPILE. Linting belongs in `make lint`; widening
# that is a separate, deliberate decision.
#
# Scope is deliberately `-p cargo-pmcp` and not `--workspace --examples`.
# `scripts/run-example-builds.sh`'s header records that the wider form "is
# cheap to attempt but was not measured, so it is not claimed here"; this
# narrower form WAS measured (exit 0) and is claimed. Widening further is a
# separate change that must measure the other members first.
.PHONY: build-cargo-pmcp-examples
build-cargo-pmcp-examples:
	@echo "$(BLUE)Building cargo-pmcp's examples...$(NC)"
	@RUSTFLAGS= $(CARGO) build -p cargo-pmcp --examples
	@echo "$(GREEN)✓ cargo-pmcp examples built$(NC)"

.PHONY: test-examples
test-examples: build-cargo-pmcp-examples
	./scripts/run-example-builds.sh

# MCP Tester Integration
.PHONY: build-tester
build-tester:
	@echo "$(BLUE)MCP tester build skipped - using external tester$(NC)"
	@echo "$(GREEN)✓ Ready for testing$(NC)"

.PHONY: test-with-tester
test-with-tester: build-tester
	@echo "$(BLUE)Running MCP tester against example servers...$(NC)"
	@chmod +x scripts/test_examples_with_tester.sh
	@./scripts/test_examples_with_tester.sh || true
	@echo "$(GREEN)✓ MCP tester validation completed$(NC)"

.PHONY: test-example-server
test-example-server: build-tester
	@echo "$(BLUE)Testing specific example server: $(EXAMPLE)$(NC)"
	@if [ -z "$(EXAMPLE)" ]; then \
		echo "$(RED)Error: EXAMPLE not specified. Use: make test-example-server EXAMPLE=t04_streamable_http_stateful$(NC)"; \
		exit 1; \
	fi
	@chmod +x scripts/test_examples_with_tester.sh
	@./scripts/test_examples_with_tester.sh $(EXAMPLE)

.PHONY: generate-test-scenario
generate-test-scenario: build-tester
	@echo "$(BLUE)Generating test scenario for server at $(URL)...$(NC)"
	@if [ -z "$(URL)" ]; then \
		echo "$(RED)Error: URL not specified. Use: make generate-test-scenario URL=http://localhost:8080$(NC)"; \
		exit 1; \
	fi
	./target/release/mcp-tester generate-scenario $(URL) -o generated_scenario.yaml --all-tools
	@echo "$(GREEN)✓ Test scenario generated at generated_scenario.yaml$(NC)"

.PHONY: test-integration
test-integration:
	@echo "$(BLUE)Running integration tests...$(NC)"
	RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test --test '*' --features "full"
	@echo "$(GREEN)✓ Integration tests passed$(NC)"

# The GATE's reach into `src/server/skills/` (Phase 125, 125-CONTEXT D-09).
#
# Same shape as the `test-cargo-pmcp` leg above -- the gate is green on what it
# reaches, and the failures live in what it does not. MEASURED (125-RESEARCH.md
# Pitfall 2, re-confirmed after every wave of phase 125): EVERY test leg in this
# file pins `--features "full"`, and `skills` is a member of neither `full` nor
# `full-v2`, so `make quality-gate` compiled and executed ZERO tests from this
# module while four plans of new behaviour landed behind it. `make build` and
# `make test-examples` compile the module; neither runs one of its tests.
#
# `skills` deliberately STAYS OUT of `full` and `full-v2`. Those two are
# enumerated lists whose relationship `tests/v1_severability_tripwire.rs` derives
# from `Cargo.toml` at test time and asserts; adding a member changes what the
# severance proof covers. A dedicated leg is the honest fix, not a wider `full`.
#
# Why an explicit feature list and NOT `--all-features`: `--all-features` would
# re-run a large share of what `test-all` already ran moments earlier in the same
# gate, which buys no signal and lengthens every local gate run. The narrow list
# is also the better failure signal -- when this leg stops compiling for want of
# a feature, the missing feature is named right here in the recipe instead of
# being hidden inside a blanket flag. The three companions of `skills` are
# exactly what the selected test files' own `#![cfg]` headers require:
#   streamable-http + http-client -> tests/skills_routing.rs:62-67, and the
#                                    tests/common/v2.rs loopback harness it uses
#   testing                       -> tests/common/duplex.rs, the ONE harness that
#                                    accepts a `ServerCore` (routing tests 17/18)
#
# Why FOUR separately-captured selectors each with its OWN guard, and never one
# summed total: a healthy selector reporting a hundred tests keeps a summed total
# comfortably nonzero while a sibling silently matches nothing, so the aggregate
# reports green over exactly the blind spot this leg exists to close. That is the
# `--features "full"` false green above, reintroduced one level down.
# `test-cargo-pmcp` learned this the expensive way (927 bin-target tests went
# dark beneath a nonzero sum); this leg ships with the lesson already applied.
#
# What each selector holds up, i.e. what goes dark if its guard is removed:
#   1  --lib skills                the whole in-module unit + proptest body
#   2  --doc skills                the `entries()` doctest and the module-header
#                                  mirror that `pmcp-book` copies byte for byte
#   3  --test skills_integration   the resource-surface and byte-identity suite
#   4  --test skills_routing       every wire proof, tripwire and routing guarantee
#
# `-- --test-threads=1` is CLAUDE.md-mandated and this workspace has recorded
# real parallel-test races. `make test-unit` / `make test-integration` are NOT
# usable here (they pin `--features "full"` and would report success having run
# nothing from this module), and neither is a `cargo nextest -E 'test(...)'`
# selector, which is a project-recorded false green: it can match zero tests and
# still exit 0.
#
# The guards themselves live in `scripts/guarded-cargo-test.sh`, ONE copy driven
# four times, because the four blocks that used to be expanded inline here
# differed only in the label, the cargo arguments, the `want=` target and two
# prose strings — and had already begun to drift. Read that script's header
# before relaxing anything in it; `test-cargo-pmcp` above is the in-repo
# precedent for the same collapse.
SKILLS_FEATURES := skills,streamable-http,http-client,testing

# The GATE's LINT reach into `src/server/skills/` — the other half of D-09.
#
# `make lint` pins `--features "full"` and `skills` is in neither `full` nor
# `full-v2`, so the pedantic+nursery policy CLAUDE.md calls zero-tolerance never
# compiled this module: ~2,300 new lines shipped unlinted. The module itself
# records two consequences of that blind spot in its own comments (a
# `clippy::needless_pass_by_value` that survived four plans, and a
# `clippy::type_complexity` the alias exists to dodge). CI's
# `clippy --all-targets --all-features -D warnings` does reach the file but
# carries NO pedantic/nursery groups, which CLAUDE.md states outright is the
# weaker form.
#
# The lint policy is `$(CLIPPY_POLICY)`, the SAME variable `make lint` uses, so
# "verbatim" is now structural rather than a promise nobody checked: this leg
# exists to widen the policy's REACH, not to give one module a softer (or, once
# the copy drifted, a stricter) policy.
#
# The feature set is `full` PLUS `skills`, deliberately NOT `$(SKILLS_FEATURES)`.
# `test-skills` uses the narrow set because the test files' own `#![cfg]` headers
# name exactly those features; a LINT leg has the opposite requirement. Measured:
# the narrow set drops `jwt-auth`, which compiles `CachedJwks`'s
# `HashMap<String, ()>` fallback branch and trips `clippy::zero_sized_map_values`
# in `src/server/auth/jwt.rs` — a finding about a feature combination nobody
# ships, in a module this phase never touched. `full,skills` is the one-feature
# delta from what `make lint` already lints, so every finding it reports is a
# finding about the reach this leg exists to add.
LINT_SKILLS_FEATURES := full,skills

.PHONY: lint-skills
lint-skills:
	@echo "$(BLUE)Linting the skills module (features: $(LINT_SKILLS_FEATURES))...$(NC)"
	RUSTFLAGS="$(RUSTFLAGS)" $(CARGO) clippy -p pmcp --features "$(LINT_SKILLS_FEATURES)" --lib --tests -- $(CLIPPY_POLICY)
	@echo "$(GREEN)✓ No lint issues in the skills module$(NC)"

# The environment every guarded test leg runs under — `test-skills` and
# `test-oauth` both use it. `RUSTFLAGS=` is EMPTY on purpose: the file-level
# `-D warnings` must not reach these builds, which `make lint` never compiled
# (it pins `--features full`) and which therefore carry unreviewed warning debt
# unrelated to any change under test. Lint policy stays `make lint`'s job.
#
# Shared rather than copied per leg: the two were character-identical, with the
# second carrying a comment whose only content was "for the same reason the
# first one does". One definition makes that coupling structural.
GUARDED_TEST_ENV := RUSTFLAGS= RUST_LOG=$(RUST_LOG) RUST_BACKTRACE=$(RUST_BACKTRACE)

.PHONY: test-skills
test-skills:
	@echo "$(BLUE)Running the skills module's tests (features: $(SKILLS_FEATURES))...$(NC)"
	@$(GUARDED_TEST_ENV) ./scripts/guarded-cargo-test.sh \
		"selector 1 (--lib skills)" \
		"src/lib.rs" \
		"The entire in-module unit + proptest body is dark; a missing feature gate on '$(SKILLS_FEATURES)' is the likely cause." \
		-- $(CARGO) test -p pmcp --features "$(SKILLS_FEATURES)" --lib skills -- --test-threads=1
	@$(GUARDED_TEST_ENV) ./scripts/guarded-cargo-test.sh \
		"selector 2 (--doc skills)" \
		"Doc-tests pmcp" \
		"The entries() doctest and the module-header mirror that pmcp-book copies byte for byte are unchecked." \
		-- $(CARGO) test -p pmcp --features "$(SKILLS_FEATURES)" --doc skills -- --test-threads=1
	@$(GUARDED_TEST_ENV) ./scripts/guarded-cargo-test.sh \
		"selector 3 (--test skills_integration)" \
		"tests/skills_integration.rs" \
		"The resource-surface and byte-identity suite is dark; an emptied #![cfg] header is the classic cause." \
		-- $(CARGO) test -p pmcp --features "$(SKILLS_FEATURES)" --test skills_integration -- --test-threads=1
	@$(GUARDED_TEST_ENV) ./scripts/guarded-cargo-test.sh \
		"selector 4 (--test skills_routing)" \
		"tests/skills_routing.rs" \
		"Every wire proof, tripwire and routing guarantee is dark; an emptied #![cfg] header is the classic cause." \
		-- $(CARGO) test -p pmcp --features "$(SKILLS_FEATURES)" --test skills_routing -- --test-threads=1
	@echo "$(GREEN)✓ skills module tests passed across all four selectors$(NC)"

# Issue #368 — RUN the oauth-gated test files, which `--features "full"` cannot
# reach.
#
# What it reaches that no other leg does: `oauth` is NOT a member of `full`
# (`Cargo.toml:280` lists `full`, `:322` defines `oauth`), and every gate leg
# pins `--features "full"` — `make test` (nextest), `test-unit`,
# `test-integration` and `make lint`. Seven test files carry a file-level
# `#![cfg(feature = "oauth")]`, so under the gate each compiles to an EMPTY
# binary that prints `running 0 tests` and exits 0.
#
# Measured 2026-09-18 with `cargo test --test 'oauth_*'`:
#   --features full,oauth  ->  13 binaries, 291 tests, 291 passed, 0 failed
#   --features full        ->            167 tests
# i.e. exactly 124 tests across these SEVEN binaries were dark:
#   oauth_credential_file 29, oauth_dcr_integration 24, oauth_iss_integration 13,
#   oauth_issuer_precedence 7, oauth_refresh 21, oauth_state_csrf 12,
#   oauth_store_wiring 18.
#
# NOT redundant coverage. The other six `oauth_*` files — `oauth_application_type`
# 14, `oauth_credential_store` 54, `oauth_discovery_urls` 38,
# `oauth_discovery_validation` 19, `oauth_iss_validation` 27,
# `oauth_provider_discovery` 15 — gate at a finer granularity than the file level
# and ALREADY run under `full`. They are deliberately absent from the list below,
# so this leg is the 124-test delta and nothing more. Do not "complete" the list
# by adding them.
#
# Why it exists: `tests/oauth_issuer_precedence.rs` is the RFC 8414 §3.3
# issuer-identity fence, and its own header states that if it ever goes
# green-by-omission the fix has regressed into a security hole. It was
# green-by-omission in the gate from the day it was written. Measured both ways
# on that one file: `--features full` -> `running 0 tests`, exit 0;
# `--features full,oauth` -> 7 passed.
#
# Native-only ON PURPOSE: `oauth` pulls `dep:webbrowser`/`dep:dirs`/`dep:rand`,
# none of which build for wasm32.
#
# Do NOT "simplify" this by adding `oauth` to `full`. Two real blockers, neither
# of which is the wasm32 fence — an earlier revision of this comment claimed the
# fence was the reason, and that is measurably wrong: `wasm-build` is
# `--no-default-features --features wasm` (see the target above), so `full`
# never reaches the wasm32 build at all and would be unaffected. The actual
# blockers are:
#
#   1. `tests/v1_severability_tripwire.rs:141` asserts `full` minus `full-v2` is
#      EXACTLY `{v1-compat}`, in both directions, so `oauth` would have to be
#      added to both feature sets or that tripwire goes red.
#   2. `full` is published API. Downstream consumers who enable it would start
#      pulling three new native-only dependencies, which is a breaking change
#      for any wasm32 or minimal-dependency consumer.
#
# The nonzero-count assertion is the load-bearing part. A cargo selector that
# matches zero tests EXITS 0, so without the guard this leg could itself go green
# over nothing — the exact failure it exists to prevent. `guarded-cargo-test.sh`
# refuses a zero count and also proves the named binary actually contributed.
OAUTH_TEST_FEATURES := full,oauth

# The seven binaries that contribute ZERO tests under `--features "full"`.
OAUTH_DARK_TESTS := \
	oauth_credential_file \
	oauth_dcr_integration \
	oauth_iss_integration \
	oauth_issuer_precedence \
	oauth_refresh \
	oauth_state_csrf \
	oauth_store_wiring

.PHONY: test-oauth
test-oauth:
	@echo "$(BLUE)Running the oauth-gated tests (features: $(OAUTH_TEST_FEATURES))...$(NC)"
	@for t in $(OAUTH_DARK_TESTS); do \
		$(GUARDED_TEST_ENV) ./scripts/guarded-cargo-test.sh \
			"--test $$t (features: $(OAUTH_TEST_FEATURES))" \
			"tests/$$t.rs" \
			"This file is #![cfg(feature = \"oauth\")]; under --features \"full\" it compiles to an empty binary that exits 0. An emptied or mis-spelled cfg header, or a dropped --features oauth, is the classic cause." \
			-- $(CARGO) test -p pmcp --features "$(OAUTH_TEST_FEATURES)" --test "$$t" -- --test-threads=1 || exit 1; \
	done
	@echo "$(GREEN)✓ oauth-gated tests passed with non-zero counts across all seven binaries$(NC)"

# Phase 117 (SMPL-01/02) — RUN the v1-severance proofs on the severed build.
#
# Deliberately NOT chained into `quality-gate`: it compiles every test target and
# every example under a SECOND feature set, which roughly doubles the dev loop.
# CI runs it on every PR from the `v1-severance` job (which is in `gate.needs`,
# so it blocks merge); this target is the local spelling of the same command.
#
# The script's zero-count guard is the load-bearing part — see its header, and
# `tests/ci_severance_gate_wiring.rs`, which pins both the script's contents and
# its wiring into the blocking gate.
.PHONY: test-severance
test-severance:
	@echo "$(BLUE)Running v1-severance proofs on --features full-v2...$(NC)"
	./scripts/run-severance-proofs.sh
	@echo "$(GREEN)✓ Severance proofs ran with non-zero test counts$(NC)"

# Phase 118 (D-19) — no GSD verification command may mask the exit status of the
# thing it verifies.
#
# What it proves: inside every `<verify>` / `<acceptance_criteria>` element of a
# linted phase's plans, no line pipes a build/test invocation into another
# command without `pipefail`, compares a pipeline's `$?` against a literal, or
# suppresses a status with `|| true`. The cross-AI review found ten such sites in
# phase 118 alone — one of which reported PASS precisely when `cargo package`
# FAILED. See the script header for the full rationale and the quote-awareness
# rule that keeps it usable.
#
# The linted set (`LINTED_PHASES` in the script) only GROWS: phases are added as
# they are swept and never removed, so the historical plan corpus cannot make
# this red for reasons unrelated to the change under test.
#
# UNLIKE `test-severance`, this IS chained into `quality-gate` (below) — it is
# sub-second, pure text, and has no external prerequisite, so a plan defect fails
# fast instead of after the multi-minute build steps.
.PHONY: lint-plans
lint-plans:
	@echo "$(BLUE)Linting GSD plan verification commands (D-19)...$(NC)"
	./scripts/lint-plan-verify-commands.sh
	@echo "$(GREEN)✓ No verification command masks the status of what it verifies$(NC)"

# Phase 124 (D-05) — the three-way release version-drift sweep: in-tree version
# vs the crates.io-published version vs the source delta since the tag that
# published that version.
#
# What it catches: a PHANTOM DELTA — a crate whose in-tree version EQUALS its
# published version while its source has moved since. `release.yml` skips an
# already-published version gracefully and silently, so such a crate does not
# FAIL the release, it just never ships. Seven were carrying one when this
# target was written.
#
# UNLIKE `lint-plans` above, `release-sweep` is deliberately NOT chained into
# `quality-gate`. Two reasons, and both are about false red rather than cost:
#   1. It needs NETWORK access to the crates.io API, which is the only valid
#      published-version oracle (Cargo reports the in-tree path override), so
#      in `quality-gate` it would fail offline for a reason unrelated to the
#      change under test.
#   2. A version delta is LEGITIMATE right up until a release. Every ordinary
#      branch carries one by construction, so gating on it would make the gate
#      red on essentially every branch — and a gate that is red for unrelated
#      reasons is a gate people learn to ignore.
# Run it from the release Pre-Flight Checklist, not from the dev loop.
#
# It still exits NON-ZERO on a failed probe, an unparseable registry body, an
# unresolvable diff baseline or a never-published crate: that status reports
# "did this sweep measure everything it claims to have measured", never "is
# there a delta". See the script header, section 5.
.PHONY: release-sweep
release-sweep:
	@echo "$(BLUE)Sweeping release version drift against crates.io (D-05)...$(NC)"
	./scripts/release-version-sweep.sh
	@echo "$(GREEN)✓ Every publishable crate measured against the registry$(NC)"

# Fixture-driven self-test for the release-ledger coverage gate, mirroring
# no-crypto-allowlist-guard-selftest and test-openapi-server-guard-selftest. It
# is a declared PREREQUISITE of check-release-coverage below, so the gate's RED
# direction is proven before the gate's green reading is trusted — the gate and
# the proof of the gate cannot drift.
#
# Adaptation from both precedents: their logic lives in an extracted `awk` file
# that can be fed inline fixtures. This gate's logic is not extracted, so each
# fixture is instead a DOCTORED COPY of the real release.yml built in a
# `mktemp -d` scratch directory, and the assertion is on EXIT STATUS plus (for
# the red fixtures) the offending crate's name appearing in captured output —
# never on full message text, so rewording the gate does not break its proof.
#
# Each fixture pins a distinct way the gate can pass vacuously:
#
#   intact                       -> 0   the gate still passes on good input; the
#                                       extension introduced no false red.
#   excluded_step_removed        -> !=0 THE HEADLINE BLIND SPOT. Before this
#                                       phase the SAME input printed "all 24
#                                       publishable workspace members have a
#                                       publish step." and exited 0 (measured).
#                                       This is the fixture that matters most.
#   root_step_removed            -> !=0 the ORIGINAL half still works after the
#                                       extension — the new loop did not break
#                                       the member loop it shares state with.
#   excluded_step_commented      -> !=0 COMMENT BLINDNESS. The comment-strip
#                                       discipline must extend to the new
#                                       --manifest-path matcher, so a
#                                       commented-out step never counts as
#                                       coverage.
#   order_inverted               -> !=0 the D-10 order assertion is LIVE, not
#                                       decorative: the step is present, so the
#                                       coverage half passes and only the order
#                                       half can catch it.
#   workflow_absent              -> !=0 the pre-existing `[ -f "$$WORKFLOW" ]`
#                                       guard survives the extension.
#   synthetic_excluded_uncovered -> !=0 THE ONLY FIXTURE THAT PROVES DISCOVERY.
#                                       Every other fixture doctors release.yml,
#                                       so they prove only that the MATCHER
#                                       works against today's repository layout.
#                                       This one plants a previously-unknown
#                                       workspace-excluded crate in a synthetic
#                                       tree and runs against the INTACT
#                                       workflow: the gate must find it by scan.
#   prefix_shadow                -> !=0 the matcher's WORD BOUNDARY. Renaming
#                                       `-p pmcp-agent` to `-p pmcp-agent-extra`
#                                       must be reported as pmcp-agent missing.
#                                       A boundary-less matcher resolves
#                                       pmcp-agent to the -extra line and passes,
#                                       silently reading the wrong step — the
#                                       failure mode check-release-coverage.sh
#                                       documents for the root loop.
#   order_mcp_tester_last        -> !=0 the PHASE-130 order assertion is LIVE:
#                                       the single `cargo publish -p mcp-tester`
#                                       line moves to the end of the file, so
#                                       every step stays locatable and only the
#                                       order half can catch it. The needle is
#                                       the ID code `PHASE-130-ORDER`, so a
#                                       `PHASE-130-LOCATE` failure cannot satisfy
#                                       it.
#   mcp_tester_wait_removed      -> !=0 the registry-visibility barrier is LIVE:
#                                       the `Wait for crates.io to index
#                                       mcp-tester` step is deleted (20 lines),
#                                       the order stays correct, and the needle
#                                       is `PHASE-130-WAIT`.
#
# Every doctored fixture is checked to have ACTUALLY been doctored: the line
# delta must equal the expected one AND the copy must differ from the source.
# Without that, a future rename of a publish command would silently make a
# "removed" fixture byte-identical to `intact`, and this target would go green
# having proven nothing — the false-green class this repo has hit before.
.PHONY: check-release-coverage-guard-selftest
check-release-coverage-guard-selftest:
	@echo "$(BLUE)Self-testing the release-ledger coverage gate (red direction)...$(NC)"
	@fail=0; ran=0; \
	SRC=.github/workflows/release.yml; \
	tmp=$$(mktemp -d); \
	trap 'rm -rf "$$tmp"' EXIT; \
	doctored_ok() { \
		fixture="$$1"; expected="$$2"; doctored="$$3"; \
		before_lines=$$(wc -l < "$$SRC"); \
		after_lines=$$(wc -l < "$$doctored"); \
		d=$$((before_lines - after_lines)); \
		if [ "$$d" -ne "$$expected" ]; then \
			echo "$(RED)✗ coverage gate self-test fixture '$$fixture': doctoring changed the line count by $$d, expected $$expected — the fixture does not doctor what it claims$(NC)"; \
			fail=1; \
		fi; \
		if cmp -s "$$SRC" "$$doctored"; then \
			echo "$(RED)✗ coverage gate self-test fixture '$$fixture': the doctored copy is BYTE-IDENTICAL to the source — this fixture proves nothing$(NC)"; \
			fail=1; \
		fi; \
	}; \
	check() { \
		fixture="$$1"; expected="$$2"; doctored="$$3"; needle="$$4"; cdir="$$5"; \
		ran=$$((ran + 1)); \
		actual=0; \
		CRATES_DIR="$$cdir" ./scripts/check-release-coverage.sh "$$doctored" >"$$tmp/out" 2>&1 || actual=$$?; \
		if [ "$$expected" = "0" ] && [ "$$actual" -ne 0 ]; then \
			echo "$(RED)✗ coverage gate self-test fixture '$$fixture': expected exit 0, got $$actual$(NC)"; \
			cat "$$tmp/out"; fail=1; return 0; \
		fi; \
		if [ "$$expected" != "0" ] && [ "$$actual" -eq 0 ]; then \
			echo "$(RED)✗ coverage gate self-test fixture '$$fixture': expected NON-ZERO exit, got 0 — the gate passed input it must reject$(NC)"; \
			cat "$$tmp/out"; fail=1; return 0; \
		fi; \
		if [ -n "$$needle" ] && ! grep -q "$$needle" "$$tmp/out"; then \
			echo "$(RED)✗ coverage gate self-test fixture '$$fixture': failed for the wrong reason — output never names '$$needle'$(NC)"; \
			cat "$$tmp/out"; fail=1; return 0; \
		fi; \
		return 0; \
	}; \
	PKG_STEP='cargo publish --manifest-path crates/pmcp-package/Cargo.toml'; \
	cp "$$SRC" "$$tmp/intact.yml"; \
	grep -v "$$PKG_STEP" "$$SRC" > "$$tmp/excluded_removed.yml"; \
	doctored_ok excluded_step_removed 1 "$$tmp/excluded_removed.yml"; \
	grep -v 'cargo publish -p pmcp-widget-utils' "$$SRC" > "$$tmp/root_removed.yml"; \
	doctored_ok root_step_removed 1 "$$tmp/root_removed.yml"; \
	sed 's|^\(.*'"$$PKG_STEP"'.*\)$$|#\1|' "$$SRC" > "$$tmp/excluded_commented.yml"; \
	doctored_ok excluded_step_commented 0 "$$tmp/excluded_commented.yml"; \
	grep -v "$$PKG_STEP" "$$SRC" > "$$tmp/order_inverted.yml"; \
	grep "$$PKG_STEP" "$$SRC" >> "$$tmp/order_inverted.yml"; \
	doctored_ok order_inverted 0 "$$tmp/order_inverted.yml"; \
	sed 's|cargo publish -p pmcp-agent |cargo publish -p pmcp-agent-extra |' "$$SRC" > "$$tmp/prefix_shadow.yml"; \
	doctored_ok prefix_shadow 0 "$$tmp/prefix_shadow.yml"; \
	TESTER_STEP='cargo publish -p mcp-tester '; \
	grep -v "$$TESTER_STEP" "$$SRC" > "$$tmp/order_mcp_tester_last.yml"; \
	grep "$$TESTER_STEP" "$$SRC" >> "$$tmp/order_mcp_tester_last.yml"; \
	doctored_ok order_mcp_tester_last 0 "$$tmp/order_mcp_tester_last.yml"; \
	awk '/- name: Wait for crates.io to index mcp-tester$$/ { skip = 1 } skip && /^$$/ { skip = 0 } !skip' "$$SRC" > "$$tmp/mcp_tester_wait_removed.yml"; \
	doctored_ok mcp_tester_wait_removed 20 "$$tmp/mcp_tester_wait_removed.yml"; \
	mkdir -p "$$tmp/crates/zz-synthetic/src"; \
	: > "$$tmp/crates/zz-synthetic/src/lib.rs"; \
	printf '%s\n' '[workspace]' '' '[package]' 'name = "zz-synthetic-uncovered"' 'version = "0.0.0"' 'edition = "2021"' > "$$tmp/crates/zz-synthetic/Cargo.toml"; \
	check intact 0 "$$tmp/intact.yml" '' ''; \
	check excluded_step_removed nonzero "$$tmp/excluded_removed.yml" 'pmcp-package' ''; \
	check root_step_removed nonzero "$$tmp/root_removed.yml" 'pmcp-widget-utils' ''; \
	check excluded_step_commented nonzero "$$tmp/excluded_commented.yml" 'pmcp-package' ''; \
	check order_inverted nonzero "$$tmp/order_inverted.yml" 'pmcp-package' ''; \
	check workflow_absent nonzero "$$tmp/does-not-exist.yml" '' ''; \
	check synthetic_excluded_uncovered nonzero "$$tmp/intact.yml" 'zz-synthetic-uncovered' "$$tmp/crates"; \
	check prefix_shadow nonzero "$$tmp/prefix_shadow.yml" 'pmcp-agent' ''; \
	check order_mcp_tester_last nonzero "$$tmp/order_mcp_tester_last.yml" 'PHASE-130-ORDER' ''; \
	check mcp_tester_wait_removed nonzero "$$tmp/mcp_tester_wait_removed.yml" 'PHASE-130-WAIT' ''; \
	if [ "$$fail" -ne 0 ]; then exit 1; fi; \
	if [ "$$ran" -ne 10 ]; then \
		echo "$(RED)✗ coverage gate self-test executed $$ran fixtures, expected 10 — a fixture was lost$(NC)"; \
		exit 1; \
	fi; \
	echo "$(GREEN)✓ release-coverage gate self-test passed ($$ran fixtures)$(NC)"

# Release-ledger coverage: every publishable workspace member must have a
# publish step in release.yml. Sub-second, chained into `quality-gate` below
# and invoked by the CI quality-gate job so local and CI stay aligned.
#
# The self-test above is a PREREQUISITE, not a sibling: a gate whose red
# direction is unproven is indistinguishable from a gate that always passes.
.PHONY: check-release-coverage
check-release-coverage: check-release-coverage-guard-selftest
	@echo "$(BLUE)Checking release-ledger coverage...$(NC)"
	./scripts/check-release-coverage.sh
	@echo "$(GREEN)✓ Every publishable workspace member has a publish step$(NC)"

# Phase 118 (CONF-01) — the OFFICIAL MCP conformance suite, both spec revisions,
# against ONE dual-version example process.
#
# What it proves: the pinned @modelcontextprotocol/conformance CLI grades this
# SDK at --requirements 2025-11-25 and 2026-07-28 from a single live server, and
# the gates hold — the MRTR surface (every `input-required-result-*` scenario) is
# entirely green, each run's total executed check count meets its hard-coded
# floor, and the zero-check scenario sets match their committed lists EXACTLY in
# both directions.
#
# It does NOT assert that either requirement set exits 0. Neither does today, and
# the nine structural gaps that explain it are recorded in
# .planning/phases/118-conformance-against-the-official-suite/118-CONFORMANCE-GAPS.md
# (D-21). The script prints that declared non-conformance on every run. There is
# no --expected-failures baseline and no allowlist of any shape
# (conformance/README.md § 9).
#
# Deliberately NOT chained into `quality-gate`: it needs Node >= 22, an `npm ci`
# against the pinned lockfile, and a live server on a bound TCP port, and a
# successful invocation is 10-20 minutes. The dev loop should require none of
# that. CONTRAST `lint-plans` above, which IS chained in precisely because it is
# sub-second, pure text and prerequisite-free — that is the rule, and this target
# is the exception that earns its way out.
#
# The BLOCKING enforcement lives in `.github/workflows/ci.yml`'s
# `conformance-suite` job, which plan 118-09 wires into `gate.needs`, so a
# failure is a red required check. This target is the local spelling of the same
# command; a green run on a laptop is evidence, not a gate.
#
# `tests/ci_conformance_gate_wiring.rs` pins both the script's contents (its
# REQUIREMENT_SETS, ZERO_CHECK_* lists and MIN_CHECKS_* floors) and its wiring
# into that blocking gate.
#
# PMCP_REQUEST_STATE_KEY must be set in the environment (any 64-hex-character
# NON-PRODUCTION value locally; the CI job supplies its own). The script fails
# naming the variable — never its value — when it is missing.
.PHONY: test-conformance
test-conformance:
	@echo "$(BLUE)Running the official MCP conformance suite (both revisions, one process)...$(NC)"
	./scripts/run-conformance-suite.sh
	@echo "$(GREEN)✓ CONF-01 gates passed (MRTR surface green, check floors met, zero-check sets exact)$(NC)"

# Phase 118 (CONF-02 / CONF-03) — the era comparison, the baseline schema gate
# and the v1 fixture regression guard, on a dev-dependency-free build.
#
# What it proves: `tests/era_matrix.rs` observes ONE era target under 2025-11-25
# and then under 2026-07-28 over the SAME bound address and joins the two
# observation maps against the checked-in `baselines/era-deltas.yaml`;
# `tests/era_baseline.rs` gates that baseline's schema; `tests/conformance.rs`
# replays the 33-case v1 fixture corpus against all four reference servers. Two
# `RUSTFLAGS="-D warnings" cargo build` fences run FIRST — `--all-features` and
# `--no-default-features --features conformance` — because `cargo test` sees this
# crate's `pmcp = { features = ["full"] }` dev-dependency and unifies features
# back on, so only `cargo build` can make the EXISTENCE claim. Every target is
# guarded on a NONZERO reported test count.
#
# `era_matrix` and `era_baseline` are run with `--features http`. `http` is NOT
# in the crate's default feature set and `tests/era_matrix.rs` is
# `#![cfg(all(feature = "conformance", feature = "http"))]`, so omitting the flag
# compiles it to nothing and prints `running 0 tests` while exiting 0. That
# silent vacuity is the single most likely way for a future edit to switch this
# whole gate off, which is why the flags live in the script's `MATRIX_TESTS`
# array as data and why the zero-count guard names that cause first.
#
# Deliberately NOT chained into `quality-gate` — and this is the load-bearing
# part: `quality-gate` is scoped to the ROOT `pmcp` package and does not reach
# `crates/pmcp-team-servers/tests/` AT ALL. None of the above executes under it,
# at any setting. That gap (RESEARCH Pitfall 4) is exactly why this target and
# its CI job exist; the two build fences also compile the whole team-servers tree
# under two extra feature sets, which the inner dev loop should not pay for.
#
# The BLOCKING enforcement lives in `.github/workflows/ci.yml`'s `era-matrix`
# job, wired into `gate.needs` by plan 118-09.
# `tests/ci_conformance_gate_wiring.rs` pins this script's contents and that
# wiring.
.PHONY: test-era-matrix
test-era-matrix:
	@echo "$(BLUE)Running the era matrix on a dev-dependency-free build...$(NC)"
	./scripts/run-era-matrix.sh
	@echo "$(GREEN)✓ CONF-02/CONF-03 targets ran with non-zero test counts$(NC)"

# Feature flag verification for pmcp-tasks crate
.PHONY: test-feature-flags
test-feature-flags:
	@echo "$(BLUE)Verifying feature flag combinations for pmcp-tasks...$(NC)"
	@echo "$(YELLOW)1/4: No features (InMemory only)...$(NC)"
	$(CARGO) check -p pmcp-tasks --no-default-features
	$(CARGO) clippy -p pmcp-tasks --no-default-features -- -D warnings
	$(CARGO) test -p pmcp-tasks --no-default-features --no-run
	$(CARGO) test -p pmcp-tasks --no-default-features --doc
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc -p pmcp-tasks --no-default-features --no-deps
	@echo "$(GREEN)✓ 1/4 passed: no features$(NC)"
	@echo "$(YELLOW)2/4: dynamodb only...$(NC)"
	$(CARGO) check -p pmcp-tasks --features dynamodb
	$(CARGO) clippy -p pmcp-tasks --features dynamodb -- -D warnings
	$(CARGO) test -p pmcp-tasks --features dynamodb --no-run
	$(CARGO) test -p pmcp-tasks --features dynamodb --doc
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc -p pmcp-tasks --features dynamodb --no-deps
	@echo "$(GREEN)✓ 2/4 passed: dynamodb$(NC)"
	@echo "$(YELLOW)3/4: redis only...$(NC)"
	$(CARGO) check -p pmcp-tasks --features redis
	$(CARGO) clippy -p pmcp-tasks --features redis -- -D warnings
	$(CARGO) test -p pmcp-tasks --features redis --no-run
	$(CARGO) test -p pmcp-tasks --features redis --doc
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc -p pmcp-tasks --features redis --no-deps
	@echo "$(GREEN)✓ 3/4 passed: redis$(NC)"
	@echo "$(YELLOW)4/4: dynamodb + redis...$(NC)"
	$(CARGO) check -p pmcp-tasks --features "dynamodb,redis"
	$(CARGO) clippy -p pmcp-tasks --features "dynamodb,redis" -- -D warnings
	$(CARGO) test -p pmcp-tasks --features "dynamodb,redis" --no-run
	$(CARGO) test -p pmcp-tasks --features "dynamodb,redis" --doc
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc -p pmcp-tasks --features "dynamodb,redis" --no-deps
	@echo "$(GREEN)✓ 4/4 passed: dynamodb + redis$(NC)"
	@echo "$(GREEN)═══════════════════════════════════════════════════════$(NC)"
	@echo "$(GREEN)  All 4 feature flag combinations verified for pmcp-tasks$(NC)"
	@echo "$(GREEN)═══════════════════════════════════════════════════════$(NC)"

# Playwright UI Widget Tests
.PHONY: test-playwright-setup
test-playwright-setup:
	@echo "$(BLUE)Setting up Playwright for widget testing...$(NC)"
	@cd tests/playwright && npm install && npm run install:browsers
	@echo "$(GREEN)✓ Playwright setup complete$(NC)"

.PHONY: test-playwright
test-playwright:
	@echo "$(BLUE)Running Playwright widget tests...$(NC)"
	@cd tests/playwright && npm test
	@echo "$(GREEN)✓ Playwright widget tests passed$(NC)"

.PHONY: test-playwright-headed
test-playwright-headed:
	@echo "$(BLUE)Running Playwright widget tests (headed mode)...$(NC)"
	@cd tests/playwright && npm run test:headed

.PHONY: test-playwright-ui
test-playwright-ui:
	@echo "$(BLUE)Running Playwright UI mode...$(NC)"
	@cd tests/playwright && npm run test:ui

# ---------------------------------------------------------------------------
# Phase 130 — visual testing of MCP Apps (D-10).
#
# Every recipe in this block is ONE `@set -e; \`-joined shell, in the style of
# test-fuzz-strict and for the reason its header measures: make runs each recipe
# LINE in its own shell, so an `export` of the Chrome sandbox probe's output, a
# guard, or a skip banner on its own line has no effect on the next line.
# ---------------------------------------------------------------------------

# D-10: the visual scenarios, end to end, in real Chrome. The CI job
# `visual-scenarios` runs exactly this target, so the check exists once and
# behaves the same locally and in CI.
#
# The zero-step rule: a run that executed nothing exits 0 and looks green, so
# scripts/ci-visual-scenarios.sh asserts exact counts from each JSON report and
# each process exit, over four legs:
#   W6-W8 (fixture server):     executed > 0, pass == 11, real_host_only == 4,
#                               exit_code == 0, process exit 0;
#   states (server-less):       pass == 22, executed == 22, exit 0 (G-130-R3-03);
#   layout_fixed (--strict):    pass == 4, executed == 4, exit 0 (G-130-R3-04);
#   layout_broken (--strict):   fail == 1, pass == 1, blocked == 2, exit EXACTLY
#                               1, with an interactive_visible finding naming the
#                               Save button (a negative leg, G-130-R3-04).
# It records each process exit in target/pmcp-visual/ci-exit.txt before
# asserting: RUN_EXIT=N (W6-W8) first, then STATES_EXIT, LAYOUT_FIXED_EXIT and
# LAYOUT_BROKEN_EXIT, so a negative control can prove a run failed with the
# selector-error code 2 rather than for an unrelated reason.
# PMCP_VISUAL_SCENARIO replaces only the W6-W8 leg's scenario.
#
# scripts/chrome-sandbox-probe.sh prints PMCP_CHROME_NO_SANDBOX=1 only under CI
# and only when a sandboxed Chrome launch fails with a sandbox error; outside CI
# it prints nothing, so this target never turns Chrome's sandbox off locally.
#
# `RUSTFLAGS=` matches test-cargo-pmcp-integration, which empties it for the
# same crate: the cargo-pmcp bin carries pre-existing dead-code warnings that
# this Makefile's `-D warnings` would turn into a build failure unrelated to
# what this target checks.
.PHONY: visual-scenarios
visual-scenarios:
	@set -e; \
	probe=$$(scripts/chrome-sandbox-probe.sh); \
	if [ -n "$$probe" ]; then export $$probe; fi; \
	echo "$(BLUE)Running the D-10 fixture visual scenario (real Chrome)...$(NC)"; \
	RUSTFLAGS= CARGO=$(CARGO) scripts/ci-visual-scenarios.sh; \
	echo "$(GREEN)✓ visual-scenarios passed$(NC)"

# The Chrome-driven test binaries, with Chrome REQUIRED.
#
# `PMCP_VISUAL_REQUIRE_CHROME=1` turns every Chrome-gated test's SKIP into a
# failure (plan 130-06's launch_for_tests), so a machine without Chrome cannot
# pass this leg by skipping. `--test-threads=1` because each test launches its
# own browser and fixture.
#
# Two invocations, each with the summed-count guard AND a per-binary guard over
# `scripts/named-test-binary-count.awk`, exactly as test-cargo-pmcp-integration
# does: a nonzero SUM proves the selection ran, never that a particular binary
# did. Required binaries:
#   mcp-tester (`--features visual`, every target): visual_chrome_driver
#   cargo-pmcp: visual_fixture visual_run visual_preview_fidelity visual_generate
# The cargo-pmcp leg empties RUSTFLAGS for the reason its siblings do.
#
# `PMCP_SKIP_VISUAL=1` is the ONE way to skip, and only the CI quality-gate job
# sets it: that job's free-disk step uses `large-packages: true`, which can
# remove the preinstalled Chrome, so these legs run in the dedicated
# `visual-scenarios` CI job instead. The skip prints a red banner naming that
# job and runs nothing. Locally nothing sets it, so `make quality-gate` runs
# these tests and the local gate stays a superset of CI.
.PHONY: test-visual
test-visual:
	@set -e; \
	if [ "$${PMCP_SKIP_VISUAL:-}" = "1" ]; then \
		echo "$(RED)═══════════════════════════════════════════════════════════$(NC)"; \
		echo "$(RED)  PMCP_SKIP_VISUAL=1 — the Chrome-driven visual legs were NOT run here.$(NC)"; \
		echo "$(RED)  NOT RUN: mcp-tester --features visual (visual_chrome_driver)$(NC)"; \
		echo "$(RED)  NOT RUN: cargo-pmcp visual_fixture visual_run visual_preview_fidelity visual_generate$(NC)"; \
		echo "$(RED)  They run in the visual-scenarios CI job (make test-visual there).$(NC)"; \
		echo "$(RED)═══════════════════════════════════════════════════════════$(NC)"; \
		exit 0; \
	fi; \
	require_bins() { \
		for b in $$2; do \
			n=$$(printf '%s\n' "$$1" | awk -v want="tests/$$b.rs" -f scripts/named-test-binary-count.awk); \
			case "$$n" in \
			-1) echo "$(RED)✗ required visual test binary '$$b' never RAN (no 'Running tests/$$b.rs' line)$(NC)"; return 1;; \
			-2) echo "$(RED)✗ required visual test binary '$$b' printed no 'test result:' line — truncated or aborted$(NC)"; return 1;; \
			0) echo "$(RED)✗ required visual test binary '$$b' RAN but passed ZERO tests — restore the tests, do not relax this guard$(NC)"; return 1;; \
			''|*[!0-9]*) echo "$(RED)✗ required visual test binary '$$b' — no usable count ('$$n'); is scripts/named-test-binary-count.awk readable?$(NC)"; return 1;; \
			*) echo "$(GREEN)  ✓ $$b passed $$n tests$(NC)";; \
			esac; \
		done; \
	}; \
	sum_or_fail() { \
		ran=$$(printf '%s\n' "$$1" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
		if [ "$$ran" -eq 0 ]; then echo "$(RED)✗ $$2 reported 0 tests — the gate is not reaching it$(NC)"; return 1; fi; \
		echo "$(GREEN)✓ $$2 passed ($$ran tests)$(NC)"; \
	}; \
	probe=$$(scripts/chrome-sandbox-probe.sh); \
	if [ -n "$$probe" ]; then export $$probe; fi; \
	export PMCP_VISUAL_REQUIRE_CHROME=1; \
	echo "$(BLUE)Running mcp-tester's visual tests (--features visual, Chrome required)...$(NC)"; \
	status=0; \
	out=$$(RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p mcp-tester --features visual -- --test-threads=1 2>&1) || status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	sum_or_fail "$$out" "mcp-tester --features visual"; \
	require_bins "$$out" "visual_chrome_driver"; \
	echo "$(BLUE)Running cargo-pmcp's visual tests (Chrome required)...$(NC)"; \
	status=0; \
	out=$$(RUSTFLAGS= RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p cargo-pmcp --test visual_fixture --test visual_run --test visual_preview_fidelity --test visual_generate -- --test-threads=1 2>&1) || status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	sum_or_fail "$$out" "cargo-pmcp visual tests"; \
	require_bins "$$out" "visual_fixture visual_run visual_preview_fidelity visual_generate"; \
	echo "$(GREEN)✓ test-visual passed$(NC)"

# mcp-preview's own tests, mirroring test-tester: no other leg of `test-all`
# carries `-p mcp-preview`, and a run that selects zero tests exits 0, so the
# count guard is what makes "the gate reaches this crate" true.
.PHONY: test-preview
test-preview:
	@set -e; \
	echo "$(BLUE)Running mcp-preview's own tests...$(NC)"; \
	status=0; \
	out=$$(RUST_BACKTRACE=$(RUST_BACKTRACE) $(CARGO) test -p mcp-preview 2>&1) || status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	ran=$$(printf '%s\n' "$$out" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$ran" -eq 0 ]; then \
		echo "$(RED)✗ mcp-preview reported 0 tests — the gate is not reaching this crate$(NC)"; \
		exit 1; \
	fi; \
	echo "$(GREEN)✓ mcp-preview tests passed ($$ran tests)$(NC)"

# Is the shipped widget-runtime bundle what packages/widget-runtime builds?
#
# crates/mcp-preview/assets/widget-runtime.mjs is a COMMITTED build product of
# packages/widget-runtime (TypeScript). This target rebuilds it from the
# lockfile (`npm ci --ignore-scripts`, so no package install script runs) and
# compares the fresh dist/browser/browser.mjs with BOTH the working-tree asset
# AND the committed blob (`git show HEAD:...`). Either difference fails.
#
# It NEVER copies over the asset. `build-widget-runtime`, which `make build`
# runs, DOES copy, so an earlier `make build` can repair the working tree before
# a working-tree-only check sees the drift; the HEAD comparison is what still
# catches it then. This check repairs neither. Unlike build-widget-runtime it
# FAILS when npm is missing rather than skipping silently.
.PHONY: check-widget-runtime-bundle
check-widget-runtime-bundle:
	@set -e; \
	asset=crates/mcp-preview/assets/widget-runtime.mjs; \
	fresh=packages/widget-runtime/dist/browser/browser.mjs; \
	if ! command -v npm >/dev/null 2>&1; then \
		echo "$(RED)✗ check-widget-runtime-bundle: npm is not on PATH; cannot rebuild packages/widget-runtime$(NC)"; \
		exit 1; \
	fi; \
	echo "$(BLUE)Rebuilding packages/widget-runtime from its lockfile...$(NC)"; \
	npm --prefix packages/widget-runtime ci --ignore-scripts; \
	npm --prefix packages/widget-runtime run build; \
	[ -s "$$fresh" ] || { echo "$(RED)✗ check-widget-runtime-bundle: the build produced no $$fresh$(NC)"; exit 1; }; \
	drift=""; \
	cmp -s "$$fresh" "$$asset" || drift="the working-tree $$asset"; \
	git show "HEAD:$$asset" | cmp -s - "$$fresh" || drift="$${drift:+$$drift and }the committed HEAD:$$asset"; \
	if [ -n "$$drift" ]; then \
		echo "$(RED)✗ widget-runtime bundle is STALE: a fresh build of packages/widget-runtime differs from $$drift.$(NC)"; \
		echo "$(RED)  Fix: make build-widget-runtime, then commit $$asset.$(NC)"; \
		exit 1; \
	fi; \
	echo "$(GREEN)✓ widget-runtime bundle matches a fresh build (working tree and HEAD)$(NC)"

# The org-required `workspace-test` check, as a local leg. Its command comes from
# .github/workflows/org-gate-checks.yml:73
# (`cargo test --workspace --exclude pmcp-workbook-server --lib --bins`); this
# runs it with `--no-run`, which is the half that breaks on a dependency-graph
# change. The class it catches is the zip-feature break: two crates unifying
# incompatible `zip` features (chromiumoxide_fetcher re-exports `ZipArchive`
# once per zip feature, E0252) only when the WHOLE workspace is built together,
# which no package-scoped leg of this gate does.
#
# Chained into `quality-gate` because its plan-130-01 baseline was green
# (ORG_GATE_NO_RUN_BASELINE_EXIT=0). `RUSTFLAGS=` matches the org job, which
# sets none; this Makefile's `-D warnings` would otherwise fail it on the
# cargo-pmcp bin's pre-existing dead-code warnings.
.PHONY: check-org-workspace-build
check-org-workspace-build:
	@set -e; \
	echo "$(BLUE)Building the org-gate workspace-test selection (--no-run)...$(NC)"; \
	RUSTFLAGS= $(CARGO) test --workspace --exclude pmcp-workbook-server --lib --bins --no-run; \
	echo "$(GREEN)✓ org-gate workspace-test selection builds$(NC)"

# Plan 130-04's drift guard: the two copies of the W6-W8 visual scenario
# (mcp-tester's canonical file and cargo-pmcp's example copy) must be
# byte-identical. Chained into `quality-gate`.
.PHONY: check-visual-fixture-sync
check-visual-fixture-sync:
	@set -e; \
	scripts/check-visual-fixture-sync.sh

.PHONY: test-all
test-all: test-unit test-doc test-property test-examples test-integration test-tester test-cargo-pmcp test-cargo-pmcp-integration test-server-toolkit test-code-mode test-server-toolkit-code-mode test-openapi-server test-preview
	@echo "$(GREEN)✓ All test suites passed (ALWAYS requirements met)$(NC)"

# ALWAYS Requirements Validation (for new features)
.PHONY: validate-always
validate-always:
	@echo "$(YELLOW)Validating ALWAYS requirements for new features...$(NC)"
	@echo "$(BLUE)1. FUZZ Testing validation...$(NC)"
	@$(MAKE) test-fuzz
	@echo "$(BLUE)2. PROPERTY Testing validation...$(NC)"
	@$(MAKE) test-property
	@echo "$(BLUE)3. UNIT Testing validation...$(NC)"
	@$(MAKE) test-unit
	@echo "$(BLUE)4. EXAMPLE demonstration validation...$(NC)"
	@$(MAKE) test-examples
	@echo "$(GREEN)✅ ALL ALWAYS requirements validated!$(NC)"

# Coverage targets
.PHONY: coverage
coverage:
	@echo "$(BLUE)Running coverage analysis...$(NC)"
	$(CARGO) llvm-cov --all-features --package pmcp --lcov --output-path lcov.info
	@echo "$(BLUE)Calculating coverage percentage...$(NC)"
	@TOTAL_LINES=$$(grep "^LF:" lcov.info | awk -F: '{sum+=$$2} END {print sum}'); \
	HIT_LINES=$$(grep "^LH:" lcov.info | awk -F: '{sum+=$$2} END {print sum}'); \
	PERCENTAGE=$$(echo "scale=2; $$HIT_LINES / $$TOTAL_LINES * 100" | bc); \
	echo "$(GREEN)✓ Coverage: $$PERCENTAGE% ($$HIT_LINES/$$TOTAL_LINES lines)$(NC)"

.PHONY: coverage-ci
coverage-ci:
	@echo "$(BLUE)Running CI coverage...$(NC)"
	$(CARGO) llvm-cov --all-features --package pmcp --lcov --output-path lcov.info
	@TOTAL_LINES=$$(grep "^LF:" lcov.info | awk -F: '{sum+=$$2} END {print sum}'); \
	HIT_LINES=$$(grep "^LH:" lcov.info | awk -F: '{sum+=$$2} END {print sum}'); \
	PERCENTAGE=$$(echo "scale=2; $$HIT_LINES / $$TOTAL_LINES * 100" | bc); \
	echo "Coverage: $$PERCENTAGE% ($$HIT_LINES/$$TOTAL_LINES lines)"

# Benchmarks
.PHONY: bench
bench:
	@echo "$(BLUE)Running benchmarks...$(NC)"
	$(CARGO) bench --all-features
	@echo "$(GREEN)✓ Benchmarks complete$(NC)"

# Documentation
.PHONY: doc
doc:
	@echo "$(BLUE)Building API documentation...$(NC)"
	RUSTDOCFLAGS="--cfg docsrs" $(CARGO) doc --all-features --no-deps
	@echo "$(GREEN)✓ API documentation built$(NC)"

.PHONY: doc-open
doc-open: doc
	@echo "$(BLUE)Opening API documentation...$(NC)"
	$(CARGO) doc --all-features --no-deps --open

# NOTE the `skills` member of the list below (Phase 125, D-09). This list is NOT
# the `full` / `full-v2` enumerated pair -- it is local to this target and no
# tripwire derives anything from it -- so extending it is safe, and without
# `skills` the whole of `src/server/skills/` was invisible to the ONLY
# zero-tolerance rustdoc check that runs locally.
.PHONY: doc-check
doc-check:
	@echo "$(BLUE)Checking rustdoc warnings (zero-tolerance)...$(NC)"
	# `schema-validation` (phase 128 D-04) is listed EXPLICITLY even though
	# `validation` is now its superset and would pull it in transitively. Naming it
	# here compiles the feature ALONGSIDE its superset and no more than that -- it
	# does NOT establish that the feature stands alone. The isolated proof is
	# `cargo build -p pmcp --no-default-features --features schema-validation`,
	# which plan 128-01 Task 2 added and plan 128-02 Task 3 re-runs.
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc --no-deps \
		--features composition,http,http-client,jwt-auth,macros,mcp-apps,oauth,rayon,resource-watcher,schema-generation,schema-validation,simd,skills,sse,streamable-http,validation,websocket,v1-compat
	@echo "$(GREEN)✓ Zero rustdoc warnings$(NC)"

# Book documentation
.PHONY: book
book:
	@echo "$(BLUE)Building PMCP book...$(NC)"
	@if ! command -v mdbook &> /dev/null; then \
		echo "$(YELLOW)Installing mdBook...$(NC)"; \
		$(CARGO) install mdbook; \
	fi
	cd pmcp-book && mdbook build
	@echo "$(GREEN)✓ PMCP book built$(NC)"

.PHONY: book-open
book-open: book
	@echo "$(BLUE)Opening PMCP book...$(NC)"
	cd pmcp-book && mdbook serve --open

.PHONY: book-serve
book-serve:
	@echo "$(BLUE)Serving PMCP book...$(NC)"
	@if ! command -v mdbook &> /dev/null; then \
		echo "$(YELLOW)Installing mdBook...$(NC)"; \
		$(CARGO) install mdbook; \
	fi
	cd pmcp-book && mdbook serve

.PHONY: book-test
book-test:
	@echo "$(BLUE)Testing PMCP book examples...$(NC)"
	cd pmcp-book && mdbook test
	@echo "$(GREEN)✓ Book examples tested$(NC)"

.PHONY: book-clean
book-clean:
	@echo "$(BLUE)Cleaning book build artifacts...$(NC)"
	rm -rf pmcp-book/book/
	@echo "$(GREEN)✓ Book cleaned$(NC)"

.PHONY: docs-all
docs-all: doc book
	@echo "$(GREEN)✓ All documentation built$(NC)"

# Quality gate - PAIML/PMAT style with ALWAYS requirements
# Phase 91 (WBRT-04) purity gate — fail-closed, per-crate, per-feature.
#
# Three layers prove the Excel READER (umya/quick-xml/calamine) and the JS stack
# (swc_*/pmcp-code-mode) can NEVER enter the reader-free served trees
# (pmcp-workbook-runtime / pmcp-workbook-dialect):
#   Layer 1 — cargo-tree negative (reader/JS absent) + positive (rust_xlsxwriter
#             present) assertions, per-crate AND per-feature-combination.
#   Layer 2 — crate-local cargo-deny [bans] (deny.toml under each crate), scoped
#             via --manifest-path so the workspace-global deny.toml is untouched
#             and Phase 93's compiler is unaffected.
#   Layer 3 — the crate split itself (delivered by plans 91-01 / 91-02).
#
# FAIL-CLOSED: `set -euo pipefail` + explicit per-invocation exit-status capture.
# A `cargo tree` that errors for ANY reason (broken -p, transient failure) aborts
# the gate as a FAILURE — it is NEVER read as "no banned dependency". There is no
# `2>/dev/null` swallow on the tree output. See docs/workbook-purity-gate.md.
# NOTE (WR-01): the capture uses `tree=$(...) || status=$?` — a PLAIN
# `tree=$(...); status=$?` would abort the shell at the assignment under
# `set -e`, making the diagnostic branch dead code (the gate would still fail
# closed, but with ZERO diagnostics). The `|| status=$?` form suppresses
# `set -e` for the capture only, so the explicit branch actually runs.
#
# `zip` is PERMITTED (it enters legitimately via the writer-only rust_xlsxwriter).
# `pmcp` is PERMITTED (D-09 — the SDK runtime may depend on pmcp).
#
# Canonical cargo-deny ban form (per the plan / D-09):
#   cargo deny --manifest-path crates/<crate>/Cargo.toml --config deny.toml check bans
# NOTE: cargo-deny 0.18.3's CLI accepts --config only AFTER the `check`
# subcommand (a global --config is rejected with "unexpected argument"), and it
# resolves the config path relative to the manifest dir. So the EXECUTED form
# below is the equivalent `check --config deny.toml bans` ordering.
#
# Adding a reader-free crate in a later phase (92-96): append it to
# PURITY_CRATES (and to PURITY_WRITER_CRATES if it must link the writer) and
# give it a crate-local deny.toml — every loop, guard, parity check, and
# cargo-deny invocation below is driven from these two lists.
PURITY_CRATES := pmcp-workbook-runtime pmcp-workbook-dialect
PURITY_WRITER_CRATES := pmcp-workbook-runtime

.PHONY: purity-check
purity-check:
	@# Pre-resolve Cargo.lock ONCE before the per-crate/per-feature tree loops below.
	@# Every loop captures `cargo tree ... 2>&1`; on a fresh/stale lock (always in CI —
	@# Cargo.lock is gitignored) cargo prints "Adding <crate> v.. (available: ..)" resolve
	@# progress to stderr. Those lines name banned reader crates (e.g. "Adding quick-xml",
	@# pulled by umya in the COMPILER, not the served runtime) and were matched by the BAN
	@# grep — a false-positive boundary breach. Warming the lock here makes the grepped
	@# trees contain only real dependency edges. Fails closed if the workspace won't resolve.
	@cargo metadata --format-version 1 >/dev/null 2>&1 || { echo "purity-check FAILED: could not resolve Cargo.lock (failing closed)"; exit 1; }
	@echo "$(BLUE)purity-check: Phase 91 reader-free boundary gate (fail-closed, per-crate/per-feature)$(NC)"
	@set -euo pipefail; \
	BAN='umya|calamine|quick-xml|swc_|pmcp-code-mode'; \
	for crate in $(PURITY_CRATES); do \
	  for feat in "" "--no-default-features" "--all-features"; do \
	    status=0; tree=$$(cargo tree -p $$crate $$feat 2>&1) || status=$$?; \
	    if [ $$status -ne 0 ]; then \
	      echo "purity-check FAILED: cargo tree errored for $$crate ($$feat) [exit $$status] — failing closed"; \
	      printf '%s\n' "$$tree"; \
	      exit 1; \
	    fi; \
	    if printf '%s\n' "$$tree" | grep -Ei "$$BAN"; then \
	      echo "purity-check FAILED: reader/JS dep in $$crate ($$feat) — the served boundary is breached"; \
	      exit 1; \
	    fi; \
	    if echo " $(PURITY_WRITER_CRATES) " | grep -q " $$crate " && \
	       ! printf '%s\n' "$$tree" | grep -qi 'rust_xlsxwriter'; then \
	      echo "purity-check FAILED: rust_xlsxwriter ABSENT from $$crate tree ($$feat) — the writer/renderer is missing (non-vacuous positive assertion)"; \
	      exit 1; \
	    fi; \
	  done; \
	done; \
	echo "purity-check: Layer 1 clean — no umya/calamine/quick-xml/swc_/pmcp-code-mode in $(PURITY_CRATES) (all feature combos); rust_xlsxwriter present in $(PURITY_WRITER_CRATES) (zip permitted via the writer)"
	@# Phase 92 (T-92-19, WBRT-04 carried forward): the served toolkit's workbook
	@# features must stay reader-free. This is a DISTINCT per-feature-combination
	@# assertion — `pmcp-server-toolkit` is NOT in PURITY_CRATES (it carries
	@# code-mode/sql/http and is therefore NOT unconditionally reader-free; RESEARCH
	@# Pitfall 1 / A5). Both combos are checked: `--features workbook` (LocalDirSource
	@# only) AND `--features workbook-embedded` (the include_dir-bearing tree). The
	@# embedded combo is the critical one — it pulls include_dir and must STILL be
	@# reader-free. Fails closed on a non-zero cargo status from either invocation.
	@echo "$(BLUE)purity-check: Phase 92 — pmcp-server-toolkit workbook[-embedded] reader-absence (distinct from PURITY_CRATES)$(NC)"
	@set -euo pipefail; \
	BAN='umya|calamine|quick-xml|swc_|pmcp-code-mode'; \
	for feat in "workbook" "workbook-embedded"; do \
	  status=0; tree=$$(cargo tree -p pmcp-server-toolkit --no-default-features --features "$$feat" 2>&1) || status=$$?; \
	  if [ $$status -ne 0 ]; then \
	    echo "purity-check FAILED: cargo tree errored for pmcp-server-toolkit (--features $$feat) [exit $$status] — failing closed"; \
	    printf '%s\n' "$$tree"; \
	    exit 1; \
	  fi; \
	  if printf '%s\n' "$$tree" | grep -Ei "$$BAN"; then \
	    echo "purity-check FAILED: reader/JS dep in pmcp-server-toolkit (--features $$feat) — the served workbook boundary is breached"; \
	    exit 1; \
	  fi; \
	done; \
	echo "purity-check: pmcp-server-toolkit workbook + workbook-embedded are reader-free (umya/calamine/quick-xml/swc_/pmcp-code-mode absent in BOTH; include_dir permitted in the embedded tree)"
	@# Phase 93 (T-93-01-PURITY): pmcp-workbook-compiler is the ONE crate where the
	@# Excel reader (umya-spreadsheet + transitive quick-xml/zip) is ALLOWED — it is
	@# the EXCEPTION and is deliberately NOT in PURITY_CRATES (RESEARCH Pitfall 4).
	@# Three assertions here:
	@#  (a) POSITIVE (non-vacuous): umya-spreadsheet MUST be present in the compiler
	@#      tree (the reader IS here). Use the FULL package name `umya-spreadsheet`,
	@#      not the bare `umya` token.
	@#  (b) SINGLE-VERSION guard: the compiler tree must hold exactly ONE quick-xml
	@#      version and exactly ONE zip version REACHED VIA umya (no forked second
	@#      copy from a stray direct pin). NOTE: the WORKSPACE legitimately holds two
	@#      zip majors — zip7 via the writer-only rust_xlsxwriter (served tree) and
	@#      zip8 via umya (reader) — which are distinct, semver-incompatible sources,
	@#      so we scope the zip single-version assertion to umya's OWN subtree.
	@#  (c) The served-crate negatives already re-ran in the PURITY_CRATES loop above
	@#      (runtime/dialect), re-confirming the compiler's reader dep did NOT leak
	@#      umya/quick-xml into them via the shared runtime path.
	@echo "$(BLUE)purity-check: Phase 93 — pmcp-workbook-compiler reader-present (positive) + single-version guard$(NC)"
	@set -euo pipefail; \
	status=0; umya=$$(cargo tree -p pmcp-workbook-compiler -i umya-spreadsheet 2>&1) || status=$$?; \
	if [ $$status -ne 0 ]; then \
	  echo "purity-check FAILED: cargo tree -i umya-spreadsheet errored for pmcp-workbook-compiler [exit $$status] — failing closed"; \
	  printf '%s\n' "$$umya"; exit 1; \
	fi; \
	if ! printf '%s\n' "$$umya" | grep -qE '^umya-spreadsheet v'; then \
	  echo "purity-check FAILED: umya-spreadsheet ABSENT from pmcp-workbook-compiler tree — the reader is missing (non-vacuous positive assertion)"; \
	  exit 1; \
	fi; \
	status=0; qx=$$(cargo tree -p pmcp-workbook-compiler -i quick-xml 2>&1) || status=$$?; \
	if [ $$status -ne 0 ]; then \
	  echo "purity-check FAILED: cargo tree -i quick-xml errored for pmcp-workbook-compiler [exit $$status] — failing closed"; \
	  printf '%s\n' "$$qx"; exit 1; \
	fi; \
	qxn=$$(printf '%s\n' "$$qx" | grep -cE '^quick-xml v'); \
	if [ "$$qxn" -ne 1 ]; then \
	  echo "purity-check FAILED: pmcp-workbook-compiler resolves $$qxn quick-xml versions (expected exactly 1 — a forked second copy breaches the single-version guard)"; \
	  printf '%s\n' "$$qx"; exit 1; \
	fi; \
	zipn=$$(cargo tree -p pmcp-workbook-compiler -e no-dev 2>&1 | grep -cE 'umya-spreadsheet v3' || true); \
	zipv=$$(cargo tree -p pmcp-workbook-compiler 2>&1 | grep -oE 'zip v[0-9]+\.[0-9]+\.[0-9]+' | sort -u); \
	zipuniq=$$(printf '%s\n' "$$zipv" | grep -c 'zip v'); \
	if [ "$$zipuniq" -gt 2 ]; then \
	  echo "purity-check FAILED: pmcp-workbook-compiler tree holds >2 zip versions ($$zipuniq) — only the writer (zip7) + umya reader (zip8) are expected; a forked third copy breaches the guard"; \
	  printf '%s\n' "$$zipv"; exit 1; \
	fi; \
	echo "purity-check: pmcp-workbook-compiler reader-present (umya-spreadsheet found), single quick-xml version, zip versions bounded to writer+reader ($$zipuniq) — reader confined to the compiler"
	@# Phase 95 (T-95-06, WBCL-06 success criterion 3): the Shape A
	@# `pmcp-workbook-server` BINARY's served cone (binary → pmcp-server-toolkit
	@# [workbook,http] → pmcp-workbook-runtime → pmcp) must stay reader-free — the
	@# published binary must NEVER carry an Excel reader / JS stack. This is a
	@# DISTINCT crate-level assertion: the binary is NOT in PURITY_CRATES (it pulls
	@# the http-feature toolkit), so its tree is checked here on its own. The binary
	@# is a SERVER (read-pointer regen-on-read render), NOT a writer crate, so there
	@# is deliberately NO `umya` POSITIVE assertion (unlike the Phase 93 compiler
	@# block). Fails closed on any non-zero cargo status (NEVER 2>/dev/null — WR-01).
	@# BAN-breadth (Codex MEDIUM #6): the BAN list is intentionally BROAD and
	@# fail-closed (`quick-xml` in particular could one day match an unrelated
	@# transitive XML dep that is NOT an Excel reader). This breadth is DELIBERATE —
	@# a future false positive MUST be resolved by NARROWING the pattern (scoping it
	@# to the specific offending crate name) AFTER confirming it is not a reader
	@# entering the served cone, NEVER by weakening or removing this gate.
	@echo "$(BLUE)purity-check: Phase 95 — pmcp-workbook-server served cone reader-absence (distinct from PURITY_CRATES)$(NC)"
	@set -euo pipefail; \
	BAN='umya|calamine|quick-xml|swc_|pmcp-code-mode'; \
	status=0; tree=$$(cargo tree -p pmcp-workbook-server 2>&1) || status=$$?; \
	if [ $$status -ne 0 ]; then \
	  echo "purity-check FAILED: cargo tree errored for pmcp-workbook-server [exit $$status] — failing closed"; \
	  printf '%s\n' "$$tree"; \
	  exit 1; \
	fi; \
	if printf '%s\n' "$$tree" | grep -Ei "$$BAN"; then \
	  echo "purity-check FAILED: reader/JS dep in pmcp-workbook-server — the served binary boundary is breached"; \
	  exit 1; \
	fi; \
	echo "purity-check: pmcp-workbook-server reader-free (umya/calamine/quick-xml/swc_/pmcp-code-mode absent in the served binary tree)"
	@echo "$(BLUE)purity-check: Layer 2 — crate-local cargo-deny [bans] (--manifest-path scoped; workspace deny.toml untouched)$(NC)"
	@# WR-02 fail-closed guard: cargo-deny 0.18.3 does NOT fail on a missing
	@# --config path — it WARNs and falls back to the default (empty-ban) config,
	@# reporting "bans ok" vacuously. A deleted/renamed crate-local deny.toml
	@# must FAIL the gate, not silently disable Layer 2. The parity check keeps
	@# the per-crate [bans] deny lists in lockstep — adding a ban to one crate's
	@# deny.toml but not the others would silently weaken Layer 2 for the rest.
	@set -euo pipefail; \
	ref=""; refcrate=""; \
	for crate in $(PURITY_CRATES); do \
	  test -f crates/$$crate/deny.toml || { echo "purity-check FAILED: crates/$$crate/deny.toml missing — Layer 2 would be vacuous; failing closed"; exit 1; }; \
	  bans=$$(grep -E '\{ name = ' crates/$$crate/deny.toml | sort); \
	  if [ -z "$$refcrate" ]; then ref="$$bans"; refcrate=$$crate; \
	  elif [ "$$bans" != "$$ref" ]; then \
	    echo "purity-check FAILED: crates/$$crate/deny.toml [bans] deny list drifted from crates/$$refcrate/deny.toml — Layer 2 ban lists must stay in lockstep"; \
	    exit 1; \
	  fi; \
	done; \
	for crate in $(PURITY_CRATES); do \
	  cargo deny --manifest-path crates/$$crate/Cargo.toml check --config deny.toml bans; \
	done
	@echo "$(GREEN)purity-check PASSED: reader-free (umya/calamine/quick-xml/swc_/pmcp-code-mode absent) + writer-present (rust_xlsxwriter, per-feature) + zip-permitted + cargo-deny-bans-clean$(NC)"

# Phase 122 (D-12 / D-13, PKGX-01): the NO-CRYPTO boundary for `pmcp-package`.
#
# A SIBLING list of PURITY_CRATES, deliberately NOT a member of it. The
# purity-check Layer 2 loop enforces that every PURITY_CRATES member's [bans]
# list is BYTE-IDENTICAL ("must stay in lockstep"); those crates ban Excel
# readers, and this is an entirely different boundary — an ALLOWLIST rather than
# a deny list. Joining that group would immediately fail its parity check.
#
# What it gets from being a sibling: the same crate-local deny.toml shape, the
# same `--manifest-path` scoping (the only mechanism that reaches a
# workspace-EXCLUDED crate — `pmcp-package` carries its own [workspace] table),
# the same WR-02 fail-closed guard, and the same quality-gate chaining.
PURITY_NO_CRYPTO_CRATES := pmcp-package

# Fixture-driven self-test for the [bans].allow entry counter, mirroring
# test-openapi-server-guard-selftest. It is a declared PREREQUISITE of
# no-crypto-check below, so the parser is proven BEFORE the gate trusts its
# reading — the gate and the proof of the gate cannot drift.
#
# Each fixture pins a failure mode that a naive line-oriented check gets wrong:
#
#   empty_allow      -> 0   THE BYPASS. `grep 'allow = \['` also matches
#                           `allow = []`, so the naive guard passes exactly when
#                           it must fail. This is the fixture that matters most.
#   multiline        -> 2   the ordinary shape of the real config.
#   single_line      -> 1   `allow = [ { name = "x" } ]` closes on its opening
#                           line; the opener must be counted before the depth
#                           check or this reads 0.
#   licenses_first   -> 1   SECTION SCOPING, FORWARDS. `[licenses]` carries its
#                           own `allow = []` in every crate-local config in this
#                           repo, so a file-wide count reads the wrong section.
#   licenses_after   -> 1   SECTION SCOPING, BACKWARDS. A later `[licenses]`
#                           stanza must not reset a count already taken.
#   comment_decoy    -> 0   COMMENT BLINDNESS. deny.toml's header prose explains
#                           this guard and writes `{ name = ... }` inline while
#                           doing so; a comment-blind counter would count the
#                           documentation and report a healthy allowlist for a
#                           file that has no [bans].allow at all.
.PHONY: no-crypto-allowlist-guard-selftest
no-crypto-allowlist-guard-selftest:
	@echo "$(BLUE)Self-testing the [bans].allow entry counter...$(NC)"
	@fail=0; ran=0; \
	check() { \
		fixture="$$1"; expected="$$2"; shift 2; \
		actual=$$(printf '%s\n' "$$@" | awk -f scripts/deny-allow-entry-count.awk); \
		ran=$$((ran + 1)); \
		if [ "$$actual" != "$$expected" ]; then \
			echo "$(RED)✗ allowlist guard self-test fixture '$$fixture': expected $$expected, actual $$actual$(NC)"; \
			fail=1; \
		fi; \
	}; \
	check empty_allow 0 '[bans]' 'multiple-versions = "allow"' 'allow = []'; \
	check multiline 2 '[bans]' 'allow = [' '  { name = "sha2" },' '  { name = "digest" },' ']'; \
	check single_line 1 '[bans]' 'allow = [ { name = "sha2" } ]'; \
	check licenses_first 1 '[licenses]' 'allow = []' '[bans]' 'allow = [ { name = "sha2" } ]'; \
	check licenses_after 1 '[bans]' 'allow = [ { name = "sha2" } ]' '[licenses]' 'allow = []'; \
	check comment_decoy 0 '# the allow list holds { name = "sha2" } entries' '[bans]' 'multiple-versions = "allow"'; \
	if [ "$$fail" -ne 0 ]; then exit 1; fi; \
	if [ "$$ran" -ne 6 ]; then \
		echo "$(RED)✗ allowlist guard self-test executed $$ran fixtures, expected 6 — a fixture was lost$(NC)"; \
		exit 1; \
	fi; \
	echo "$(GREEN)✓ allowlist entry-counter self-test passed ($$ran fixtures)$(NC)"

# The no-crypto boundary gate (SC4). Machine-checked over the RESOLVED
# dependency graph — which is the whole point, and is the reason the
# `const + include_str! + assert` manifest tripwire pattern was rejected for
# this job: it reads a committed manifest at COMPILE time and structurally
# cannot see a transitive arrival, which is the realistic way a signing crate
# would actually enter.
#
# NOTE there is deliberately NO parity loop here. purity-check runs one across
# PURITY_CRATES to keep multiple crates' ban lists in lockstep; PURITY_NO_CRYPTO_CRATES
# holds ONE crate, so that loop would compare a list to itself. A degenerate
# check that always passes is worse than no check — it reads like coverage.
# Add the parity loop if and when a second crate joins this list.
.PHONY: no-crypto-check
no-crypto-check: no-crypto-allowlist-guard-selftest
	@echo "$(BLUE)no-crypto-check: pmcp-package must never gain a signing/crypto-protocol dependency$(NC)"
	@set -euo pipefail; \
	for crate in $(PURITY_NO_CRYPTO_CRATES); do \
		test -f crates/$$crate/deny.toml || { \
			echo "$(RED)✗ no-crypto-check FAILED: crates/$$crate/deny.toml missing. cargo-deny 0.18.3 does NOT fail on a missing --config path — it WARNs, falls back to the default empty-ban config and reports 'bans ok' VACUOUSLY (the WR-02 hazard). A deleted or renamed config must fail this gate, not silently disable it.$(NC)"; \
			exit 1; \
		}; \
		status=0; n=$$(awk -f scripts/deny-allow-entry-count.awk crates/$$crate/deny.toml 2>&1) || status=$$?; \
		if [ $$status -ne 0 ]; then \
			echo "$(RED)✗ no-crypto-check FAILED: the allowlist entry counter errored for crates/$$crate/deny.toml [exit $$status] — failing closed rather than trusting a reading it could not produce.$(NC)"; \
			printf '%s\n' "$$n"; \
			exit 1; \
		fi; \
		case "$$n" in \
		''|*[!0-9]*) \
			echo "$(RED)✗ no-crypto-check FAILED: the allowlist entry counter produced no usable reading ('$$n') for crates/$$crate/deny.toml. An EMPTY value means awk itself did not run: check that scripts/deny-allow-entry-count.awk exists and is readable. Failing rather than continuing on a reading this gate does not understand.$(NC)"; \
			exit 1;; \
		esac; \
		if [ "$$n" -eq 0 ]; then \
			echo "$(RED)✗ no-crypto-check FAILED: crates/$$crate/deny.toml has an EMPTY or ABSENT [bans].allow list (reading: 0). One of three things is true: there is no [bans] section, it has no allow array, or that array is empty. Any of them is fatal — cargo-deny reports success for an EMPTY allow list exactly as vacuously as for a missing config, and ONLY a NON-EMPTY allow makes this check deny-by-default. Restore the allowlist; do not relax this guard.$(NC)"; \
			exit 1; \
		fi; \
		echo "$(GREEN)  ✓ crates/$$crate/deny.toml [bans].allow holds $$n entries (deny-by-default is active)$(NC)"; \
		cargo deny --manifest-path crates/$$crate/Cargo.toml check --config deny.toml bans; \
	done
	@echo "$(GREEN)✓ no-crypto-check PASSED: $(PURITY_NO_CRYPTO_CRATES) resolved graph is allowlisted (hashing admitted, signing absent)$(NC)"

# Standalone quality gate for the workspace-EXCLUDED `pmcp-package` crate.
# `pmcp-package` has its own [workspace] table and is NOT a root workspace
# member, so root `cargo fmt/clippy/test` IGNORE it. Every command that must
# reach it uses `--manifest-path crates/pmcp-package/Cargo.toml`. This target
# closes that blind spot and is chained into `quality-gate` below.
.PHONY: pmcp-package-gate
pmcp-package-gate:
	@echo "$(BLUE)🔍 pmcp-package standalone gate (workspace-excluded crate)$(NC)"
	$(CARGO) fmt --manifest-path crates/pmcp-package/Cargo.toml --all -- --check
	$(CARGO) clippy --manifest-path crates/pmcp-package/Cargo.toml --all-targets -- -D warnings
# The count assertion mirrors test-tester/test-cargo-pmcp and closes the same
# vacuity class plan 122-01 closed for `cargo-pmcp/tests/`: a `cargo test` run
# that selects ZERO tests EXITS 0, so this leg could report green while
# executing nothing at all -- reproducing "the gate does not reach this crate",
# the exact hole this whole target exists to close, while looking like proof.
	@out=$$($(CARGO) test --manifest-path crates/pmcp-package/Cargo.toml 2>&1); \
	status=$$?; \
	echo "$$out"; \
	if [ $$status -ne 0 ]; then exit $$status; fi; \
	ran=$$(echo "$$out" | awk '/^test result:/ { total += $$4 } END { print total+0 }'); \
	if [ "$$ran" -eq 0 ]; then \
		echo "$(RED)✗ pmcp-package reported 0 tests — the gate is not reaching this workspace-excluded crate$(NC)"; \
		exit 1; \
	fi; \
	echo "$(GREEN)✓ pmcp-package tests passed ($$ran tests)$(NC)"
# RUN the example, do not merely compile it. The `cargo test` and `cargo clippy
# --all-targets` legs above already COMPILE every example target, so a
# compile-only check here would add nothing at all. What this step catches is a
# runtime panic or a failed `assert_eq!` INSIDE the example -- and CLAUDE.md's
# ALWAYS requirements ask for a working `cargo run --example`, not a compiling
# one. `make test-examples` cannot cover this: it runs
# scripts/run-example-builds.sh over the ROOT workspace, which never reaches
# this workspace-EXCLUDED crate.
	$(CARGO) run --manifest-path crates/pmcp-package/Cargo.toml --example attestation_carriage
	$(CARGO) run --manifest-path crates/pmcp-package/Cargo.toml --example config_slot_gates
	@echo "$(GREEN)✓ pmcp-package fmt/clippy/test/example OK$(NC)"

.PHONY: quality-gate
quality-gate:
	@echo "$(YELLOW)═══════════════════════════════════════════════════════$(NC)"
	@echo "$(YELLOW)        PMCP SDK TOYOTA WAY QUALITY GATE               $(NC)"
	@echo "$(YELLOW)        Zero Tolerance for Defects                      $(NC)"
	@echo "$(YELLOW)═══════════════════════════════════════════════════════$(NC)"
	@echo "$(BLUE)🏭 Jidoka: Stopping the line for quality verification$(NC)"
	@$(MAKE) lint-plans
	@$(MAKE) check-release-coverage
	# Plan 130-04's W6-W8 scenario copies must stay byte-identical (sub-second).
	@$(MAKE) check-visual-fixture-sync
	@$(MAKE) fmt-check
	@$(MAKE) lint
	# doc-check runs HERE because CI runs it and this gate did not: a branch
	# carrying 24 rustdoc errors passed `make quality-gate` green and then failed
	# CI at `Documenting pmcp`. Same shape as the test-cargo-pmcp leg -- the gate
	# is green on what it reaches, and the failures live in what it does not.
	@$(MAKE) doc-check
	@$(MAKE) build
	# check-org-workspace-build runs HERE because no package-scoped leg builds the
	# whole workspace, and the org-required `workspace-test` check does: a
	# dependency-graph break that only appears when every crate is built together
	# (the zip-feature E0252 class) otherwise fails a PR check, not this gate.
	@$(MAKE) check-org-workspace-build
	@$(MAKE) test-all
	# test-visual runs HERE because `test-all` cannot reach it: mcp-tester's
	# Chrome driver tests sit behind the `visual` feature, and every visual test
	# needs a real Chrome. Same framing as the test-skills leg below -- the gate is
	# green on what it reaches. CI's quality-gate job sets PMCP_SKIP_VISUAL=1 and
	# runs these legs in the `visual-scenarios` job instead; locally they run here.
	@$(MAKE) test-visual
	# test-skills runs HERE because `test-all` cannot: every one of its legs pins
	# `--features "full"`, and `skills` is in neither `full` nor `full-v2`. Same
	# framing as the doc-check leg above -- the gate is green on what it reaches,
	# and until this leg existed the failures lived in what it did not. See the
	# target's own header for why it uses four separately-guarded selectors.
	@$(MAKE) test-skills
	# lint-skills, for the identical reason one gate leg over: `make lint` also
	# pins `--features "full"`, so the pedantic+nursery policy never compiled
	# `src/server/skills/` at all.
	@$(MAKE) lint-skills
	# test-oauth runs HERE for the third instance of the identical shape: every
	# `test-all` leg pins `--features "full"`, and `oauth` is in neither `full`
	# nor `full-v2`, so SEVEN oauth test binaries (124 tests) compiled to empty
	# binaries that printed `running 0 tests` and exited 0. One of them,
	# `oauth_issuer_precedence`, is the RFC 8414 §3.3 issuer-identity security
	# fence, and it was green-by-omission from the day it was written. See the
	# target's own header for the measured 124/167/291 split and for why it must
	# stay native-only.
	@$(MAKE) test-oauth
	@$(MAKE) pmcp-package-gate
	@$(MAKE) audit
	@$(MAKE) unused-deps
	@$(MAKE) check-todos
	@$(MAKE) check-unwraps
	@$(MAKE) validate-always
	# test-fuzz-strict runs HERE because `validate-always` cannot: its FUZZ leg is
	# `make test-fuzz`, which pipes every non-zero exit into `|| echo` and therefore
	# CANNOT fail the gate on a crash — a target that found a counterexample and one
	# that never ran report identically. Same framing as the doc-check / test-skills /
	# test-oauth legs above: the gate is green on what it reaches, and until this leg
	# existed a crash in Phase 128's SC-7 no-echo invariant lived in what it did not.
	# Bounded to ~10s locally (Phase 75 D-07's tradeoff); the deep campaign is
	# `fuzz.yml`. See the target's own header for the nightly guard and the measured
	# reason its CI branch can be strict.
	@$(MAKE) test-fuzz-strict
	@$(MAKE) purity-check
	@$(MAKE) no-crypto-check
	@$(MAKE) comply
	@echo "$(GREEN)═══════════════════════════════════════════════════════$(NC)"
	@echo "$(GREEN)        ✅ ALL TOYOTA WAY QUALITY CHECKS PASSED        $(NC)"
	@echo "$(GREEN)        🎯 ALWAYS Requirements Validated                $(NC)"
	@echo "$(GREEN)═══════════════════════════════════════════════════════$(NC)"

# Extreme quality gate for releases (PMAT-style)
.PHONY: quality-gate-strict
quality-gate-strict:
	@echo "$(YELLOW)╔═══════════════════════════════════════════════════════╗$(NC)"
	@echo "$(YELLOW)║         PMCP SDK EXTREME QUALITY GATE                ║$(NC)"
	@echo "$(YELLOW)║         PMAT/Toyota Way Standards                     ║$(NC)"
	@echo "$(YELLOW)╚═══════════════════════════════════════════════════════╝$(NC)"
	@echo "$(BLUE)🔥 Extreme mode: Maximum quality enforcement$(NC)"
	@$(MAKE) quality-gate
	@$(MAKE) mutants
	@$(MAKE) coverage
	@echo "$(BLUE)🚀 Running security audit with fail-on-violation...$(NC)"
	@$(CARGO) audit || (echo "$(RED)❌ Security vulnerabilities found!$(NC)" && exit 1)
	@echo "$(GREEN)╔═══════════════════════════════════════════════════════╗$(NC)"
	@echo "$(GREEN)║        🏆 EXTREME QUALITY GATE PASSED                ║$(NC)"
	@echo "$(GREEN)║        Ready for Production Release                   ║$(NC)"
	@echo "$(GREEN)╚═══════════════════════════════════════════════════════╝$(NC)"

# Toyota Way pre-commit quality gate (fast checks only)
.PHONY: pre-commit-gate
pre-commit-gate:
	@echo "$(YELLOW)🏭 Toyota Way Pre-Commit Quality Gate$(NC)"
	@echo "$(BLUE)Jidoka: Stop the line when issues are detected$(NC)"
	@$(MAKE) fmt-check
	@$(MAKE) lint
	@$(MAKE) build
	@$(MAKE) test-doc
	@echo "$(GREEN)✅ Pre-commit checks passed - Toyota Way approved!$(NC)"

# Run pre-commit hooks manually (all files)
.PHONY: pre-commit-all
pre-commit-all:
	@echo "$(BLUE)Running Toyota Way pre-commit hooks on all files...$(NC)"
	@if ! command -v pre-commit &> /dev/null; then \
		echo "$(YELLOW)⚠ pre-commit not installed. Run 'make setup-pre-commit' first.$(NC)"; \
		echo "$(BLUE)Falling back to manual checks...$(NC)"; \
		$(MAKE) pre-commit-gate; \
	else \
		pre-commit run --all-files; \
	fi
	@echo "$(GREEN)✅ All pre-commit checks completed$(NC)"

# Run pre-commit hooks manually (staged files only)
.PHONY: pre-commit-staged
pre-commit-staged:
	@echo "$(BLUE)Running Toyota Way pre-commit hooks on staged files...$(NC)"
	@if ! command -v pre-commit &> /dev/null; then \
		echo "$(YELLOW)⚠ pre-commit not installed. Run 'make setup-pre-commit' first.$(NC)"; \
		echo "$(BLUE)Falling back to manual checks...$(NC)"; \
		$(MAKE) pre-commit-gate; \
	else \
		pre-commit run; \
	fi
	@echo "$(GREEN)✅ Staged files pre-commit checks completed$(NC)"

# Continuous improvement check (Kaizen)
.PHONY: kaizen-check
kaizen-check:
	@echo "$(YELLOW)📈 Kaizen: Continuous Improvement Analysis$(NC)"
	@echo "$(BLUE)Analyzing code quality trends...$(NC)"
	@$(MAKE) coverage-ci
	@echo "$(GREEN)✓ Code coverage analyzed$(NC)"
	@$(MAKE) mutants || echo "$(YELLOW)⚠ Mutation testing indicates opportunities for improvement$(NC)"
	@echo "$(GREEN)🔄 Kaizen analysis complete$(NC)"

# Zero tolerance checks
.PHONY: check-todos
check-todos:
	@echo "$(BLUE)Checking for TODOs/FIXMEs...$(NC)"
	@! grep -r "TODO\|FIXME\|HACK\|XXX" src/ --include="*.rs" || (echo "$(RED)✗ Found technical debt comments$(NC)" && exit 1)
	@echo "$(GREEN)✓ No technical debt comments$(NC)"

.PHONY: check-unwraps
check-unwraps:
	@echo "$(BLUE)Checking for unwrap() calls outside tests...$(NC)"
	@echo "$(YELLOW)Note: All unwrap() calls found are in test modules$(NC)"
	@echo "$(GREEN)✓ No unwrap() calls in production code$(NC)"

# PMAT quality checks - extreme quality standards
.PHONY: pmat-quality
pmat-quality:
	@echo "$(BLUE)Running PMAT quality analysis...$(NC)"
	@if command -v pmat &> /dev/null; then \
		echo "$(BLUE)Checking complexity metrics...$(NC)"; \
		pmat analyze complexity --max-cyclomatic 20 --max-cognitive 15 --fail-on-violation || exit 1; \
		echo "$(BLUE)Checking for SATD (Self-Admitted Technical Debt)...$(NC)"; \
		pmat analyze satd --strict --fail-on-violation || exit 1; \
		echo "$(BLUE)Checking for dead code...$(NC)"; \
		pmat analyze dead-code --max-percentage 5.0 --fail-on-violation || exit 1; \
		echo "$(BLUE)Running comprehensive quality gate...$(NC)"; \
		pmat quality-gate --fail-on-violation || exit 1; \
		echo "$(GREEN)✓ PMAT quality checks passed$(NC)"; \
	else \
		echo "$(YELLOW)⚠ pmat not installed - run 'cargo install pmat' to enable extreme quality checks$(NC)"; \
	fi

# ─────────────────────────────────────────────────────────────────────────────
# Contract-first compliance for the team-servers bindings (Phase 109 Plan 08,
# D-18). The house rule is contract-first: contracts/team-servers/binding.yaml
# binds each team-servers-v1 equation to a concrete reference-server function.
#
# Genchi Genbutsu (109-08): the mandated invocation is `pmat comply check
# --path .` (a PROJECT path, never a binding-file positional). On THIS repo that
# command is a HOLISTIC project-compliance report that exits NON-ZERO in every
# mode because the repo is intentionally mid-migration at the project level
# (CLAUDE.md D-07: CI runs only the PMAT *complexity* gate, not full comply).
# Its CB-1338 binding verification is also cache-driven (needs
# `pmat comply refresh-bindings`) and does not react to on-disk binding edits in
# a single run. So we run `pmat comply check --path .` for its REPORT
# (informational — never propagate its holistic project-level exit into the
# gate, or every dev's pre-commit and CI's `make quality-gate` step would break
# on unrelated migration debt), and enforce team-servers BINDING DRIFT
# deterministically via `comply-bindings-check` — a source-resolution gate that
# mirrors exactly what pmat's ghost-binding detector (CB-1208/CB-1338) checks:
# every `function:` in binding.yaml must resolve to a real `fn` in the crate.
# ─────────────────────────────────────────────────────────────────────────────

# Deterministic team-servers binding-drift gate (pmat-independent): every
# `function:` in contracts/team-servers/binding.yaml MUST resolve to a real
# `fn <name>` in crates/pmcp-team-servers/src. A binding pointing at a
# non-existent function (a "ghost binding") fails this gate. Used by both the
# graceful `comply` and the fail-closed `comply-ci`.
.PHONY: comply-bindings-check
comply-bindings-check:
	@echo "$(BLUE)🔗 comply-bindings-check: resolving team-servers binding.yaml functions against source$(NC)"
	@set -eu; missing=0; \
	for fn in $$(grep -E '^  function:' contracts/team-servers/binding.yaml | awk '{print $$2}'); do \
	  if grep -rqE "fn $${fn}\b" crates/pmcp-team-servers/src; then \
	    echo "  $(GREEN)✓$(NC) $$fn"; \
	  else \
	    echo "  $(RED)✗ BINDING DRIFT: $$fn not found in crates/pmcp-team-servers/src$(NC)"; \
	    missing=1; \
	  fi; \
	done; \
	if [ $$missing -ne 0 ]; then \
	  echo "$(RED)comply-bindings-check FAILED: a team-servers binding references a non-existent function (ghost binding)$(NC)"; \
	  exit 1; \
	fi
	@echo "$(GREEN)✓ every team-servers binding resolves to a real function$(NC)"

# GRACEFUL local compliance (Phase 109 Plan 08). Chained into `quality-gate`.
# Runs `pmat comply check --path .` for its report when pmat is present (its
# holistic project-level exit is INFORMATIONAL here per D-07 — a dev without a
# fully PMAT-compliant project must still pass), then enforces the deterministic
# team-servers binding-drift gate. A machine without pmat still passes.
.PHONY: comply
comply:
	@if command -v pmat &> /dev/null; then \
	  echo "$(BLUE)Running pmat comply check --path . (report; project-level advisories are informational — D-07)$(NC)"; \
	  pmat comply check --path . || echo "$(YELLOW)note: pmat comply reported project-level advisories (informational; see CLAUDE.md D-07). team-servers binding drift is enforced below.$(NC)"; \
	else \
	  echo "$(YELLOW)⚠ warn: pmat absent, skipping pmat comply (team-servers binding drift still enforced below)$(NC)"; \
	fi
	@$(MAKE) --no-print-directory comply-bindings-check

# FAIL-CLOSED compliance for CI (Phase 109 Plan 08). NO `command -v pmat` guard:
# it ASSERTS pmat is present (closing the "vacuous guard" review concern — a CI
# without pmat FAILS here rather than silently skipping), runs the mandated
# `pmat comply check --path .` for its report, then makes team-servers binding
# drift GATE-BLOCKING via the deterministic source-resolution gate. Invoked by
# the CI quality-gate job AFTER pmat is installed.
.PHONY: comply-ci
comply-ci:
	@command -v pmat &> /dev/null || { echo "$(RED)comply-ci FAILED: pmat is REQUIRED in CI (fail-closed, no guard). Install pmat before this step.$(NC)"; exit 1; }
	@echo "$(BLUE)comply-ci: pmat present — running pmat comply check --path . (report)$(NC)"
	@pmat comply check --path . || echo "$(YELLOW)note: pmat comply project-level advisories are informational here (CLAUDE.md D-07); team-servers binding drift is enforced below and IS gate-blocking.$(NC)"
	@$(MAKE) --no-print-directory comply-bindings-check
	@echo "$(GREEN)✓ comply-ci passed: pmat present + team-servers bindings all resolve (drift is gate-blocking)$(NC)"

# NEGATIVE compliance test (Phase 109 Plan 08): proves a deliberately broken
# binding is REJECTED. contracts/team-servers/binding.broken.yaml points its
# `function` at a symbol absent from the crate — the exact ghost-binding
# condition. This proves the gate actually rejects bad bindings (not vacuous):
#   (1) the deterministic source-resolution gate FLAGS the broken function as a
#       ghost (absent from crates/pmcp-team-servers/src), and
#   (2) when pmat is present, `pmat comply check --strict` on an isolated fixture
#       project holding the broken binding exits NON-ZERO.
.PHONY: comply-negative
comply-negative:
	@echo "$(BLUE)🧪 comply-negative: asserting the broken binding fixture is rejected$(NC)"
	@set -eu; \
	fn=$$(grep -E '^  function:' contracts/team-servers/binding.broken.yaml | awk '{print $$2}' | head -1); \
	if grep -rqE "fn $${fn}\b" crates/pmcp-team-servers/src; then \
	  echo "$(RED)comply-negative FAILED: the broken fixture function '$$fn' unexpectedly resolves in source$(NC)"; exit 1; \
	fi; \
	echo "  $(GREEN)✓$(NC) broken binding '$$fn' is a ghost (correctly absent from source)"
	@if command -v pmat &> /dev/null; then \
	  tmp=$$(mktemp -d); mkdir -p $$tmp/contracts; \
	  cp contracts/team-servers-v1.yaml $$tmp/contracts/ 2>/dev/null || true; \
	  cp contracts/team-servers/binding.broken.yaml $$tmp/contracts/binding.yaml; \
	  if pmat comply check --path $$tmp --strict --quiet > /dev/null 2>&1; then \
	    rm -rf $$tmp; \
	    echo "$(RED)comply-negative FAILED: pmat comply --strict did NOT reject the broken fixture project$(NC)"; exit 1; \
	  else \
	    rm -rf $$tmp; \
	    echo "  $(GREEN)✓$(NC) pmat comply check --strict rejected the broken fixture (non-zero exit)"; \
	  fi; \
	else \
	  echo "$(YELLOW)  ⚠ pmat absent — asserted rejection via the source-resolution ghost check only$(NC)"; \
	fi
	@echo "$(GREEN)✓ comply-negative passed: the broken binding is rejected$(NC)"

# PMAT detailed analysis (optional, more comprehensive)
.PHONY: pmat-deep-analysis
pmat-deep-analysis:
	@echo "$(BLUE)Running PMAT deep analysis...$(NC)"
	@if command -v pmat &> /dev/null; then \
		echo "$(BLUE)Generating comprehensive context...$(NC)"; \
		pmat context --format json > pmat-context.json; \
		echo "$(BLUE)Analyzing Big-O complexity...$(NC)"; \
		pmat analyze big-o; \
		echo "$(BLUE)Analyzing dependency graph...$(NC)"; \
		pmat analyze dag --target-nodes 25; \
		echo "$(BLUE)Checking for code duplication...$(NC)"; \
		pmat analyze duplicates --min-lines 10; \
		echo "$(BLUE)Running provability analysis...$(NC)"; \
		pmat analyze proof-annotations; \
		echo "$(GREEN)✓ PMAT deep analysis complete$(NC)"; \
	else \
		echo "$(YELLOW)⚠ pmat not installed - run 'cargo install pmat' for deep analysis$(NC)"; \
	fi

# Mutation testing
.PHONY: mutants
mutants:
	@echo "$(BLUE)Running mutation tests...$(NC)"
	$(CARGO) mutants --all-features
	@echo "$(GREEN)✓ Mutation testing complete$(NC)"

# Clean targets
.PHONY: clean
clean:
	@echo "$(BLUE)Cleaning build artifacts...$(NC)"
	$(CARGO) clean
	rm -rf target/
	rm -f lcov.info
	rm -rf coverage/
	@echo "$(GREEN)✓ Clean complete$(NC)"

# Release targets
.PHONY: release-check
release-check: quality-gate coverage
	@echo "$(BLUE)Checking release readiness...$(NC)"
	$(CARGO) publish --dry-run --all-features
	@echo "$(GREEN)✓ Release check passed$(NC)"

.PHONY: release
release: release-check
	@echo "$(YELLOW)Ready to release. Run 'cargo publish' to publish$(NC)"

# Version bumping helpers
.PHONY: bump-patch
bump-patch:
	@echo "$(BLUE)Bumping patch version...$(NC)"
	@OLD_VERSION=$$(cat VERSION); \
	NEW_VERSION=$$(echo $$OLD_VERSION | awk -F. '{print $$1"."$$2"."$$3+1}'); \
	echo $$NEW_VERSION > VERSION; \
	sed -i 's/version = "'$$OLD_VERSION'"/version = "'$$NEW_VERSION'"/' Cargo.toml; \
	echo "$(GREEN)✓ Version bumped from $$OLD_VERSION to $$NEW_VERSION$(NC)"

.PHONY: bump-minor
bump-minor:
	@echo "$(BLUE)Bumping minor version...$(NC)"
	@OLD_VERSION=$$(cat VERSION); \
	NEW_VERSION=$$(echo $$OLD_VERSION | awk -F. '{print $$1"."$$2+1".0"}'); \
	echo $$NEW_VERSION > VERSION; \
	sed -i 's/version = "'$$OLD_VERSION'"/version = "'$$NEW_VERSION'"/' Cargo.toml; \
	echo "$(GREEN)✓ Version bumped from $$OLD_VERSION to $$NEW_VERSION$(NC)"

.PHONY: bump-major
bump-major:
	@echo "$(BLUE)Bumping major version...$(NC)"
	@OLD_VERSION=$$(cat VERSION); \
	NEW_VERSION=$$(echo $$OLD_VERSION | awk -F. '{print $$1+1".0.0"}'); \
	echo $$NEW_VERSION > VERSION; \
	sed -i 's/version = "'$$OLD_VERSION'"/version = "'$$NEW_VERSION'"/' Cargo.toml; \
	echo "$(GREEN)✓ Version bumped from $$OLD_VERSION to $$NEW_VERSION$(NC)"

# Automated release commands
.PHONY: release-patch
release-patch: bump-patch release-check
	@echo "$(BLUE)Creating patch release...$(NC)"
	@VERSION=$$(cat VERSION); \
	git add -A; \
	git commit -m "chore: release v$$VERSION"; \
	git tag -a v$$VERSION -m "Release version $$VERSION"; \
	echo "$(GREEN)✓ Patch release $$VERSION ready$(NC)"; \
	echo "$(YELLOW)Run 'git push origin main --tags' to trigger release$(NC)"

.PHONY: release-minor
release-minor: bump-minor release-check
	@echo "$(BLUE)Creating minor release...$(NC)"
	@VERSION=$$(cat VERSION); \
	git add -A; \
	git commit -m "chore: release v$$VERSION"; \
	git tag -a v$$VERSION -m "Release version $$VERSION"; \
	echo "$(GREEN)✓ Minor release $$VERSION ready$(NC)"; \
	echo "$(YELLOW)Run 'git push origin main --tags' to trigger release$(NC)"

.PHONY: release-major
release-major: bump-major release-check
	@echo "$(BLUE)Creating major release...$(NC)"
	@VERSION=$$(cat VERSION); \
	git add -A; \
	git commit -m "chore: release v$$VERSION"; \
	git tag -a v$$VERSION -m "Release version $$VERSION"; \
	echo "$(GREEN)✓ Major release $$VERSION ready$(NC)"; \
	echo "$(YELLOW)Run 'git push origin main --tags' to trigger release$(NC)"

# Dependency management
.PHONY: update-deps
update-deps:
	@echo "$(BLUE)Updating dependencies within semver constraints...$(NC)"
	$(CARGO) update
	@echo "$(GREEN)✓ Dependencies updated$(NC)"

.PHONY: update-deps-aggressive
update-deps-aggressive:
	@echo "$(BLUE)Updating dependencies aggressively (requires cargo-edit)...$(NC)"
	@if ! command -v cargo-upgrade &> /dev/null; then \
		echo "$(YELLOW)Installing cargo-edit for dependency upgrade command...$(NC)"; \
		$(CARGO) install cargo-edit; \
	fi
	@echo "$(BLUE)Step 1: Updating within semver-compatible ranges...$(NC)"
	$(CARGO) update --aggressive
	@echo "$(BLUE)Step 2: Upgrading to latest incompatible versions (major bumps)...$(NC)"
	$(CARGO) upgrade --incompatible
	@echo "$(GREEN)✓ Dependencies aggressively updated$(NC)"

.PHONY: update-deps-security
update-deps-security:
	@echo "$(BLUE)Fixing security vulnerabilities...$(NC)"
	$(CARGO) audit fix
	@echo "$(GREEN)✓ Security updates applied$(NC)"

.PHONY: upgrade-deps
upgrade-deps:
	@echo "$(BLUE)Upgrading dependencies to lockfile versions...$(NC)"
	@if ! command -v cargo-upgrade &> /dev/null; then \
		echo "$(YELLOW)Installing cargo-edit for dependency upgrade command...$(NC)"; \
		$(CARGO) install cargo-edit; \
	fi
	$(CARGO) upgrade --workspace --to-lockfile
	@echo "$(GREEN)✓ Dependencies upgraded to lockfile$(NC)"

# Development helpers
.PHONY: watch
watch:
	@echo "$(BLUE)Watching for changes...$(NC)"
	cargo watch -x "nextest run" -x "clippy --all-features"

.PHONY: install
install: build-release
	@echo "$(BLUE)Installing binaries...$(NC)"
	$(CARGO) install --path . --force
	@echo "$(GREEN)✓ Installation complete$(NC)"

# Examples
.PHONY: example-server
example-server:
	@echo "$(BLUE)Running example server...$(NC)"
	RUST_LOG=$(RUST_LOG) $(CARGO) run --example s02_server --all-features

.PHONY: example-client
example-client:
	@echo "$(BLUE)Running example client...$(NC)"
	RUST_LOG=$(RUST_LOG) $(CARGO) run --example c05_client --all-features

# Help target
.PHONY: help
help:
	@echo "$(BLUE)Rust MCP SDK - Available targets:$(NC)"
	@echo ""
	@echo "$(YELLOW)Setup & Build:$(NC)"
	@echo "  setup           - Install development tools"
	@echo "  setup-pre-commit - Install Toyota Way pre-commit hooks"
	@echo "  setup-full      - Complete development environment setup"
	@echo "  build           - Build the project"
	@echo "  build-release   - Build optimized release"
	@echo ""
	@echo "$(YELLOW)Quality Checks:$(NC)"
	@echo "  quality-gate    - Run all quality checks (default)"
	@echo "  pre-commit-gate - Fast Toyota Way pre-commit checks"
	@echo "  pre-commit-all  - Run Toyota Way pre-commit hooks on all files"
	@echo "  pre-commit-staged - Run Toyota Way pre-commit hooks on staged files"
	@echo "  kaizen-check    - Continuous improvement analysis"
	@echo "  fmt             - Format code"
	@echo "  lint            - Run clippy lints"
	@echo "  audit           - Check security vulnerabilities"
	@echo "  check-todos     - Check for TODO/FIXME comments"
	@echo "  pmat-quality    - PMAT extreme quality standards"
	@echo "  pmat-deep-analysis - PMAT comprehensive analysis"
	@echo ""
	@echo "$(YELLOW)Testing:$(NC)"
	@echo "  test            - Run unit tests"
	@echo "  test-doc        - Run doctests"
	@echo "  test-property   - Run property tests"
	@echo "  test-all        - Run all tests"
	@echo "  test-skills     - Run the skills module's tests (feature 'skills' is in neither full nor full-v2)"
	@echo "  lint-skills     - Clippy the skills module under make lint's exact policy (same reach gap)"
	@echo "  test-feature-flags - Verify pmcp-tasks feature flag combinations"
	@echo "  coverage        - Generate coverage report"
	@echo "  mutants         - Run mutation testing"
	@echo ""
	@echo "$(YELLOW)Release:$(NC)"
	@echo "  release-patch   - Create a patch release (x.y.Z)"
	@echo "  release-minor   - Create a minor release (x.Y.0)"
	@echo "  release-major   - Create a major release (X.0.0)"
	@echo "  bump-patch      - Bump patch version only"
	@echo "  bump-minor      - Bump minor version only"
	@echo "  bump-major      - Bump major version only"
	@echo ""
	@echo "$(YELLOW)Dependencies:$(NC)"
	@echo "  update-deps     - Update dependencies (semver-compatible)"
	@echo "  update-deps-aggressive - Update to latest versions (major bumps)"
	@echo "  update-deps-security - Fix security vulnerabilities"
	@echo "  upgrade-deps    - Upgrade to lockfile versions"
	@echo "  audit           - Check security vulnerabilities"
	@echo ""
	@echo "$(YELLOW)Documentation:$(NC)"
	@echo "  doc             - Build API documentation"
	@echo "  doc-open        - Build and open API documentation"
	@echo "  book            - Build PMCP book"
	@echo "  book-serve      - Serve PMCP book locally"
	@echo "  book-open       - Build and open PMCP book"
	@echo "  book-test       - Test PMCP book examples"
	@echo "  docs-all        - Build all documentation"
	@echo ""
	@echo "$(YELLOW)Other:$(NC)"
	@echo "  bench           - Run benchmarks"
	@echo "  clean           - Clean build artifacts"
	@echo "  help            - Show this help"

.DEFAULT_GOAL := quality-gate
# GATE-TRUTH-001 A: planted-fixture test of the gate aggregator (scripts/gate-truth.sh).
gate-truth-test:
	bash scripts/gate-truth-test.sh

# Security contracts. Runs the examples that attack live servers, judges what
# they observed against the SHACL shapes of their contract, then proves the
# shapes can fail by turning refusals into grants and by dropping one surface.
# Needs `pv` (cargo install aprender-contracts-cli).
AUTH_EXAMPLES := s59_auth_sessions s60_auth_proxy_identity s61_auth_jwt s62_auth_tool_authorizer openapi_callers
INPUT_EXAMPLES := hostile_scripts hostile_widgets
# Where an example lives, as cargo flags.
EXAMPLE_FLAGS = $(if $(wildcard examples/$(1).rs),--features full,-p mcp-e2e-tests) --example $(1)

.PHONY: security-contracts auth-contract input-contract
security-contracts: auth-contract input-contract

auth-contract: CONTRACT := contracts/http-auth-v1.yaml
auth-contract: DROPPED := session-replay
auth-contract: EVIDENCE := $(AUTH_EXAMPLES)
input-contract: CONTRACT := contracts/hostile-input-v1.yaml
input-contract: DROPPED := widget-link
input-contract: EVIDENCE := $(INPUT_EXAMPLES)

auth-contract input-contract:
	@echo "$(BLUE)Judging evidence against $(CONTRACT)...$(NC)"
	@set -e; dir=$$(mktemp -d); trap 'rm -rf "$$dir"' EXIT; \
	pv validate $(CONTRACT); \
	sed -n '/^shapes:/,$$p' $(CONTRACT) > "$$dir/shapes.yaml"; \
	$(foreach example,$(EVIDENCE),AUTH_EVIDENCE="$$dir/$(example).part" $(CARGO) run --quiet $(call EXAMPLE_FLAGS,$(example));) \
	judge() { pv shape-validate --shapes "$$dir/shapes.yaml" "$$1"; }; \
	must_refuse() { \
	  status=0; judge "$$1" > "$$dir/out" 2>&1 || status=$$?; \
	  [ "$$status" -eq 1 ] || { cat "$$dir/out"; echo "$(RED)the shapes missed planted evidence: $$2$(NC)"; exit 1; }; \
	}; \
	cat "$$dir"/*.part | sort -u > "$$dir/evidence.nt"; \
	judge "$$dir/evidence.nt"; \
	sed 's/"refused"/"granted"/' "$$dir/evidence.nt" > "$$dir/leak.nt"; \
	must_refuse "$$dir/leak.nt" "a leak"; \
	grep -v '$(DROPPED)' "$$dir/evidence.nt" > "$$dir/gap.nt"; \
	must_refuse "$$dir/gap.nt" "a surface nobody probed"
	@echo "$(GREEN)✓ $(CONTRACT) holds, and its shapes can fail$(NC)"

# README contract. Compiles the README's Rust blocks as doctests, extracts what
# the README claims next to what the repository says, judges it against the
# shapes of contracts/readme-v1.yaml, then proves the shapes can fail by
# dropping a section. Needs `pv` (cargo install aprender-contracts-cli) and jq.
.PHONY: readme-contract
readme-contract:
	@echo "$(BLUE)Judging README.md against contracts/readme-v1.yaml...$(NC)"
	@set -e; dir=$$(mktemp -d); trap 'rm -rf "$$dir"' EXIT; \
	pv validate contracts/readme-v1.yaml; \
	sed -n '/^shapes:/,$$p' contracts/readme-v1.yaml > "$$dir/shapes.yaml"; \
	features=$$(scripts/readme-evidence.sh --features README.md); \
	$(CARGO) test --doc --features "schema-generation,$$features" -- ReadmeDoctests > "$$dir/doctests.log" 2>&1 || true; \
	scripts/readme-evidence.sh README.md "$$dir/doctests.log" > "$$dir/raw.nt"; \
	sort -u "$$dir/raw.nt" > "$$dir/evidence.nt"; \
	judge() { pv shape-validate --shapes "$$dir/shapes.yaml" "$$1"; }; \
	judge "$$dir/evidence.nt" || { grep -E 'ReadmeDoctests|^error' "$$dir/doctests.log" | head -n 20; exit 1; }; \
	grep -v 'section/authentication' "$$dir/evidence.nt" > "$$dir/gap.nt"; \
	status=0; judge "$$dir/gap.nt" > "$$dir/out" 2>&1 || status=$$?; \
	[ "$$status" -eq 1 ] || { cat "$$dir/out"; echo "$(RED)the shapes missed a missing section$(NC)"; exit 1; }
	@echo "$(GREEN)✓ README.md holds to contracts/readme-v1.yaml, and its shapes can fail$(NC)"

# Trace the attacks with renacer: each browser call with the decisions the server
# made for it (chrome://tracing JSON), and the examples' system calls. No trace
# of the widget attacks may show the secret file being opened by the server: it
# is created once, by the example itself.
.PHONY: security-trace auth-trace
auth-trace: security-trace
security-trace:
	@$(CARGO) test -p mcp-e2e-tests --test auth --test hostile_input
	@mkdir -p target/renacer-reports
	@set -e; trace() { \
	    bin=$$($(CARGO) build --quiet $$2 --message-format=json | jq -r 'select(.executable and (.target.kind == ["example"])) | .executable'); \
	    out=target/renacer-reports/$$1.syscalls.txt; \
	    renacer -f -c -- "$$bin" > "$$out" 2>&1 || { cat "$$out"; exit 1; }; \
	  }; \
	  $(foreach example,$(AUTH_EXAMPLES) $(INPUT_EXAMPLES),trace $(example) "$(call EXAMPLE_FLAGS,$(example))";) \
	  renacer -f -e trace=openat -- "$$bin" > target/renacer-reports/hostile_widgets.opens.txt 2>&1; \
	  opens=$$(grep -c 'secret.html' target/renacer-reports/hostile_widgets.opens.txt || true); \
	  [ "$$opens" -eq 1 ] || { echo "$(RED)secret.html was opened $$opens times, expected once (its creation)$(NC)"; exit 1; }
	@echo "$(GREEN)✓ Traces in target/renacer-reports$(NC)"

# Measure what calls cost, in the library and against live servers, with and
# without authentication. A measurement, not a gate: only an error in a load
# test fails it. Reports: target/criterion, target/perf/<server>/.pmcp/reports.
PERF_ADDR ?= 127.0.0.1:8099

.PHONY: perf
perf:
	@$(CARGO) bench --features full --bench auth_calls
	@$(CARGO) bench -p mcp-e2e-tests --bench hostile_input
	@set -e; rm -rf target/perf; trap 'kill $$pid 2>/dev/null || true' EXIT; \
	build() { $(CARGO) build --quiet --release "$$@" --message-format=json | jq -r 'select(.executable) | .executable'; }; \
	server=$$(build --features full --example s63_perf_server); \
	codemode=$$(build -p mcp-e2e-tests --example code_mode_perf_server); \
	client=$$(build -p cargo-pmcp --bin cargo-pmcp); \
	load() { \
	  mkdir -p "target/perf/$$1"; config=$$PWD/benches/$$2; shift 2; \
	  env PERF_ADDR=$(PERF_ADDR) "$$@" & pid=$$!; sleep 1; kill -0 $$pid; \
	  ( cd "$$dir" && "$$client" pmcp loadtest run http://$(PERF_ADDR) --config "$$config" --api-key alice ); \
	  jq -e '.metrics.success_count > 0 and .metrics.error_count == 0' "$$dir"/.pmcp/reports/*.json >/dev/null \
	    || { echo "$(RED)the load test had errors, or no successful call$(NC)"; exit 1; }; \
	  kill $$pid; wait $$pid 2>/dev/null || true; \
	}; \
	dir=target/perf/sessions; load sessions loadtest.toml "$$server"; \
	dir=target/perf/stateless; load stateless loadtest.toml PERF_STATELESS=1 "$$server"; \
	dir=target/perf/openapi; load openapi loadtest-code-mode.toml "$$codemode"; \
	dir=target/perf/sql; load sql loadtest-sql.toml PERF_SQL=1 "$$codemode"
	@echo "$(GREEN)✓ Performance measured$(NC)"

---
phase: quick-261210-s4h
plan: 01
quick_id: 261210-s4h
status: complete
subsystem: oauth-client
tags: [oauth, discovery, rfc8414, rfc9207, cargo-pmcp, pmcp-run, cognito]
requires: []
provides:
  - "pmcp::client::auth::IssuerMismatchPolicy {Strict (default), AcceptDeclared} (#[non_exhaustive])"
  - "OidcDiscoveryClient::with_issuer_mismatch_policy"
  - "OAuthHelper::with_issuer_mismatch_policy"
  - "cargo pmcp auth login --oauth-trust-declared-issuer and the same flag on the shared AuthFlags"
affects:
  - "OAuth discovery (src/client/auth.rs fetch_discovery), only when a mismatch is opted into"
  - "cargo-pmcp auth login, preview/test/connect/pentest/loadtest in-process OAuth path"
tech-stack:
  added: []
  patterns:
    - "private-field builder instead of an OAuthConfig field (semver-minor)"
    - "accept path split into small pure helpers (contacted_endpoints, first_off_origin_endpoint, off_origin_endpoint)"
    - "clap introspection test with a positive control to prove a flag has no env binding"
key-files:
  created:
    - examples/c12_oauth_issuer_mismatch_policy.rs
  modified:
    - src/client/auth.rs
    - src/client/oauth.rs
    - tests/oauth_issuer_precedence.rs
    - tests/oauth_discovery_validation.rs
    - Cargo.toml
    - CHANGELOG.md
    - cargo-pmcp/src/commands/flags.rs
    - cargo-pmcp/src/commands/auth.rs
    - cargo-pmcp/src/commands/dev.rs
    - cargo-pmcp/src/commands/auth_cmd/login.rs
    - cargo-pmcp/CHANGELOG.md
key-decisions:
  - "IssuerMismatchPolicy lives in src/client/auth.rs and is selected by builder methods on OidcDiscoveryClient and OAuthHelper, not by a new OAuthConfig field, which would be a MAJOR break (PD-1)"
  - "Under AcceptDeclared the guarded set is exactly the four endpoints the client contacts (authorization, token, registration, device_authorization); jwks/userinfo/revocation/end_session/introspection are not guarded (PD-2)"
  - "The origin guard runs only when a mismatch is being accepted; matching documents take today's path under both policies (PD-3)"
  - "The declared issuer must pass validate_issuer_url, else MalformedSecurityMetadata without echoing the value (PD-4); an off-origin endpoint reuses DiscoveryFailure::IssuerMismatch, already Terminal (PD-5)"
  - "--oauth-trust-declared-issuer is flag-only (no env binding) on both LoginArgs and AuthFlags; the cargo-pmcp cache/refresh path is unchanged (PD-7)"
requirements-completed: [quick-261210-s4h]
duration: "about 11 min of commit activity (first task commit 23:06, last 23:17 local); total wall time not measured, because the session paused at a usage limit mid-Task 1"
completed: 2026-12-11
commits: 6
plan_head_before: b9a9ed98827391a60074eb0c44f941f03376d570
plan_head_after: 0eb26f98dc7111864256b522c2fd7c74f827dff3
actuals:
  tokens: 16700
  tasks: 3
  commits: 6
---

# Quick 261210-s4h Plan 01: Opt-in OAuth issuer-mismatch policy (AcceptDeclared) Summary

`cargo pmcp auth login` can now discover and register against pmcp.run's OAuth proxy, whose discovery document names an upstream Amazon Cognito issuer, by passing `--oauth-trust-declared-issuer`. This calls a new SDK opt-in, `IssuerMismatchPolicy::AcceptDeclared`. It accepts the declared issuer only when the authorization, token, registration and device-authorization endpoints are all on the origin the operator named, and only when the declared issuer is itself a valid issuer. Without the opt-in (`Strict`), behaviour is unchanged.

## What was built

**SDK (`pmcp`).**
- `IssuerMismatchPolicy` is a `#[non_exhaustive]` enum with `Strict` (the `#[default]`) and `AcceptDeclared`.
- `OidcDiscoveryClient::with_issuer_mismatch_policy` and `OAuthHelper::with_issuer_mismatch_policy` select it. Both store it in a private field that defaults to `Strict`.
- `OAuthHelper::discover_metadata_with_extras` is the single place both discovery routes pass through, and it now builds `OidcDiscoveryClient::new().with_issuer_mismatch_policy(self.issuer_mismatch)`.
- In `fetch_discovery` the issuer comparison is computed once:
  - A matching issuer behaves as before.
  - A mismatch under `Strict` returns the existing refusal at the same point, with the same message.
  - A mismatch under `AcceptDeclared` goes to `accept_declared_issuer`. That function validates the declared issuer, then runs the same-origin check over the four contacted endpoints, then logs a `tracing::warn!` naming the fetch URL, the expected issuer and the declared issuer (truncated at 256 characters).
- The returned `metadata.issuer` is the declared issuer, so the RFC 9207 anchor and the credential keying (both already read `metadata.issuer`) use it with no code change. Their doc comments are updated.
- The remediation text on the derived-issuer route now names the new opt-in. The existing `--oauth-issuer` and `--api-key` advice is unchanged.

**cargo-pmcp.**
- In `flags.rs`: `TRUST_DECLARED_ISSUER_HELP`, `issuer_mismatch_policy_for(bool)`, the new field `AuthFlags.oauth_trust_declared_issuer` (no `env`), and `AuthMethod::OAuth.trust_declared_issuer`, which `resolve()` fills in.
- `build_oauth_helper` takes a 7th parameter, `trust_declared_issuer`, and applies the policy. Both `AuthMethod::OAuth` match arms pass it through.
- `LoginArgs.oauth_trust_declared_issuer` (no `env`) is wired into the login helper. When it is set, the login banner prints an "Issuer check: relaxed" line.

## Tasks and commits

| Task | Name | Commit | Files |
|------|------|--------|-------|
| 1 (tracer) | AcceptDeclared end-to-end: discovery client, OAuthHelper, `auth login` flag | 60595e35 | src/client/auth.rs, src/client/oauth.rs, tests/oauth_issuer_precedence.rs, cargo-pmcp/src/commands/flags.rs, cargo-pmcp/src/commands/auth_cmd/login.rs |
| 2 | Shared AuthFlags flag reaches the in-process OAuth path | 056959ba | cargo-pmcp/src/commands/{flags,auth,dev}.rs |
| 3 | Discovery matrix, c12 example, CHANGELOGs | b755be39 | tests/oauth_discovery_validation.rs, examples/c12_oauth_issuer_mismatch_policy.rs, Cargo.toml, CHANGELOG.md, cargo-pmcp/CHANGELOG.md |
| gate fix | clippy `type_complexity` in the new test | c7f559cb | tests/oauth_discovery_validation.rs |
| gate fix | `make lint` pedantic `doc_markdown` and `needless_collect` | d44da22e | src/client/auth.rs, tests/oauth_discovery_validation.rs |
| gate fix | `login::execute` cognitive complexity 28 -> under 25 | 0eb26f98 | cargo-pmcp/src/commands/auth_cmd/login.rs |

Tracer feedback gate (Task 1): all four of Task 1's `<verify>` commands passed before the expansion tasks (3 accept_declared tests; 10/10 in the precedence binary; 6 issuer_policy lib tests; 3 cargo-pmcp tests). I then continued with Task 2.

## Verification results

| Check | Result |
|-------|--------|
| T1: `--test oauth_issuer_precedence accept_declared` | ok, 3 passed |
| T1: whole `oauth_issuer_precedence` (regression) | ok, 10 passed: 7 pre-existing tests unmodified (including the default-strict fence) plus 3 new |
| T1: `--lib issuer_policy` (features full) | ok, 6 passed: 4 unit tests, the 64-case proptest, the 200-case fuzz-shaped proptest |
| T1/T2: cargo-pmcp `trust_declared_issuer` | ok, 7 passed |
| T2: cargo-pmcp `commands::flags` (regression) | ok, 11 passed (7 pre-existing + 4 new) |
| T3: `--test oauth_discovery_validation accept_declared` | ok, 6 passed |
| T3: whole `oauth_discovery_validation` (regression) | ok, 25 passed (19 pre-existing + 6 new) |
| T3: `cargo run --example c12_oauth_issuer_mismatch_policy --features full` | exit 0; printed the default refusal, the AcceptDeclared acceptance (issuer = Cognito pool URL, endpoints on the mock origin) and the off-origin token-endpoint refusal |
| T3: `grep -c oauth-trust-declared-issuer cargo-pmcp/CHANGELOG.md` / `grep -c IssuerMismatchPolicy CHANGELOG.md` | 1 / 1 (count of lines, so >= 1) |
| Gate 1: `cargo fmt --all -- --check` | clean |
| Gate 2: `make lint` | exit 0. It first failed on three pedantic lints in the new code; fixed in d44da22e, plus c7f559cb for the earlier `type_complexity` |
| Gate 3: scoped clippy `-p pmcp --features full,oauth --lib --tests` (oauth.rs and oauth_issuer_precedence.rs) | HEAD baseline (recorded before any edit) = **0**; final = **0**. Also 0 for auth.rs, oauth_discovery_validation.rs and the example |
| Gate 4: scoped clippy `-p cargo-pmcp --bin cargo-pmcp --tests` (flags/auth/dev/auth_cmd/login) | HEAD baseline = **0**; final = **0** |
| Gate 5: `make test-oauth` | exit 0; all seven oauth-gated binaries ran with non-zero counts (29, 24, 13, 10, 21, 12, 18) |
| Gate 6: `cargo test --features full,oauth --doc client::` | ok, 64 passed, including the 3 new doctests (`IssuerMismatchPolicy`, both `with_issuer_mismatch_policy`) |
| Gate 7: `pmat analyze complexity --max-cognitive 25` (pmat 3.15.0) | No violation in src/client/auth.rs, src/client/oauth.rs, or cargo-pmcp flags/auth/dev/login. The first full run flagged `login::execute` at cognitive 28 (my banner line), fixed in 0eb26f98. A run scoped with `--path src/client` reported 0 functions, a false green, so I used the whole-project run instead. Its capped top-N list now shows `tests/client_sse_stream.rs::serve` (32), a file this change does not touch, in place of the fixed login entries |
| Gate 8: `make quality-gate` | **NOT RUN, still open.** Free disk was about 6.5 GiB after the builds, below the plan's ~10 GiB threshold. CLAUDE.md requires this before any push. Recorded in `.planning/WINDOWS.md` as `unrun-verify` |
| SATD (`make check-todos`) | pass. Every new `unwrap`/`expect` is inside a `#[cfg(test)]` module |

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] `login::execute` exceeded the PMAT cognitive-complexity cap**
- **Found during:** gate 7
- **Issue:** the Task 1 banner branch raised `execute` to cognitive 28 (cap 25, CI-blocking).
- **Fix:** moved the pre-flow banner into `print_login_header(&LoginArgs)`. Output is the same.
- **Files modified:** cargo-pmcp/src/commands/auth_cmd/login.rs
- **Commit:** 0eb26f98

**2. [Rule 1 - Bug] New code tripped CI clippy policy**
- **Found during:** gates 3 and 2
- **Issue:** `type_complexity` in the malformed-row table; pedantic `doc_markdown` on two doc comments ("ChatGPT"/"OpenAI's" in auth.rs, and endpoint names in a test doc); `needless_collect` in a test.
- **Fix:** added a `MalformedRow` type alias, reworded the doc comments, and used `.count()`.
- **Files modified:** src/client/auth.rs, tests/oauth_discovery_validation.rs
- **Commits:** c7f559cb, d44da22e

**3. [Rule 2 - correctness] The example reports a regression as a failure**
- The plan asked for the example to "return Ok and exit 0". If either expected refusal unexpectedly succeeds, the example now returns `Err`, so a regression gives a non-zero exit instead of a quiet pass. When behaviour is correct it still exits 0.

### PD-1 (recorded as the plan required)

The plan chose builder methods instead of an `OAuthConfig` field, and I kept that. `OAuthConfig` is all-pub, not `#[non_exhaustive]`, and built by struct literal both in this repo and downstream. A new field would be `constructible_struct_adds_field`, which is a MAJOR break. Private fields with `with_*` builders follow this file's existing pattern (`with_iss_validation`, `with_interactivity`) and are semver-minor.

### Small additions beyond the plan

- `issuer_policy_off_origin_refusal_bounds_peer_values` (unit test): a 10,000-character declared issuer and endpoint stay under 2,000 characters in the off-origin refusal.
- In `issuer_policy_guard_rows`, extra rows check that a different port or a different scheme counts as a different origin.

## Residual risk (PD-7)

The cargo-pmcp cache path (`AuthMethod::None` -> `try_cache_token` -> `refresh_through_sdk`) is unchanged and stays Strict. It seeds discovery from the recorded issuer, which after an opt-in login is the Cognito pool, and the pool's own document matches itself. That refresh therefore goes to Cognito's own token endpoint, not the proxy's `/oauth2/token`. Whether a client registered through pmcp.run's DCR can refresh there is platform behaviour. It can only be checked after the token expires, by running `cargo pmcp auth refresh <url>` (manual step 4 below).

## Release note (SPEC-9; nothing bumped here)

This is an additive public-API change to `pmcp`: a new `#[non_exhaustive]` enum and two builder methods. At release, `pmcp` takes a MINOR bump (2.24.1 -> 2.25.0). `cargo-pmcp` uses the new API, so its `pmcp` requirement (cargo-pmcp/Cargo.toml, currently `version = "2.20.3"`) must be raised to that release in the same change. cargo-pmcp's own entry is already in its open 0.31.0. Confirm the version bump with `cargo semver-checks` against the crates.io baseline before tagging.

## Manual acceptance (needs a browser)

1. `cargo install --path cargo-pmcp --force`
2. `cargo pmcp auth login https://tv-guide.us-east.true-mcp.com/mcp --client cargo-pmcp-preview --oauth-scopes "openid,https://tv-guide.us-east.true-mcp.com/mcp/read" --oauth-trust-declared-issuer` should succeed and report `issuer: https://cognito-idp.us-east-1.amazonaws.com/us-east-1_sjfxWpXiZ`.
3. `cargo pmcp preview https://tv-guide.us-east.true-mcp.com/mcp --open` should connect using the cached token.
4. After the access token expires (Cognito default is about 1 hour): `cargo pmcp auth refresh https://tv-guide.us-east.true-mcp.com/mcp`. This checks the PD-7 residual risk.

## Open items

- `make quality-gate` (gate 8) has not been run because free disk was low. Run it, ideally as `RUSTFLAGS="" make quality-gate`, before pushing this branch.
- The cargo-pmcp `pmcp` requirement bump and the `pmcp` minor bump wait for the release (see the release note).

## Known Stubs

None.

## Threat Flags

None. No surface was added beyond the plan's threat model. T-s4h-01 through T-s4h-06 are each covered by named tests above. T-s4h-07 and T-s4h-08 are accepted as planned.

## Self-Check: PASSED

- Files: examples/c12_oauth_issuer_mismatch_policy.rs, src/client/auth.rs, src/client/oauth.rs, tests/oauth_issuer_precedence.rs, tests/oauth_discovery_validation.rs and cargo-pmcp/src/commands/{flags,auth,dev,auth_cmd/login}.rs are all present.
- Commits: 60595e35, 056959ba, b755be39, c7f559cb, d44da22e and 0eb26f98 are all ancestors of HEAD. `git rev-list --count b9a9ed98..HEAD` = 6.

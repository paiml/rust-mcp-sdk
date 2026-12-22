# cargo-pmcp: one target selection, per-environment sessions, project settings

Date: 2026-12-21. Status: draft for approval. Baseline: `upstream/main`, cargo-pmcp 0.31.2.
Branch this work off `upstream/main`; the local `main` checkout is at 0.24.3 and has diverged.

## Why

Several teams now build MCP servers with the SDK on one machine and deploy them to many
pmcp.run environments (dev, prod, and one per customer). Three things get in the way:

1. **A secret can go to the wrong host.** `cargo pmcp secret set` ignores the configured
   environment when the discovery cache is cold or older than an hour and posts the bearer token
   and the secret value to `https://api.pmcp.run/graphql`. Reported by the pmcp.run team in
   `pmcp-run/.planning/notes/sdk-team-request-secret-set-ignores-target-2026-12-21.md`.
2. **Only one login exists.** `cargo pmcp deploy login` writes a single `[pmcp-run]` entry to
   `~/.pmcp/credentials.toml` with no record of which deployment issued it. After
   `cargo pmcp configure use <other>` the stored tokens belong to the previous environment.
3. **`--target` means three things.** Before the subcommand it is an environment name, honoured
   only by `deploy`, `test`, `loadtest` and `landing`. On `deploy` it is an alias of
   `--target-type` that accepts an environment name but keeps only its type, so
   `cargo pmcp deploy --target prod` with the marker on `dev` deploys to dev. On `secret` it is a
   secret provider (`pmcp`, `aws`, `local`). On `landing deploy` it is a type.

All three come from one cause: each part of the pmcp.run code looks up "which deployment" on its
own, through process environment variables and a fallback to the public default.

## Vocabulary (used everywhere: flags, help, errors, docs)

- **Target type**: the deployment backend. `pmcp-run`, `aws-lambda`, `google-cloud-run`,
  `cloudflare-workers`, and so on. Flag: `--target-type <type>`.
- **Target** (an environment): a named entry of one type, such as `dev`, `prod` or `towelrads`.
  Flag: `--target <name>`. A target records its type, so `--target prod` implies the type.

## Goals

- Every command that reaches a deployment resolves the same target, once, in one place.
- A command can never contact pmcp.run without a resolved endpoint. No silent fallback to the
  public default when any pmcp.run target is configured.
- Logins for several environments coexist. Switching between dev and prod needs no re-login.
- `--target` and `--target-type` each have one meaning on every command.
- Settings exist at two levels, global (`~/.pmcp`) and project (`<project>/.pmcp`), so teams
  sharing one OS account do not see or disturb each other's environments.

## Non-goals

- A guard that compares the `assume`d AWS profile and region with the selected target. It stays
  in per-project scripts for now. (My call; the user did not rule on it.)
- Multiple environments per target type beyond pmcp.run behaviour. The model allows them; only
  pmcp.run sessions and discovery are built here.
- Changes to the pmcp.run platform, to `cargo pmcp auth` (the MCP-server OAuth cache in
  `~/.pmcp/oauth-cache.json`), or to the core `pmcp` crate.
- Deprecation aliases. The user decided against them.

## Anti-goals

- Any path where a token or secret value is sent to a host the user did not select.
- A team deploying to another team's customer through a typo.
- Two concurrent commands losing each other's stored login.

## Approaches considered

- **A. Patch the existing mechanism.** Keep the `PMCP_API_URL` hand-off through the process
  environment, mark more commands as target-consuming, key the stored login by `api_url`.
  Smallest change, but the scattered lookups remain and the next command can miss the target
  the way `secret` did.
- **B. Resolve once, pass it down.** `main` resolves one selection and hands it to commands; the
  pmcp.run code takes a session object and has no lookup or default of its own. Larger
  mechanical change (`graphql.rs`, `deploy.rs` and about a dozen callers change signature).
- **C. Resolve once into a process-wide slot.** Single resolution, smaller diff, but still hidden
  shared state.

**Chosen: B**, by the user. It is the only one where the wrong-host case cannot return from a
missed call site.

## Decisions made by the user

- Approach B.
- `--target <type>` is an immediate error, no deprecation period. Docs and CLAUDE.md are updated
  after the flags are clean.
- The flag names stay `--target` and `--target-type`. `--env` was considered and rejected: it is
  already `secret set --env <VAR>`, and "env" means environment variables across the CLI.
  Renaming the type flag to `--backend` was also considered and not taken.
- Global and project settings are both supported.
- When a project has its own settings file, only its targets are selectable inside that project.
  Global targets apply only where there is no project file.

## Design

### 1. Selection

Inputs, highest first: `PMCP_TARGET`, `--target <name>`, `<project>/.pmcp/active-target`.
(This is today's order, kept. My call.)

- `--target` becomes a true global flag and works before or after the subcommand.
- The name is looked up in the project file when one exists, otherwise in the global file.
- **Needed type.** Every command knows which type it needs. The pmcp.run-only commands
  (`package *`, `test upload/list/download`, `loadtest upload`, `landing deploy`,
  `deploy login/logout/oauth`, `secret` with the pmcp provider) need `pmcp-run`. `deploy` needs
  the type from `--target-type`, else from `.pmcp/deploy.toml`. (My call.)
- No name given: only targets of the needed type are counted. Exactly one, use it; several, fail
  and list them; none, see "public default" below. So one global pmcp-run target does not get
  picked for an `aws-lambda` project.
- A target named explicitly (flag, `PMCP_TARGET` or marker) whose type is not the needed one is
  an error naming both. `deploy init --target-type` is exempt, because it sets the type.
- The result is one value passed to the command: name, type, where it was defined (project or
  global), and the type's fields (for pmcp-run: `api_url`, `aws_profile`, `region`).
- `--target-type` is only needed when no target is selected. If both are given and disagree, or
  the selected target's type disagrees with `.pmcp/deploy.toml`, the command fails naming both.
- **Public default:** `https://api.pmcp.run` is used only when the type is `pmcp-run` and no
  pmcp.run target is defined in the applicable file.
- **Environment overrides** (`PMCP_API_URL`, `PMCP_RUN_API_URL`, `PMCP_RUN_GRAPHQL_URL`,
  `PMCP_RUN_COGNITO_CLIENT_ID`, `PMCP_RUN_COGNITO_DOMAIN`): honoured when no target is selected.
  With a target selected, a value that disagrees is refused with a message naming both. The two
  API URLs are compared with the target's `api_url`; the GraphQL URL and the Cognito values are
  compared with what discovery returns for that target. CI in a project that commits targets
  selects one with `PMCP_TARGET`. (My call.)
- Every command that uses a target prints the existing one-line banner: name, type, endpoint,
  and whether it came from the project or global file.

### 2. Flags

| Command | Before | After |
|---|---|---|
| any | `--target <name>` only before the subcommand | `--target <name>` anywhere |
| `deploy` | `--target-type`, alias `--target` taking type or name | `--target-type` only |
| `landing deploy` | `--target <type>` | `--target-type <type>` |
| `secret` | `--target <provider>` | `--provider <provider>`; default derived from the selected target's type |

- `--target` given a type name fails: "`pmcp-run` is a target type. Use `--target-type pmcp-run`,
  or `--target <name>` with one of: dev, prod."
- Target type names are reserved as target names. `configure add` refuses them. A settings file
  that already contains one still loads; `configure list` flags the entry, and selecting it
  fails with a hint to rename it by editing the file. `configure rename` and `remove` are not in
  scope. Secret-provider names need no reservation once `secret` uses `--provider`. (My call.)
- Every hint the CLI prints (for example `cargo pmcp deploy login --target pmcp-run`) is updated.

### 3. Settings files

- **Global:** `~/.pmcp/config.toml`, unchanged layout.
- **Project:** `.pmcp/targets.toml`, same `schema_version` and `[targets.<name>]` layout as the
  global file, no secrets, intended to be committed. It is a new file name because
  `<project>/.pmcp/config.toml` is already the secrets configuration (`SecretsConfig::load`) with
  a different layout. (My call.)
- **Where it is looked up:** walk up from the current directory, or from the `--manifest-path`
  directory when given, to the nearest ancestor holding `.pmcp/targets.toml`. A file at a
  monorepo root therefore covers every server under it. No `Cargo.toml` is required, so
  pure-config servers and commands run from any directory work. (My call.)
- **Project-only rule:** if a project file is found, the global file is not consulted for target
  definitions. There is no flag to reach around it. A secrets `config.toml` alone does not
  trigger the rule.
- **Secrets configuration** (`<project>/.pmcp/config.toml`): `[providers.pmcp] api_url` is a
  fourth source of "which host" and is removed; a file that still sets it is refused with a
  message pointing at the target. The top-level and per-profile `target` key (a provider) is
  renamed `provider`. Provider choice: `--provider`, then `--profile`, then the file's
  `provider`, then the selected target's type (`pmcp-run` gives pmcp, `aws-lambda` gives aws),
  then today's detection. `[providers.aws]` is unchanged. (My call.)
- `configure add` takes `--project` or `--global`. `configure list` and `configure show` print
  the origin of each target and whether it has a live session.
- `.pmcp/active-target` stays uncommitted. It is read from, and written by `configure use` to,
  the directory that holds the project file when there is one, otherwise where it lives today.

### 4. Sessions and discovery (pmcp.run)

- One session per deployment, keyed by the normalised `api_url`, so two target names pointing at
  one deployment share a login and two projects whose `prod` differ never collide.
- Stored under `~/.pmcp` only, never in a project. One file per deployment (my call:
  `~/.pmcp/sessions/<key>.toml`, owner-only permissions), written atomically under a lock.
- Each session records its `api_url` and the OAuth client it was issued for. If discovery later
  reports a different client, the session is treated as absent.
- Discovery results are cached per deployment the same way, so switching does not discard them.
- The old `[pmcp-run]` entry in `credentials.toml` and the old `pmcp-run-config.json` are not
  read. Each environment needs one fresh `deploy login`. `deploy logout` removes the selected
  environment's session.
- CI inputs keep working and are never stored: `PMCP_CLIENT_ID` + `PMCP_CLIENT_SECRET`,
  `PMCP_ACCESS_TOKEN`.

### 5. Passing it down

- The pmcp.run module exposes a session value holding the GraphQL endpoint and the token. It is
  built from a resolved target (discovery on a cache miss, refresh when expired).
- Every GraphQL function, the secret provider, and the `package`, `test`, `loadtest` and
  `landing` callers take that value. `get_api_base_url()`, `resolve_graphql_url()`,
  `configured_api_base_url()` and `DEFAULT_GRAPHQL_URL` as a fallback are removed.
- `main` stops writing `PMCP_API_URL` into the process environment. `AWS_PROFILE` and
  `AWS_REGION` are still set from the target before any AWS client is built.
- Discovery failure for a selected target is an error naming the target and URL.
- **Stated exception:** `src/bin/capture_contract.rs` is a separate developer binary with its own
  endpoint lookup and machine-to-machine token exchange. It is not migrated here. (My call.)

## Testing (the project's standing rules apply: unit, property, fuzz, example)

- The pmcp.run team's case: non-default `api_url`, empty and expired cache, `secret set`, `get`,
  `list` and `delete` contact only the configured host. Use a local mock server.
- `deploy --target prod` with the marker on `dev` reaches prod.
- Two sessions coexist; switching uses the right one; concurrent refreshes lose nothing.
- Project file present: a global-only name is refused. No project file: global names work.
- Property tests on selection precedence and on session-key normalisation.

## Release

- cargo-pmcp minor bump (breaking CLI on a 0.x line); no other crate changes version.
- Docs in all three shapes (README, pmcp-book, pmcp-course), this repo's CLAUDE.md, and a reply
  note to the pmcp.run team listing the flag changes their scripts need.

## Left to the builder

- Type and function names, the lock mechanism, the session-key encoding.
- Whether the first `deploy login` deletes the legacy `[pmcp-run]` entry.
- Order of the mechanical signature changes.

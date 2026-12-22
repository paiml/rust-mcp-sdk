# `cargo-pmcp` 0.32: one login per environment, and new flags

**To:** pmcp.run platform team
**From:** PMCP SDK team, 2026-12-22
**Version:** `cargo-pmcp` 0.32.0, in SDK release v2.27.1
**Also answers:** `sdk-team-request-secret-set-ignores-target-2026-12-21.md`

You can now stay logged in to every pmcp.run environment at once and switch between them without a
new login. `secret` commands go to the environment you selected. Some commands change, and the old
forms stop working, so please read "Commands to change" before you upgrade.

## Upgrade

```bash
cargo install cargo-pmcp --version 0.32.0 --locked
cargo pmcp configure list                    # your targets, and which have a login
cargo pmcp deploy login --target <env>       # once per environment; 0.31 logins are not read
cargo pmcp configure use <env>               # switch the default for this project
cargo pmcp deploy --target <env>             # or name the environment for one command
```

## Your report

Confirmed, and reproduced by a test before the fix: with a cold discovery cache the CLI connected to
`api.pmcp.run:443` whatever the target. All three things you asked for are in:

- A cache miss runs discovery against the selected target's `api_url`.
- There is no fallback host any more. When discovery fails, the command stops with an error that
  names the target and the URL.
- Tests cover `secret set`, `get`, `list` and `delete` with an empty and an expired cache, and fail
  if anything but the configured host is contacted.

The cause was wider than the secret provider. Each part of the pmcp.run code looked up "which
deployment" for itself, and token refresh had the same defect. The CLI now decides once, before the
command runs, and passes that deployment down.

`secret` also no longer prints request variables or responses in verbose mode, since both can hold
secret values.

**Worth checking on your side:** secrets set with an earlier version while `api.pmcp.run` was
reachable may have gone to the public service. Consider rotating any that you cannot account for.

## Commands to change

| Before | After |
|--------|-------|
| `cargo pmcp deploy --target pmcp-run` | `cargo pmcp deploy --target <env>`, or plain `cargo pmcp deploy` with an active target |
| `cargo pmcp deploy init --target pmcp-run` | `cargo pmcp deploy init --target-type pmcp-run` |
| `cargo pmcp secret … --target pmcp` | `cargo pmcp secret …`, or `--provider pmcp` |
| `cargo pmcp landing deploy --target pmcp-run` | `cargo pmcp landing deploy` |
| `target = "pmcp"` in `.pmcp/config.toml` | `provider = "pmcp"` |
| `api_url` under `[providers.pmcp]` | remove it; the target's `api_url` is used |

There is no transition period: the old forms fail with a message that shows the new one.

**This reverses a rule in your instructions.** From 0.32, `cargo pmcp deploy --target <env>` is the
correct way to name an environment, before or after `deploy`. Up to 0.31 it was wrong, so change
these together with the CLI version:

- `CLAUDE.md`, the rule "Never write `cargo pmcp deploy --target <env>`" (near line 339).
- `.claude/skills/deploy-built-in-server/SKILL.md`, the same rule (near lines 93 and 119).
- `AGENTS.md`, the built-in server commands (near line 441): drop `--target pmcp-run`, or replace it
  with `--target <env>`.
- The spike-findings skills that show `cargo pmcp deploy --target pmcp-run`.

## Logins

Each environment has its own login, so sessions can run in parallel, in separate terminals too.

CI is unaffected: `PMCP_CLIENT_ID` with `PMCP_CLIENT_SECRET`, or `PMCP_ACCESS_TOKEN`, still take
precedence and are never stored.

## Stricter on purpose

- Several targets fit and none is selected: the command stops and lists them. `secret` does too,
  instead of guessing a store; local secrets then need `--provider local`.
- An `api_url` must use `https`, except on the local machine.
- `PMCP_API_URL` and the `PMCP_RUN_*` overrides apply only when no target is selected. A value that
  disagrees with the selected target is refused, naming both.
- A target named after a type, such as `pmcp-run`, cannot be selected until renamed.

## Optional: project targets

`cargo pmcp configure add <env> --project …` writes `.pmcp/targets.toml`, to be committed. In a
project with that file only its targets can be selected, so teams that share a machine cannot
deploy to each other's environments. Keep `.pmcp/active-target` out of version control.

## Known problem

`landing deploy` takes the server ID and endpoint from the last server deploy, even if that went to
another environment. Until this is fixed, deploy the server to an environment right before you deploy
its landing page there. `--server` alone does not change the endpoint.

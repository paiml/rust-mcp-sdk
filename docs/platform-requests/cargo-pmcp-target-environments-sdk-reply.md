# SDK reply: `secret set` ignored the configured target, and what else changes in `cargo-pmcp` 0.32

**To:** pmcp.run platform team
**Answers:** `sdk-team-request-secret-set-ignores-target-2026-12-21.md`
**Status:** in review; ships with `cargo-pmcp` 0.32.0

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

**This reverses a rule in your instructions.** Your `CLAUDE.md` and the `deploy-built-in-server`
skill say never to write `cargo pmcp deploy --target <env>`. From 0.32 that is the correct way to
name an environment, before or after `deploy`. Up to 0.31 the rule still holds, so change the
instructions together with the CLI version.

## Logins

Each environment has its own login, so switching needs no new one and sessions can run in parallel.
Logins from 0.31 are not read. Once per environment:

```bash
cargo pmcp deploy login --target <env>
```

`cargo pmcp configure list` shows which targets have one.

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

# cargo pmcp deploy

Deploy MCP server to cloud platforms.

## Usage

```
cargo pmcp deploy [OPTIONS] [SUBCOMMAND]
```

When invoked without a subcommand, builds and deploys to the configured target.

## Description

Deploy to AWS Lambda, Google Cloud Run, Cloudflare Workers, or pmcp.run. Includes full lifecycle management: init, deploy, logs, metrics, test, rollback, and destroy.

## Deploy Options

| Option | Description |
|--------|-------------|
| `--target <NAME>` | Named target (environment) such as `dev` or `prod`. See [`configure`](configure.md) |
| `--target-type <TYPE>` | Deployment backend: `aws-lambda`, `azure-container-apps`, `cloudflare-workers`, `google-cloud-run`, `pmcp-run`. Only needed when no target is selected and `.pmcp/deploy.toml` does not say |
| `--shared-pool <POOL>` | Use shared OAuth pool for SSO (pmcp-run only) |
| `--no-oauth` | Skip OAuth configuration during deployment |
| `--regenerate-stack` (alias `--force`) | Overwrite a **hand-modified** `deploy/lib/stack.ts`. By default a hand-modified file is **preserved** (so an operator-curated stack is never silently clobbered); an unmodified scaffold is regenerated from the loaded config without this flag. See [Unmodified vs hand-modified `stack.ts`](#unmodified-vs-hand-modified-stackts). |
| `--no-post-deploy-test` | Skip the [post-deploy verification](#post-deploy-verification-and-exit-codes) |
| `--post-deploy-tests <CHECKS>` | Run only these checks, comma-separated: `connectivity`, `conformance`, `apps` |
| `--on-test-failure <MODE>` | `fail` (default) or `warn`; overrides `[post_deploy_tests] on_failure`. See [exit codes](#post-deploy-verification-and-exit-codes) |
| `--apps-mode <MODE>` | `standard`, `chatgpt` or `claude-desktop` (default) for the `apps` check |

## Subcommands

| Subcommand | Description |
|------------|-------------|
| `init` | Initialize deployment configuration |
| `logs` | View deployment logs |
| `metrics` | View deployment metrics |
| `test` | Test the deployment |
| `rollback` | Rollback to previous version |
| `destroy` | Remove the deployment |
| `secrets` | Manage deployment secrets |
| `outputs` | Show deployment outputs |
| `login` | Login to deployment target |
| `logout` | Logout from deployment target |
| `oauth` | Manage OAuth configuration |
| `status` | Check async operation status |

---

## deploy (no subcommand)

Build and deploy to the configured target.

```
cargo pmcp deploy --target-type aws-lambda
cargo pmcp deploy --target-type pmcp-run --shared-pool agent-framework
```

### Flow

For AWS Lambda targets, `cargo pmcp deploy` runs:

1. Loads `.pmcp/deploy.toml` via `DeployConfig::load`.
2. **Validates the `[iam]` section** — runs the same gate as [`cargo pmcp validate deploy`](validate.md#validate-deploy) and fails fast before any AWS API call if validation errors are present. Warnings print to stderr but don't block.
3. Builds the Lambda binary (once: the `npx cdk deploy` fallback deploys the binary this step built).
4. **Routes the deploy.** An unmodified `deploy/lib/stack.ts` scaffold is deployed by the native CloudFormation engine (no Node.js), as `{[server] name}-stack`, straight from `.pmcp/deploy.toml`. A hand-modified one goes through `npx cdk deploy` (steps 5-7). See [Unmodified vs hand-modified `stack.ts`](#unmodified-vs-hand-modified-stackts).
   - The native engine uploads the function's zip to `pmcp-deploy-<account>-<region>/{[server] name}/bootstrap-<digest>.zip`. The zip is deterministic (entries in name order, a fixed 1980-01-01 mtime, permissions 0755 for executables and 0644 otherwise), so the same binary gives the same bytes, key and `CodeSha256`, and an unchanged redeploy leaves the stack alone ("No updates are to be performed"). Before 0.28.1 every entry carried the build time, so every deploy updated the function.
   - After a successful native deploy, an unmodified `stack.ts` is regenerated from `.pmcp/deploy.toml` and an unmodified `deploy/bin/app.ts` is pointed at `[server] name`, exactly as the `npx cdk deploy` path does before deploying, so a later fallback to `npx cdk deploy` deploys the same stack. Before 0.28.1 a rename deployed natively left both naming the old server.
5. On the `npx cdk deploy` path, when both scaffold files are still cargo-pmcp's own (`stack.ts` unmodified or missing, `deploy/bin/app.ts` unmodified), **points `app.ts` at the current `[server] name`**. Then it **checks the stack identity** — see [Stack-identity guard](#stack-identity-guard). This runs before step 6 can overwrite a hand-modified `stack.ts`. A missing `stack.ts` is scaffolded first, because the CDK app cannot be listed without it, and is removed again if the guard refuses (as is an `app.ts` change).
6. **Regenerates `deploy/lib/stack.ts` from the loaded config** — splices the `[iam]` and `[metadata]` declarations, and the function's `[server]` sizing and `[environment]`, into the CDK template at single seams. Changes to `.pmcp/deploy.toml` therefore take effect on the next `cargo pmcp deploy` without manual re-init. **Guard:** a **hand-modified** `stack.ts` is **preserved** (the write is skipped and a one-line `preserved existing deploy/lib/stack.ts` notice prints) so an operator-curated stack is never silently overwritten. Pass `--regenerate-stack` (alias `--force`) to overwrite it. An unmodified scaffold, or a missing file, is written flag-free.
7. Runs `cdk deploy {[server] name}-stack --require-approval never`, naming the stack explicitly.

The deploy prints the stack outputs once, at the end.

### Unmodified vs hand-modified `stack.ts`

Every time cargo-pmcp writes `deploy/lib/stack.ts` (at `deploy init`, and whenever a deploy regenerates it) it records the file's SHA-256 in `deploy/.pmcp-scaffold.toml`. **Hand-modified** means "differs from the `stack.ts` cargo-pmcp last wrote". Commit `deploy/.pmcp-scaffold.toml` with `deploy/`; do not edit it.

Since 0.28.1 the record holds `deploy/bin/app.ts` too (`bin/app.ts`, beside `lib/stack.ts`), written by `deploy init` and whenever a deploy rewrites `app.ts`. A record written by 0.28.0 has no `app.ts` entry; for it (and with no record at all) `app.ts` counts as unmodified when it is exactly the scaffold `deploy init` renders for some name, as in 0.28.0, and is then recorded. Once recorded, any edit makes `app.ts` hand-modified, including a hand edit of its `serverName` literal.

Before cargo-pmcp 0.28.0, "hand-modified" meant "differs from what the *current* `.pmcp/deploy.toml` would render". A `[server] name` rename, an `[iam]` or `[metadata]` change, or a newer cargo-pmcp template therefore made an untouched scaffold look hand-modified: the deploy fell back to `npx cdk deploy`, built the binary twice, and ignored `[server] memory_mb`/`timeout_seconds`. With the record, those changes keep the scaffold unmodified; the scaffold is regenerated to match the config.

**Projects initialized before 0.28.0** have no record. On their first deploy, the old comparison runs once, widened to the renders `deploy init` itself could have produced: the current config, or the init-time one (the name in the file's own `serverName` literal, with empty `[iam]`/`[metadata]`). A match is recorded and from then on the record decides. A file that matches nothing stays hand-modified, as before.

A `stack.ts` scaffolded with `deploy init --oauth cognito` is never recorded: `cargo pmcp deploy` regenerates only the plain scaffold, so recording the Cognito one would let a deploy replace it. It keeps deploying through `npx cdk deploy`, as before.

### Stack-identity guard

cargo-pmcp names, reports, reads outputs for, and destroys an `aws-lambda` deployment as `{[server] name}-stack`. The stack `npx cdk` acts on is whatever `deploy/bin/app.ts` declares, and `deploy init` writes the server name into `app.ts` as a literal (`const serverName = '...'`). An **unmodified** `app.ts` follows `[server] name` on its own (when `stack.ts` is unmodified too): the deploy rewrites the literal, and a rename deploys a **new** stack. A hand-edited `app.ts`, or one next to a hand-modified `stack.ts` (whose own `serverName` still names the old function), is left alone, and after a rename the two disagree. Before the guard, `cdk deploy` then silently updated the **old** stack in place.

Before `cdk deploy`, cargo-pmcp runs `npx cdk list` in `deploy/`, with the same environment the deploy uses, and refuses unless the app declares `{[server] name}-stack`. When `cdk list` also prints a CloudFormation name (`id (stackName)`), that name must match too. If `cdk list` itself fails, the operation is refused (the stack cannot be verified). A refusal happens before any CloudFormation change and before `--regenerate-stack` rewrites `stack.ts`, and it names both stacks:

```
refusing to run `cdk deploy`: deploy/bin/app.ts does not declare the stack cargo-pmcp targets.
  expected: acme-stack  (from `[server] name = "acme"` in .pmcp/deploy.toml)
  declared: old-server-stack
Nothing was deployed; CloudFormation is unchanged.
```

To recover, choose one:

- **Keep deploying the existing stack:** set `[server] name` back to the name the declared stack was created with (the error suggests it, e.g. `[server] name = "old-server"`).
- **Deploy under the new name:** set `const serverName = '<new name>';` in `deploy/bin/app.ts`, and the same `serverName` in `deploy/lib/stack.ts` if you customized it (an unmodified `stack.ts` is regenerated for you), then re-run. This creates a **new** stack; the old one keeps running until you delete it (`aws cloudformation delete-stack --stack-name <old>-stack --region <region>`).

The guard applies only to the `npx cdk deploy` path. The native CloudFormation engine (used for an unmodified scaffold) deploys `{[server] name}-stack` directly from `.pmcp/deploy.toml` and never reads `app.ts`; after it deploys, it points an unmodified `app.ts` at `[server] name` (see step 4 above), so a later `npx cdk deploy` passes the guard. `destroy` deletes the stack through CloudFormation and does not use `npx cdk` (see [deploy destroy](#deploy-destroy)). The `pmcp-run` target runs `cdk synth`, never `cdk deploy`, and keys the deployment on `[server] name`, so it is not affected.

### Renaming a deployment

Set `[server] name` in `.pmcp/deploy.toml` (or run `cargo pmcp deploy init --name <new>`) and deploy. With unmodified scaffolds, the deploy creates a **second** stack, `<new>-stack`, with a function named `<new>`; the old stack keeps running until you destroy it (set the old name back and run `cargo pmcp deploy destroy`, or `aws cloudformation delete-stack --stack-name <old>-stack --region <region>`).

**A rename deployed by cargo-pmcp before 0.28.0 with `--regenerate-stack`** renamed the function *inside the old stack*: the old stack, `<old>-stack`, now owns a function named `<new>`. Creating `<new>-stack` would fail with "already exists" and leave it in `ROLLBACK_COMPLETE`, so the native engine checks first and refuses, naming the owning stack. Choose one:

- **Keep the existing deployment:** set `[server] name` back to the old name and deploy. The function gets its old name back.
- **Replace it:** delete the old stack (`aws cloudformation delete-stack --stack-name <old>-stack --region <region>`), wait for the deletion to finish, then deploy under the new name.

If a deploy already left `<new>-stack` in `ROLLBACK_COMPLETE`, delete that stack first (`cargo pmcp deploy destroy` with the new name does it).

> Both generated stacks (`pmcp-run` and `aws-lambda`) emit a stable `McpRoleArn` CFN output with `exportName: pmcp-${serverName}-McpRoleArn` — consume it from external stacks via `Fn::ImportValue` instead of looking up the role by its CFN-generated name.

### Declaring IAM

To give the deployed Lambda AWS permissions (DynamoDB, S3, SecretsManager, …), add an `[iam]` section to `.pmcp/deploy.toml`. See:

- [IAM.md](../IAM.md) — how-to guide with recipes, troubleshooting, and migration from hand-written bolt-on stacks
- [DEPLOYMENT.md § IAM Declarations](../../DEPLOYMENT.md#iam-declarations-iam-section) — schema reference and full translation tables
- [`cargo pmcp validate deploy`](validate.md#validate-deploy) — pre-flight the config before deploying

### Config-driven stack metadata (`[metadata]`)

The generated `deploy/lib/stack.ts` advertises two MCP metadata literals into the synthesized CDK stack: `mcp:serverType` and `mcp:snapshotBaked`. By default `mcp:serverType` is `'custom'` for pmcp.toml/custom servers and `mcp:snapshotBaked` is omitted. To make these **reproducible-from-config** — so regenerating the stack (`--regenerate-stack`) reproduces your curated values instead of the defaults — add a `[metadata]` block to `.pmcp/deploy.toml`:

```toml
[metadata]
server_type = "graph-rag"   # overrides the mcp:serverType literal (default 'custom')
snapshot_baked = true        # emits the additive mcp:snapshotBaked:'true' literal
```

| Key | Type | Effect |
|-----|------|--------|
| `server_type` | string | Overrides the `mcp:serverType` template literal. |
| `snapshot_baked` | bool | When `true`, emits the additive `mcp:snapshotBaked` literal; when absent/`false`, the literal is omitted. |

Both keys are optional. **Absent the `[metadata]` block, behavior is unchanged** and the generated stack is byte-identical to prior releases (non-opting servers emit no `mcp:snapshotBaked` and keep the default `mcp:serverType`). Because these are reproducible-from-config, regenerating `stack.ts` with `--regenerate-stack` is safe — your curated metadata is reproduced rather than lost.

> See `cargo run -p cargo-pmcp --example deploy_stack_metadata` for a runnable walkthrough of the guard + `[metadata]` workflow.

### Environment variables (`[environment]`)

Non-sensitive runtime configuration goes in the `[environment]` block of `.pmcp/deploy.toml`:

```toml
[environment]
RUST_LOG = "info"
GRAPHRAG_ENDPOINT = "https://graphrag.internal"
```

How `[environment]` reaches the deployed Lambda depends on the target:

- **`pmcp-run`** — after `cdk synth`, `cargo pmcp deploy` merges every `[environment]` key **directly into each `AWS::Lambda::Function`'s `Environment.Variables`** in the synthesized CloudFormation template before upload. This is **construct-agnostic**: it lands the keys regardless of how the `stack.ts` was authored, including shared/managed constructs (e.g. `OpenApiMcpServerStack`) that hardcode `environment: {}` and read no `process.env`. Secrets are **excluded** from this merge (they keep their server-side injection path) and never enter the template.
- **`aws-lambda`, unmodified `stack.ts` scaffold** (both engines) — `[environment]` is rendered into the MCP function's environment, on top of a `RUST_LOG = "info"` default. The native CloudFormation engine renders it into the template; the `npx cdk deploy` path regenerates `deploy/lib/stack.ts` with the values as literals in its `environment: {}` block (the same way it carries `[iam]`). On an OAuth (Cognito) stack rendered by the native engine, the OAuth proxy and authorizer functions get the same variables.
- **`aws-lambda`, hand-modified `stack.ts`** — the file is authoritative. `[environment]` is passed as env vars onto the CDK child process (the **same transient path** resolved `[secrets]` use) and reaches the Lambda only when `stack.ts` reads it via `process.env.<KEY>` inside its `environment: {}` block.

Before cargo-pmcp 0.28.0 neither `aws-lambda` engine read `[environment]`: the native engine and the scaffold both fixed the function's environment to `RUST_LOG=info`, so runtime configuration meant editing `stack.ts`, which then made it hand-modified.

`[environment]` values are **never written back to `deploy.toml`**.

**Precedence:**

- **`pmcp-run` (template merge):** a declared `[environment]` entry **OVERRIDES** the construct's hardcoded value on key collision — e.g. `RUST_LOG = "warn"` beats a construct default of `info`. This is a locked product decision so `deploy.toml` is the single source of truth for runtime configuration.
- **`aws-lambda`, unmodified scaffold:** `[environment]` overrides the `RUST_LOG = "info"` default. Variables the native engine sets to wire the runtime win over a same-named `[environment]` key, and the deploy names any such key in a warning: the AWS Lambda Web Adapter's `AWS_LAMBDA_EXEC_WRAPPER`, `PORT` and `AWS_LWA_READINESS_CHECK_PATH` for a built-in (config-only) server, and `COGNITO_REGION`, `COGNITO_USER_POOL_ID` and `DCR_TABLE_NAME` on an OAuth stack.
- **`aws-lambda`, hand-modified `stack.ts`:** a hardcoded literal in the `stack.ts` `environment: {}` block wins over a same-key `[environment]` entry unless the stack reads `process.env.<KEY>` — the mechanism is *additive-fill* there.
- **Secrets always win:** if a key appears in **both** `[environment]` and `[secrets]`, the resolved **secret wins**: it is excluded from the `pmcp-run` merge and injected as the authoritative sensitive value. On `aws-lambda` the `[environment]` entry is left out of the template and `stack.ts` (the deploy says so), so it can never shadow the secret. No resolved secret value is ever written to a template or to `stack.ts`. Delivering resolved `[secrets]` to an `aws-lambda` function whose `stack.ts` does not read `process.env` is not implemented.

**Fail-loud (`pmcp-run`).** If `[environment]` is non-empty but the synthesized template contains **no** `AWS::Lambda::Function` resource to inject into, `cargo pmcp deploy` prints a prominent stderr warning naming the affected keys instead of silently dropping them.

> **Preserved-stack warning.** When `deploy/lib/stack.ts` is preserved (a hand-modified stack.ts already exists) and `.pmcp/deploy.toml` declares a non-empty `[iam]` and/or `[environment]` section, `cargo pmcp deploy` prints a prominent stderr warning. `[iam]` is spliced only when `stack.ts` is (re)generated (`--regenerate-stack`). For `[environment]`, the `pmcp-run` target applies it construct-agnostically via the post-synth template merge (a preserved stack.ts does not block it); on `aws-lambda` a preserved `stack.ts` must read the matching `process.env.<KEY>`. On `aws-lambda` the warning also covers declared `[server] memory_mb`/`timeout_seconds`/`ephemeral_storage_mb` (see [Lambda sizing](#lambda-sizing-server-memory_mb--timeout_seconds--ephemeral_storage_mb)), because the `cdk deploy` path uploads no template to merge them into, so a preserved `stack.ts`'s own literals are authoritative; `pmcp-run` does **not** warn about sizing, since its post-synth merge honors it there. This makes the previously-silent no-op loud at deploy time instead of surfacing as a runtime `500`.

### Lambda sizing (`[server] memory_mb` / `timeout_seconds` / `ephemeral_storage_mb`)

```toml
[server]
name = "okf-demo"
memory_mb = 1024              # Lambda MemorySize
timeout_seconds = 60          # Lambda Timeout
ephemeral_storage_mb = 4096   # Lambda EphemeralStorage (/tmp), 512-10240
```

All three keys are **optional**. Omitting one means "leave whatever the deploy
path's own default is" — it does **not** mean "512"/"30". That distinction is
deliberate: with a parse-time default there is no way to tell an omitted key
from an explicit one, and materializing 512 over the `pmcp-run` engine's
built-in 256 would silently resize every function that never asked. An omitted
`ephemeral_storage_mb` leaves Lambda's 512 MB `/tmp`.

`ephemeral_storage_mb` must be within Lambda's 512-10240 MB range. A value
outside it fails the deploy before the build starts, and fails
[`cargo pmcp validate deploy`](validate.md#validate-deploy).

Which paths honor them:

| Deploy path | `memory_mb` | `timeout_seconds` | `ephemeral_storage_mb` |
|---|---|---|---|
| **`pmcp-run`** (both the `pmcp-cfn-renderer` and `npx cdk synth` engines) | ✅ applied | ✅ applied | ✅ applied |
| **`aws-lambda`** via the native CloudFormation engine | ✅ applied | ✅ applied | ✅ applied |
| **`aws-lambda`** via `npx cdk deploy`, unmodified `stack.ts` | ✅ rendered into `stack.ts` | ✅ rendered into `stack.ts` | ✅ rendered into `stack.ts` |
| **`aws-lambda`** via `npx cdk deploy`, hand-modified `stack.ts` | ⚠️ warns — the `stack.ts` literal is authoritative | ⚠️ warns | ⚠️ warns |
| **`google-cloud-run`** | n/a — uses `[server] memory` | n/a | n/a |

On `pmcp-run`, `cargo pmcp deploy` rewrites `Properties.MemorySize` /
`Properties.Timeout` / `Properties.EphemeralStorage.Size` **in the synthesized
CloudFormation template**, after engine routing and before upload — the same
post-synth seam `[environment]` uses. Because it runs after routing it works
for a **hand-edited, preserved `stack.ts`** too (those always route through
`npx cdk synth`), which is the case that matters: the sizing literal a human
once patched into `stack.ts` no longer has to be kept in sync by hand.

On `aws-lambda`, the native CloudFormation engine applies the same merge to the
template it renders (the renderer itself pins the memory to 512 MB and renders
no ephemeral storage). On the `npx cdk deploy` path there is no template to
merge into: an unmodified scaffold is regenerated with `memorySize`, `timeout`
and `ephemeralStorageSize` from `deploy.toml`, while a hand-modified `stack.ts`
is preserved and its own literals win.

Unlike the `[environment]` merge, this one targets **only the MCP function** —
the `AWS::Lambda::Function` whose `FunctionName` equals `[server] name`. An
OAuth-enabled stack renders three Lambdas at three sizings
(`<name>-oauth-proxy` 256/30, `<name>` 512/30, `<name>-authorizer` 256/**10**);
resizing the 10-second authorizer would be a regression, not a fix.

The merge is **loud**. It prints what it changed, per property:

```
   ✅ Applied [server] sizing — McpFunction: EphemeralStorage.Size (unset) -> 4096
   ✅ Applied [server] sizing — McpFunction: MemorySize 256 -> 1024
   ✅ Applied [server] sizing — McpFunction: Timeout 30 -> 60
```

**Precedence — `deploy.toml` WINS over the `stack.ts` literal.** This is a
deliberate divergence from the `[environment]` rule two sections above, where
the literal wins. The two are not analogous: `[environment]` is a **map**, so
"the literal wins" is a coherent *additive fill* — `deploy.toml` contributes
keys the construct never set. `memorySize` is a **scalar the construct always
sets**, so "the literal wins" would degenerate to "the config is inert", which
is the defect this behavior exists to fix. If you want a different size on
`pmcp-run`, change `deploy.toml` — it is the source of truth.

**Fail-loud.** If sizing is declared but the synthesized template contains no
`AWS::Lambda::Function` matching `[server] name`, `cargo pmcp deploy` prints a
prominent stderr warning naming the expected function and the declared values
instead of dropping them.

**Hand-modified `stack.ts` on `aws-lambda`.** A preserved `stack.ts` keeps its
own `memorySize`/`timeout`/`ephemeralStorageSize`, so a declared sizing is not
applied there; the [preserved-stack warning](#environment-variables-environment)
says so. Edit the literals in `deploy/lib/stack.ts`, or pass
`--regenerate-stack` to re-render it from `deploy.toml` (this discards the hand
edits).

> **History.** Before this behavior existed, `memory_mb` was parsed and read by
> **zero** production code paths on every target, while its own schema doc
> claimed "used by AWS targets" — so operators set it in good faith, got the
> hardcoded 256, and found out when a snapshot-baked server OOMed on its first
> request with nothing in the logs. `timeout_seconds` had a subtler form of the
> same problem: the CFN renderer honored it while the TypeScript scaffold did
> not, so the same `deploy.toml` produced a different Timeout depending on
> whether a human had ever touched `stack.ts`. Until 0.28.0 the `aws-lambda`
> target still dropped `memory_mb` on both of its engines (the native engine
> pinned 512 MB and warned; the scaffold hardcoded 512) — a CPU-bound tool
> measured 6.1 s at 512 MB and 2.1 s at 1769 MB.

### Build options (`[build]`)

```toml
[build]
features = ["remote-model"]     # cargo features of the Lambda package
no_default_features = true      # build without its default features
```

Both keys are optional. On the `aws-lambda` and `pmcp-run` targets, which build
the Lambda binary with `cargo lambda build --release --arm64` in the Lambda
package's directory, `cargo pmcp deploy` adds `--no-default-features` and
`--features=<list>`. The features are that package's own; enable a
dependency's feature as `dep/feature`. Use this when the deployable binary
needs a different feature set than a local build, for example a server that
fetches its model weights at runtime instead of embedding them.

Each entry is one feature name. A name that is empty, starts with `-`, or
contains a comma or whitespace is refused before the build (and by
`cargo pmcp validate deploy`), and a misspelled key in `[build]` fails to load
instead of being ignored. The container targets (`google-cloud-run`,
`azure-container-apps`) build from their Dockerfile and do not read `[build]`.

> To build into a different target directory, set `CARGO_TARGET_DIR`;
> `cargo lambda build --target-dir <dir>` fails upstream (cargo-lambda passes the
> flag on to `cargo metadata`, which rejects it).

### Post-deploy verification and exit codes

After a successful deploy, `cargo pmcp deploy` runs `cargo pmcp test check`, `test conformance` and (when the project has widgets) `test apps` against the MCP endpoint of the new deployment. Configure it with `[post_deploy_tests]` in `.pmcp/deploy.toml` or the flags above.

**The endpoint** is the URL the target reports plus `[server] mcp_path`:

| Target | URL verified and printed |
|---|---|
| `google-cloud-run` | `<service URL><mcp_path>`; `mcp_path` defaults to `"/mcp"` |
| `pmcp-run` | the platform URL, which already ends in `/mcp` (`mcp_path` is ignored, with a note when it differs) |
| `aws-lambda`, `azure-container-apps`, `cloudflare-workers` | the reported URL; `<URL><mcp_path>` when `mcp_path` is set |

```toml
[server]
mcp_path = "/mcp"   # or "/" for a server that serves MCP at the root
```

`mcp_path` must start with `/` and carry no query (`?`), fragment (`#`), whitespace or control characters; anything else fails the deploy before the build and fails `cargo pmcp validate deploy`. When a path is appended, `deploy outputs` and the deploy summary print the endpoint as the URL and keep the reported one as `service_url`. Before 0.28.0 every target verified the reported URL, so a Cloud Run server mounted at `/mcp` failed every check.

**Output.** A verification that passes prints one line naming the endpoint and the checks that ran:

```
✓ Verified https://abc123.execute-api.us-east-1.amazonaws.com/mcp: connectivity, conformance, apps
```

A verification that does not run says so and why: `--no-post-deploy-test`, `[post_deploy_tests] enabled = false`, or no configured check applies (`apps` runs only when the project has widgets). A failing one prints the failure banner (stderr). `--quiet` prints none of these. Before 0.28.1 a passing verification printed nothing.

**Exit codes.** The deploy itself has already succeeded when the checks run: the new revision is live either way.

| `on_failure` | every check passed | a check failed (including an HTTP 4xx answer) | infrastructure: unreachable endpoint, timeout, HTTP 5xx |
|---|---|---|---|
| `fail` (default) | 0 | 3 | 2 (also when another check failed) |
| `warn` | 0 | 0 | 0 |

Each failed check is classified by what the endpoint did, whichever check reported it:

- **A failed check (3):** the endpoint was reached and answered, including an HTTP 4xx (401, 403, 404, 405, ...): the service is up and the check failed against it.
- **Infrastructure (2):** no verdict on the deployed code could be reached: the endpoint was unreachable (a connect, DNS or TLS error), a check timed out, the endpoint answered an HTTP 5xx, or the check's child process failed.

Before 0.28.1 the class was the child's own: `test apps` reported every failed connectivity check, a clean 404 included, as an infrastructure error (so `mcp_path = "/nope"` exited 2), while `test check` and `test conformance` reported a refused connection and a 5xx as failed tests (3). The failure banner is printed in every failing case; under `warn` it ends with a line saying the deploy continues. With `CI` set, `fail` also prints a `::error::` annotation. Before 0.28.0 an infrastructure error exited 2 even under `warn`.

The banner adds a hint when a check's error names an HTTP status it recognizes:

- **403 on `google-cloud-run` or `azure-container-apps`**: the server rejected the public `Host`. A pmcp server built with `pmcp::axum::router_with_config` and `allowed_origins: None` accepts only localhost (DNS-rebinding protection); set `allowed_origins: Some(AllowedOrigins::any())` or an explicit list naming the service URL. On Cloud Run, `[server] allow_unauthenticated = false` also answers 403 to the unauthenticated probe.
- **404** (any target but `pmcp-run`): the probed path is not the server's; set `[server] mcp_path`.

---

## deploy init

Initialize deployment configuration.

```
cargo pmcp deploy init [OPTIONS]
```

### Options

| Option | Default | Description |
|--------|---------|-------------|
| `--region <REGION>` | AWS targets: `AWS_REGION` env, else `us-east-1`. `google-cloud-run`: `us-central1` | AWS targets: the AWS region. `google-cloud-run`: the `[gcp] region` of a new `deploy.toml` (`AWS_REGION` is not consulted) |
| `--skip-credentials-check` | - | Skip credentials check |
| `--oauth <PROVIDER>` | - | OAuth provider: `cognito`, `oidc`, `none` |
| `--oauth-shared <NAME>` | - | Use shared OAuth infrastructure |
| `--cognito-user-pool-id <ID>` | - | Existing Cognito User Pool ID |
| `--cognito-pool-name <NAME>` | - | Cognito User Pool name when creating new |
| `--social-providers <LIST>` | - | Social logins, comma-separated: `github,google,apple` |
| `--name <NAME>` | package name, minus one trailing `-lambda` | Server name: `[server] name` in `.pmcp/deploy.toml`. It names the deployment (on `aws-lambda` the stack is `<NAME>-stack` and the function `<NAME>`). ASCII letters, digits and hyphens; starts with a letter; at most 64 characters. On an existing `deploy.toml` it renames the server and keeps every other setting. |

### Re-running `deploy init`

An existing `.pmcp/deploy.toml` is **kept**. Re-running `deploy init` never resets `[server] name`, `[environment]`, `[iam]`, `[secrets]`, `[metadata]`, sizing, or comments. It changes only what you ask for, each as a one-line, verified edit: `--name` renames the server, and an explicit `--target-type` that differs from the file's updates `[target] type`. On `aws-lambda` and `pmcp-run` it appends an `[aws]` section (from `--region`) when the file has none. The kept `[aws] region` wins over `--region`/`AWS_REGION`; init says so when they differ. A `deploy.toml` that does not parse stops init; fix it or move it aside.

On `aws-lambda`, OAuth flags (`--oauth cognito`, `--oauth-shared`) that would change a kept `[auth]` are refused: set `[auth]` in the file instead. Without OAuth flags, a kept Cognito `[auth]` drives the scaffold, so re-running `deploy init` on an OAuth project scaffolds the OAuth stack again.

The default name for a **new** `deploy.toml` is the Cargo package name with one trailing `-lambda` removed (`forecast-coach-lambda` deploys as `forecast-coach`); `-lambda` is a packaging convention, not a service name. Before 0.28.0 the package name was used as is, and `aws-lambda`/`azure-container-apps` init rewrote the whole file from defaults.

### Google Cloud Run (`--target-type google-cloud-run`)

`deploy init` writes four files, each only when it is missing: `.pmcp/deploy.toml`, `Dockerfile`, `.dockerignore` and `cloudbuild.yaml`. An existing file is kept byte for byte, and init says which ones it kept. To regenerate one from `.pmcp/deploy.toml` (for example `cloudbuild.yaml` after changing `[server]` or `[environment]`, which it bakes in), delete it and re-run init. Before 0.28.0, init overwrote the Dockerfile, `.dockerignore` and `cloudbuild.yaml`.

**Which binary the image runs.** The generated Dockerfile builds one binary and copies it by name:

| Layout | Build step |
|---|---|
| Root `Cargo.toml` has a `[workspace]` table | `cargo build --release -p <package> --bin <binary>` |
| Single crate | `cargo build --release --bin <binary>` |
| `[layout] kind = "multi-crate-isolated"` | unchanged: `--manifest-path <primary>/Cargo.toml --bin <binary>`, where `<binary>` is `[server] binary`, else `[server] name` |

For the first two, `<binary>` is `[server] binary` when it is set (it must be a binary of a package in the project). Otherwise init lists the project's binaries (`cargo metadata --no-deps`, no network) and picks the only one that is not a Lambda binary. A Lambda binary is `bootstrap`, or a name with the word `lambda` in it. Init records the choice as `[server] binary` in a new `deploy.toml`. If there is no such binary, or more than one, init names the candidates and stops:

```
Error: Cannot tell which binary is the MCP server; candidates: `local` (package `forecast-coach-lambda`), `serve` (package `forecast-coach-lambda`). Set `binary = "<name>"` under [server] in .pmcp/deploy.toml, then re-run `cargo pmcp deploy init --target-type google-cloud-run`.
```

The new `deploy.toml` is written before init stops, so the line has a file to go into. The binary must serve MCP over HTTP on `0.0.0.0:$PORT`. A kept Dockerfile is yours: init does not choose a binary for it.

Before 0.28.0, the workspace template built every package except those a text search over `cargo metadata` output matched for `lambda`. That search also matched dependency names (`lambda_http`) and the project's own `*-lambda` package, so cargo stopped with "no packages to compile" (issue #258). Both templates then copied whichever executable `find target/release` reached last, and `[workspace]` was detected by substring, so a commented-out `# [workspace]` counted.

**Image registry.** A new `deploy.toml` records `[gcp] repository = "pmcp"`, and `cargo pmcp deploy` pushes the image to Artifact Registry as `<region>-docker.pkg.dev/<project_id>/<repository>/<[server] name>:latest`. Before building, the deploy creates the repository in `[gcp] region` (`gcloud artifacts repositories create <repository> --repository-format=docker --location=<region>`); "already exists" counts as success, and any other failure (typically a missing `roles/artifactregistry.admin`) stops the deploy before the build, naming the command. Docker is authenticated to `<region>-docker.pkg.dev` only. Set `repository` to another id to use a different repository (lowercase letters, digits and `-`, starting with a letter, ending with a letter or digit, at most 63 characters; anything else is refused before the build and by `cargo pmcp validate deploy`). A `deploy.toml` without the key (written before 0.28.0) keeps pushing to `gcr.io/<project_id>/<[server] name>` with the same commands as before, and the deploy prints how to move: Container Registry stopped taking writes on 2025-03-18, and `gcr.io` pushes now need an Artifact Registry `gcr.io` repository. A generated `cloudbuild.yaml` uses the same image name (it does not create the repository; its header shows the command).

**Serving behind the Cloud Run ingress.** The server must listen on `0.0.0.0:$PORT` (Cloud Run sets `PORT=8080`) and accept the service's public `Host`: with `pmcp::axum::router_with_config`, set `allowed_origins: Some(AllowedOrigins::any())` or an explicit list naming the service URL. `allowed_origins: None` is localhost-only, so the DNS-rebinding guard answers 403 to every request through the ingress. `deploy init` prints this, and so does a [post-deploy check](#post-deploy-verification-and-exit-codes) that gets a 403. The post-deploy checks and the printed endpoint use `<service URL>/mcp` unless `[server] mcp_path` says otherwise; a new `deploy.toml` for a `cargo pmcp new` server (whose package depends on `server-common`; its `run_http` serves MCP at `/`) records `mcp_path = "/"`.

**Region.** A new `deploy.toml` gets `[gcp] region` from `--region`, else `us-central1`. `AWS_REGION` is not consulted. Before 0.28.0, the AWS default (`us-east-1`, or `$AWS_REGION`) was written into `[gcp]`. An existing `deploy.toml` keeps its region.

**`.dockerignore`.** The builder stage compiles from source, so the whole host `target/` is ignored (and each crate's `target/` for the multi-crate isolated layout), as are `.git/`, `**/node_modules/`, `deploy/`, `cdk.out/`, `.pmcp/` and `.env` files. Paths `cargo build` reads stay in the build context: `tests/` and `benches/` (a declared `[[test]]` or `[[bench]]` whose file is missing fails the build), `README.md` (`#![doc = include_str!("../README.md")]`) and `vendor/` (a `.cargo/config.toml` source replacement). Before 0.28.0 only some `target/release` subdirectories were ignored, and a field report's build context carried 899 MB of host binaries.

**Absolute path dependencies.** `cargo pmcp deploy --target-type google-cloud-run` refuses to build when a dependency the build loads has an absolute `path`, because that path does not exist inside the Docker build context. The check parses the manifests: `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`, the same tables under `[target.<cfg>]`, `[patch.<source>]`, `[replace]` and `[workspace.dependencies]`. It reads the root (or `[layout]` primary) manifest, the workspace members, and the crates that relative path dependencies inside the project point at. Comments are not dependencies, so a commented-out `[patch]` line no longer blocks the deploy. The error names each manifest and dependency:

```
Cannot deploy: these path dependencies are absolute, so they do not exist inside the Docker build context:
  /work/acme/crates/server/Cargo.toml: [dependencies] shared = { path = "/opt/src/shared" }
```

### Example

```bash
# AWS Lambda with OAuth
cargo pmcp deploy init --target-type aws-lambda --oauth cognito

# Without OAuth (add later)
cargo pmcp deploy init --target-type aws-lambda

# Google Cloud Run (in us-central1 unless --region says otherwise)
cargo pmcp deploy init --target-type google-cloud-run

# Rename the server of an existing deployment config (everything else is kept)
cargo pmcp deploy init --target-type aws-lambda --name acme-forecast
```

---

## deploy logs

View deployment logs.

```
cargo pmcp deploy logs [OPTIONS]
```

| Option | Default | Description |
|--------|---------|-------------|
| `--tail` | - | Follow logs in real-time |
| `--lines <N>` | `100` | Number of lines to show |

---

## deploy metrics

View deployment metrics.

```
cargo pmcp deploy metrics [OPTIONS]
```

| Option | Default | Description |
|--------|---------|-------------|
| `--period <PERIOD>` | `24h` | Time period: `1h`, `24h`, `7d`, `30d` |

---

## deploy test

Test the deployment.

```
cargo pmcp deploy test [OPTIONS]
```

| Option | Description |
|--------|-------------|
| `--verbose` | Verbose output |

---

## deploy rollback

Rollback to a previous version.

```
cargo pmcp deploy rollback [VERSION] [OPTIONS]
```

| Argument | Description |
|----------|-------------|
| `VERSION` | Version to rollback to (default: previous) |

| Option | Description |
|--------|-------------|
| `--yes` | Skip confirmation |

---

## deploy destroy

Remove the deployment.

```
cargo pmcp deploy destroy [OPTIONS]
```

| Option | Description |
|--------|-------------|
| `--yes` | Skip confirmation prompt |
| `--clean` | Remove all deployment files (CDK project, Lambda wrapper, config) |
| `--no-wait` | Don't wait for async operations (pmcp-run only) |

On `aws-lambda`, `destroy` deletes the CloudFormation stack `{[server] name}-stack` directly (`DeleteStack`, in `[aws] region`) and waits until the deletion finishes. It removes the stack whichever engine created it, native CloudFormation or `npx cdk deploy`, and needs no Node.js. A `DELETE_FAILED` stack fails the command with the stack's recent failure events.

If no stack of that name exists, `destroy` says so ("nothing to delete") — unless `deploy/outputs.json` records another stack that still exists. Then the deployment lives under another name, and `destroy` refuses instead of reporting success (so `--clean` cannot delete the local files of a running deployment), naming both stacks and the two ways to remove it: set `[server] name` to the recorded one and re-run, or `aws cloudformation delete-stack --stack-name <stack> --region <region>`.

Before 0.28.0, `destroy` ran `npx cdk destroy` in the shell's region, which reached only a stack the CDK app in `deploy/bin/app.ts` declared.

**After the stack is deleted**, `destroy` removes what outlived it (since 0.28.1):

- **The deploy artifacts.** The native engine uploads each zip to `pmcp-deploy-<account>-<region>/{[server] name}/bootstrap-<digest>.zip`. `destroy` deletes exactly those keys: direct children of the `{[server] name}/` prefix named `bootstrap-<hex>.zip` (a server named `a` never matches `ab/` or `a-b/`), and nothing else under the prefix. The bucket is shared by every server in the account and region and is never deleted.
- **The functions' log groups.** Both engines' stacks delete the function's `/aws/lambda/<function>` log group with the stack, but CloudFormation deletes it before the function, and Lambda can re-create it from the function's last log delivery. `destroy` reads which functions the stack owns just before deleting it, and afterwards deletes each one's `/aws/lambda/<function>` group if it still exists. A log group the stack's template retains (`DeletionPolicy: Retain`) is kept and reported.

Neither step can fail the destroy. When one cannot be done (no permission, the account or the stack's resources could not be read), `destroy` warns and prints the exact command, for example:

```
aws s3 rm s3://pmcp-deploy-123456789012-us-east-1/acme/ --recursive --exclude "*" --include "bootstrap-*.zip" --region us-east-1
aws logs delete-log-group --log-group-name /aws/lambda/acme --region us-east-1
```

When no stack existed ("nothing to delete"), nothing else is removed.

---

## deploy secrets

Manage secrets within the deployment context. For full multi-provider secret management (local, pmcp.run, AWS), see [`cargo pmcp secret`](secret.md).

```
cargo pmcp deploy secrets <ACTION>
```

| Action | Usage | Description |
|--------|-------|-------------|
| `set` | `secrets set <KEY> --from-env <VAR>` | Set a secret from environment variable |
| `list` | `secrets list` | List all secrets |
| `delete` | `secrets delete <KEY> [--yes]` | Delete a secret |

---

## deploy outputs

Show deployment outputs. The URL is the MCP endpoint, as the deploy verifies it (see [`[server] mcp_path`](#post-deploy-verification-and-exit-codes)); when a path was appended, the URL the target reports is shown as `service_url`. On `aws-lambda` they are read from `deploy/outputs.json` for `{[server] name}-stack` by name; if the file records only other stacks (for example after a rename, before the first deploy under the new name), the command says which ones instead of showing another stack's outputs under this name.

```
cargo pmcp deploy outputs [OPTIONS]
```

| Option | Default | Description |
|--------|---------|-------------|
| `--format <FMT>` | `text` | Output format: `text` or `json` |

---

## deploy login / logout

```
cargo pmcp deploy login [--target <NAME>]
cargo pmcp deploy logout [--target <NAME>]
```

Log in to or out of a pmcp.run target. Each target keeps its own login under `~/.pmcp/sessions/`,
so logging in to `prod` leaves the `dev` login in place. Both work from any directory.

Logins made with `cargo-pmcp` 0.31 or earlier are not used; log in once per target.

---

## deploy oauth

Manage OAuth configuration for pmcp.run servers.

```
cargo pmcp deploy oauth <ACTION>
```

### oauth enable

```
cargo pmcp deploy oauth enable --server <ID> [OPTIONS]
```

| Option | Default | Description |
|--------|---------|-------------|
| `--server <ID>` | *(required)* | Server ID to enable OAuth for |
| `--copy-from <SERVER>` | - | Copy OAuth config from an existing server (easiest SSO setup) |
| `--scopes <LIST>` | `openid,email,mcp/read` | OAuth scopes, comma-separated |
| `--dcr` | `true` | Enable Dynamic Client Registration (RFC 7591) |
| `--public-clients <LIST>` | `claude,cursor,desktop,mcp-inspector,chatgpt` | Public client patterns |
| `--shared-pool <ID>` | - | Use an existing Cognito User Pool for SSO |

### oauth disable

```
cargo pmcp deploy oauth disable --server <ID>
```

### oauth status

```
cargo pmcp deploy oauth status --server <ID>
```

---

## deploy status

Check status of an async operation.

```
cargo pmcp deploy status <OPERATION_ID>
```

## End-to-End Example

```bash
# 1. Initialize for AWS Lambda with OAuth
cargo pmcp deploy init --target-type aws-lambda --oauth cognito --region us-east-1

# 2. Deploy
cargo pmcp deploy --target-type aws-lambda

# 3. Test the deployment
cargo pmcp deploy test --verbose

# 4. View logs
cargo pmcp deploy logs --tail

# 5. View metrics
cargo pmcp deploy metrics --period 24h

# 6. Rollback if needed
cargo pmcp deploy rollback --yes

# 7. Clean up
cargo pmcp deploy destroy --clean --yes
```

## Related Commands

- [`cargo pmcp secret`](secret.md) - Manage secrets outside of deploy context
- [`cargo pmcp loadtest`](loadtest.md) - Load test after deployment
- [`cargo pmcp landing`](landing.md) - Create a landing page for the deployed server

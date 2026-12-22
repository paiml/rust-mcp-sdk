# cargo pmcp configure

Define target environments, such as dev and prod, and choose between them.

## Usage

```
cargo pmcp configure <SUBCOMMAND> [OPTIONS]
```

## Target and target type

- A **target** is one environment that you name: `dev`, `prod`, `customer-a`. Select it with
  `--target <name>`.
- A **target type** is a deployment backend: `aws-lambda`, `azure-container-apps`,
  `cloudflare-workers`, `google-cloud-run` or `pmcp-run`. Choose it with `--target-type <type>`.

A target has exactly one type. A type name cannot be used as a target name.

## Quick start: dev and prod

```bash
cargo pmcp configure add dev  --project --type pmcp-run --api-url https://dev.example.com
cargo pmcp configure add prod --project --type pmcp-run --api-url https://prod.example.com

cargo pmcp deploy login --target dev
cargo pmcp deploy login --target prod

cargo pmcp configure use dev
cargo pmcp deploy                  # dev
cargo pmcp deploy --target prod    # prod, this command only
```

Each environment keeps its own login, so switching needs no new one, and terminals can work with
different environments at the same time.

## Where targets are stored

| File | Scope | Written by |
|------|-------|------------|
| `.pmcp/targets.toml` | This project. Commit it; it holds no credentials. | `configure add --project` |
| `~/.pmcp/config.toml` | Every project without its own file. | `configure add --global` |

When a project has its own file, **only its targets can be selected** in that project. Teams that
share a machine therefore cannot pick each other's environments by accident. The project file is
looked up from the current directory (or `deploy --manifest-path`) towards the root.

`configure add` without a flag writes to the project file if there is one, otherwise to the global
file.

## Which target a command uses

1. The `PMCP_TARGET` environment variable
2. `--target <name>`
3. `.pmcp/active-target`, written by `configure use`. Keep it out of version control.
4. The only defined target of the type the command needs

When several targets fit and none is selected, the command stops and lists them. A selected target
of the wrong type is an error. With no pmcp-run target defined at all, pmcp.run commands use
`https://api.pmcp.run`.

Every command that uses a target prints which one, and where it is defined, before it starts.
`--quiet` hides this.

### Environment variables

- `AWS_PROFILE` and `AWS_REGION` win over the target's values, with a warning.
- `PMCP_API_URL`, `PMCP_RUN_API_URL`, `PMCP_RUN_GRAPHQL_URL`, `PMCP_RUN_COGNITO_DOMAIN` and
  `PMCP_RUN_COGNITO_CLIENT_ID` apply only when no target is selected. With a target selected, a
  different value is refused: the command could otherwise reach another deployment than the one
  it names.
- `PMCP_CLIENT_ID` with `PMCP_CLIENT_SECRET`, or `PMCP_ACCESS_TOKEN`, replace the stored login.
  They are used for the selected target and never stored.

## Subcommands

### configure add

```
cargo pmcp configure add <NAME> --type <TYPE> [OPTIONS]
```

| Option | Description |
|--------|-------------|
| `--type <TYPE>` | Target type |
| `--project` | Write to this project's `.pmcp/targets.toml` |
| `--global` | Write to `~/.pmcp/config.toml` |
| `--api-url <URL>` | pmcp-run: base URL (default `https://api.pmcp.run`) |
| `--aws-profile <NAME>` | AWS profile |
| `--region <REGION>` | Cloud region |

Values that you leave out are asked for when the terminal is interactive.

### configure use

```
cargo pmcp configure use <NAME>
```

Makes the target active in this workspace, and says so when it still needs a login.

### configure list

```
cargo pmcp configure list [--format text|json]
```

Shows the targets that can be selected here, the file they come from, the active one, and whether
each pmcp-run target has a login.

### configure show

```
cargo pmcp configure show [NAME] [--raw]
```

Shows one target, by default the active one, with the source of every value.

## Related Commands

- [`cargo pmcp deploy login`](deploy.md#deploy-login--logout) - Log in to a pmcp.run target
- [`cargo pmcp secret`](secret.md) - Manage secrets of the selected target

# CLAUDE.md

## Overview

**ship** is a CLI tool for managing project-aware git worktrees, databases, and an HTTPS reverse proxy. Written in Rust (clap, serde, dialoguer, ureq). Compiles to a small static binary (~2.3 MB release).

## Commands

```bash
cargo run -- <args>          # Dev run (version reports "dev"; update checks disabled)
cargo build --release        # Release binary at target/release/ship
cargo check                  # Typecheck
cargo clippy                 # Lint — must stay warning-free
```

After build, copy `target/release/ship` to `~/.local/bin/ship`.

## Architecture

```
src/
├── main.rs              # clap CLI definition, custom help text, dispatch, post-run update hooks
├── version.rs           # VERSION: "dev" in debug builds, git short SHA in release (via build.rs)
├── errors.rs            # thiserror Error enum — one variant per failure mode, user-facing Display
├── fmt.rs               # Shared ANSI formatting (bold, dim, green, red, blue, yellow)
├── prompt.rs            # Prompt entry points: dialoguer for input/confirm, ui::Picker for lists
├── ui/                  # Terminal widgets
│   ├── table.rs         # Rows of cells + ANSI-aware column widths (pure)
│   ├── picker.rs        # Single/multi list picker; cells can stream in from a background lookup
│   ├── live.rs          # Static table whose pending cells spin until a lookup fills them
│   └── tree.rs          # Live tree: headings with rows that spin, finish, and land in place
├── schema.rs            # serde models: ShipConfig, ProjectConfig, Workspace, UpdateCache
├── util.rs              # resolve_path (Node path.resolve semantics), cwd_string, plural
├── domain/              # Pure logic — no IO, no subprocesses
│   ├── caddyfile.rs     # Route codec
│   ├── orphans.rs       # Databases and routes matching a project pattern that no workspace claims
│   ├── detect.rs        # What init may conclude from a repo: package manager, commands, env kinds, database
│   ├── editor_launch.rs # Whether `create` opens the editor: flag, then terminal, then stored preference
│   ├── env_patch.rs     # .env line rewriting (database_url/proxy_url/dev_url/port/workspace_value)
│   ├── ports.rs         # Port pool, named-port assignment, <NAME>_PORT, {port:<name>} substitution
│   ├── removal.rs       # Removed vs AlreadyGone — a teardown step's two successes
│   ├── remote_branch.rs # Safe default vs explicit remote-branch deletion policy
│   ├── session_slug.rs  # Agent session dir name ↔ path (a `-` is a literal or a `/`)
│   ├── workspace_id.rs      # WorkspaceId: adjective-noun words drawn once, never derived from the branch
│   ├── workspace_locate.rs  # branch-or-id query → workspace (the cwd one comes from workspace_file::current)
│   ├── name_pattern.rs      # DomainPattern / DbNamePattern / DirPattern: parsed, validated, resolve + matcher
│   └── workspace_name.rs    # Resource names from the id, worktreeRoot dir from the branch
├── services/            # IO layer — plain module functions
│   ├── shell.rs         # Subprocess exec (captured, interactive, sh -c in dir)
│   ├── runner.rs        # ExecutionRuntime dispatch: local passthrough vs docker exec
│   ├── git.rs           # Worktree/branch ops over shell; main checkout and HEAD branch of a dir
│   ├── github.rs        # PR lookup via gh CLI (parallel) + shared PR label
│   ├── database.rs      # Postgres CLI ops (createdb/dropdb/psql/pg_dump) over runner
│   ├── detect.rs        # Reads a repo for init: .env files, lockfiles, package.json, ignored state, docker ports
│   ├── config.rs        # ~/.config/ship/ config load, atomic writes, the cross-process Lock
│   ├── copy.rs          # Copies gitignored local state into a new worktree
│   ├── ports.rs         # Ports in use (routes + every project and workspace), next free, checks
│   ├── proxy.rs         # Caddy reverse proxy via docker
│   ├── editor.rs        # Detect & open editors ($VISUAL/$EDITOR → GUI apps → terminal)
│   ├── env.rs           # .env file copying/patching (delegates rewriting to domain)
│   ├── agent.rs         # Agent session stores: list, remove for a path, find orphans
│   ├── sync.rs          # Fetch + ff-pull base checkout, install/generate/migrate on HEAD move
│   ├── updater.rs       # GitHub-release self-update + background version-check cache
│   ├── workspace.rs     # Orchestrator: worktree / provision / teardown / reset state machines
│   └── workspace_file.rs # .ship/workspace.json per worktree; scan via `git worktree list`; refuses a leftover workspaces.json
└── commands/            # One module per subcommand; owns rendering + error printing
    ├── create.rs        # `create`: worktree + provision; owns the provision render path shared with `provision` and `up`
    ├── provision.rs     # `provision [path]`: the one entry point every worktree-making tool calls
    └── teardown.rs      # Not a subcommand: shared teardown checklist for `down` and `gc`
rex/                     # rex palette actions (ship.lua) + the new-session script; calls ship by full path
skills/ship/SKILL.md     # Agent skill, installed with `npx skills add timzolleis/ship -g` — keep it in step with the CLI
```

## Key Conventions

- **Layering**: commands → services → domain. Domain modules are pure (no IO); services do IO through `shell`/`runner`; commands only render and prompt. Don't shell out from commands directly. `ui/` is presentation only — it never learns what a workspace or a PR is; callers map their own values into `Update`s.
- **Errors**: one `Error` variant per failure mode in `src/errors.rs`, with the user-facing message in `#[error(...)]`. Commands catch at their boundary and print (`commands::finish` for the shared `Error:` format, or command-specific formats) — they don't propagate to `main`.
- **Exit codes**: every command's `run` returns `ExitCode`, and any failure is `FAILURE` — agents read the status, not the text. A failure path never prints `✗` and returns `Ok`; it returns an `Error`. `down`/`gc` return `Result<ExitCode>` (`commands::finish_with`) because a summary can be printed and still mean part of it failed. A human cancelling a picker or confirm is a success.
- **Nonzero exits**: `shell::exec` (captured) and `exec_in_dir_checked` fail on nonzero exit; provisioning, reset and sync run install/migrate through `exec_in_dir_checked`, so a failed migration stops them. `exec_interactive`/`exec_in_dir` (inherited stdio) deliberately do NOT — only spawn failures error. A failing dev server must not fail `ship up`.
- **Formatting**: import from `src/fmt.rs`. Never define local ANSI helpers. Color is dropped automatically when stdout isn't a TTY or `NO_COLOR` is set.
- **Aligned columns**: build `ui::Row`s and let `ui::Table` measure them. It ignores ANSI codes, so cells may arrive pre-colored. Hand-rolled `{:<22}` padding breaks on long values — that's what it replaced. Every listing and picker titles its columns the way `ship ls` does: a dimmed uppercase header row, no `───` rules. `Picker::header` lines titles up past the pointer and checkbox; a static table measures its header with `Table::widen`.
- **Workspace order**: every listing sorts with `Workspace::listing_order` (project, then branch). The scan returns `git worktree list` order; only what is shown gets sorted.
- **A workspace is a worktree with a file**: `.ship/workspace.json` (`WorkspaceFile`: id, ports, names) is the only workspace state; `Workspace` adds project, branch and path from `git worktree list` at read time. There is no registry to fall out of step: a worktree deleted outside ship vanishes from `workspace_file::scan`, and its database and route become orphans for `gc --orphans`. Never cache the scan — it is ~25 ms for every project. The workspace you are in needs no scan: `workspace_file::current` reads the file at the checkout's root.
- **Names come from the id, never the branch**: `resource_names` derives the db name and domain from `WorkspaceId`, drawn once in `provision`. T3 Code renames the branch after the first message; nothing moves. Only `ship create`'s worktree dir uses the branch. Patterns are typed (`name_pattern::Pattern<K>`): parsed once when the config loads, each kind allows only its placeholders and literal characters and requires the one that keeps workspaces apart (`{id}`, `{id_safe}`, `{branch_slug}`). `Pattern::check(alias)` resolves `{project}` with `WorkspaceId::longest()` and validates the whole name (lowercase DNS labels; an unquoted Postgres identifier ≤ 63 bytes, since Postgres truncates silently). `matcher` turns `{id}` into the exact drawn word pairs (`WorkspaceId::regex`), so only names ship drew match. Never keep a pattern as a `String`.
- **One provisioner**: `services::workspace::provision` takes a worktree path, nothing else about how it was made. `create`, `provision` and `up` all call it; `create` is `ensure_worktree` + `provision`. It probes before it creates, so any caller can run it again.
- **Slow list data**: give the row a `.pending()` cell and feed `Picker::stream` a `Receiver`. The list draws at once, a spinner holds the column, and each result swaps in. `services::github::look_up_stream` is the reference producer.
- **Live listings**: `ui::Live` draws a table once and swaps late cells in as they land, in any order (`ship ls` + `github::look_up_stream`). Use `ui::Tree` instead when the rows are work with outcomes. `Live` never truncates piped output — a pipe has no width, and cutting there drops data.
- **Tearing workspaces down**: always `commands::teardown::run_all` — it draws the tree and tears every job down in parallel. The workspace file goes with the worktree. `domain::remote_branch::decide` owns remote-branch safety for both `down` and `gc`: by default only a known closed or merged PR permits deletion; no PR, lookup failure, and open PRs keep the branch with a visible reason. `--remote` explicitly overrides that protection without changing `gc` workspace selection. It returns the workspaces whose teardown warned as `Unfinished`, which knows whether the worktree survived (retry with the same command) or went (leftovers are orphans: `ship gc --orphans`), and the caller reports `next_step`.
- **Already gone is a success**: teardown must be safe to retry, so `git`'s and `proxy`'s removal calls return `domain::removal::Removal` and a missing target lands as `Status::SkippedExisting`. Treating absence as a failure makes every retry fail on the same missing target — the workspace never clears. `database::drop_db` uses `dropdb --force`, so a dev server left connected doesn't strand a database. `delete_remote_branch` pushes first and only runs `ls-remote` when the push fails, so the common path pays one round trip.
- **`ship gc` has three exclusive modes**: default sweeps workspaces (blocking PR lookup, then a picker with merged rows pre-checked), `--orphans` sweeps databases and routes no workspace claims (all pre-checked: patterns match only drawn ids), `--sessions` sweeps orphaned agent transcripts. The orphan sweep pings every project's server, which is why it is not part of the default run.
- **Live step lists**: pair `ui::Tree` with a `*_stream` service that runs the work on threads and sends one event per finished step (`workspace::teardown_all_stream`). A section's `Pace` decides which rows may spin: `Sequential` spins the first unfinished row, `Concurrent` spins every unfinished one. `Mark::running` swaps a row's text without stopping its spinner. Only steps whose output is captured may animate — `sync`'s install/migrate commands inherit stdio and would trample the table, which is why provisioning still buffers.
- **Parallel teardown's shared writers**: steps run on one thread per workspace, so anything with a read-modify-write needs an owner. The Caddyfile has a mutex in `proxy` (two threads would otherwise read the same text and the last writer would strand a route); `git` takes one lock per repo (two ref updates in one repo race for `packed-refs.lock`).
- **Cross-process locks**: `config::Lock` is an `flock` on `<dir>/.lock`, not reentrant. `~/.config/ship/.lock` covers `config.json` writes and handing out ids and ports (`workspace::allocate`). `<worktree>/.ship/.lock` serialises provisions of one worktree.
- **Env rewriting**: `workspace_value` sets a var to its `value` in every workspace; `init` never proposes it (no evidence can), it is written by hand. `env.files` maps each .env path to its own vars, because one name needs different handling per package (shared postgres `DATABASE_URL` gets rewritten, a worktree-relative sqlite one is `plain`). `ship config show` reports the stored handling with on-disk line numbers.
- **Agent sessions**: every harness stores transcripts in one dir per project path, flattening `/` to `-` — `services::agent::STORES` lists the roots. The flattening is lossy, so a name only proves which path it means when that path exists: `session_slug::resolve` tries each `-` both ways and prunes against the filesystem. `gc --sessions` only considers names under a project's worktree prefix and only deletes ones no live path claims. Teardown skips the step when `deleteAgentSessions` is false.
- **Workspace state has three sources**: tracked files come from the git checkout, postgres from `database::clone_db`, and file-backed state (sqlite, certs, fixtures) from `copy::copy_paths` over the project's `copy` list. `init` proposes copy paths only when git ignores them — tracked files already arrive with the checkout.
- **Optional database**: `ProjectConfig.database` and `WorkspaceFile.db_name` are `Option`. Without a database, `create`, teardown and `sync` skip their database steps; `reset`, `db exec` and `open db` fail with `Error::NoDatabase`. The local runtime runs the Postgres CLI against the default server, so it only reaches `localhost:5432`.
- **`--json`**: `ls`, `projects` and `config show` print through `commands::print_json` — JSON on stdout and nothing else.
- **Prompts**: through `src/prompt.rs` only (it strips trailing `:` — dialoguer adds its own). A single choice is `prompt::pick(msg, header, rows, hint)`, which returns the picked row's value. Reach for `ui::Picker` directly only for checkboxes, streaming cells, or the picked row's cells.
- **Unattended mode**: `ui::interactive()` (stdin and stderr are terminals) is the one switch. Without a terminal every prompt answers itself: `input` takes its default, `confirm` takes `Unattended::Answer(bool)` or fails with `Unattended::Require(hint)`, pickers fail. A failure is `Error::NeedsInput` naming the flag or argument that answers the prompt. A prompt with no safe answer gets a `Require` — never a guess.
- **Never guess**: `init` writes a field only from evidence (`domain::detect`); with none it stays empty and lands in the `Left empty` report with the reason. No hardcoded fallbacks for project facts (commands, database, ports) — a failed lookup is an error, not a default.
- **Finding the project of a directory**: `workspace_file::checkout_of` matches `git::main_checkout_path` against registered paths, canonicalised on both sides (`/tmp` is `/private/tmp` on macOS). It tells the main checkout from a worktree.
- **Editor opening**: always `editor::open()`, never exec an editor directly. `create` asks `domain::editor_launch::decide`: `--editor`/`--no-editor` win; without a terminal it never opens, even with `autoOpenEditor: true` — agents make throwaway workspaces.
- **Config JSON**: camelCase keys, 2-space pretty print, trailing newline. `IndexMap` preserves key order. Every config struct derives `Deserialize` directly; there are no legacy reprs. An older shape fails to load with `ConfigOutdated`, which links MIGRATING.md — when the shape changes again, add a section there instead of a decode shim.
- **Versioning**: `build.rs` embeds the git short SHA (or `$SHIP_VERSION` when set — CI uses this to pin the binary version to the release tag). Debug builds report `dev`, which disables update checks and self-update.
- **Ports come from one pool**: routed ports and named ports (`ProjectConfig.ports`, `WorkspaceFile.ports`) are allocated by `services::ports` from everything in use — Caddy routes, every project's root ports, every workspace's ports. Never allocate from the Caddyfile alone: a named port isn't routed, so a route allocator that skips it hands out a workspace's `api` port. `ports::allocate` also skips ports something listens on — an orphaned dev server keeps its port. `provision` assigns named ports and backfills names added later. `ports::check` runs before anything mutates.
- **Clippy after every change**: `cargo clippy` must stay warning-free.

## Error Variants (src/errors.rs)

`InvalidPortName`, `UnknownPort`, `InvalidPortValue`, `ProjectNotFound`, `ParseConfig`, `ConfigOutdated`, `EncodeConfig`, `CreateDirectory`, `ReadFile`, `WriteFile`, `ShellExec`, `Database`, `DatabaseUnreachable`, `RouteExists`, `ProxyReload`, `CertNotFound`, `UpdateCheck`, `UpdateDownload`, `UpdateInstall`, `UnsupportedPlatform`, `WorkspaceNotFound`, `NoActiveWorkspaces`, `NoProjects`, `NotInWorkspace`, `NotInProject`, `NotInProjectCheckout`, `ProvisionMainCheckout`, `NoFreeWorkspaceId`, `UnknownTarget`, `NeedsInput`, `NoDatabase`, `Prompt`.

## Config Storage

All state lives in `~/.config/ship/`:

| File | Contents |
|------|----------|
| `config.json` | Projects, editor pref, autoOpenEditor, deleteAgentSessions |
| `update-cache.json` | Last release check (refreshed by hidden `__refresh-update-cache` worker) |
| `Caddyfile` | Caddy reverse proxy routes |
| `caddy-data/` | Caddy TLS certificates |
| `caddy-config/` | Caddy runtime config |

## Release Pipeline

`.github/workflows/release.yml`: every push to `main` builds `ship-darwin-arm64` + `ship-darwin-x64` on a macOS runner (arm64 natively, x64 via `x86_64-apple-darwin` target), ad-hoc codesigns them, and publishes a GitHub release tagged with the git short SHA. `ship update` matches its embedded version against the latest release tag and swaps the binary in place, so tag, `SHIP_VERSION`, and asset names must stay in lockstep.

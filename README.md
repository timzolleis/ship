# ship

One command per worktree. `ship provision` gives a git worktree its own Postgres
database cloned from your dev data, patched `.env` files, its own ports and an HTTPS
URL — whoever made the worktree: `ship create`, an agent app like T3 Code, a terminal
multiplexer, or plain `git worktree add`. `ship down` takes it all away again.

Written in Rust. Single ~2 MB static binary, no runtime.

## What it does

| Capability | How |
|---|---|
| **One provisioner** | `ship provision` sets up any worktree of a registered project, so every tool that makes worktrees goes through one command. `ship create ep tim/ep-241` is `git worktree add` plus `ship provision`. |
| **Names that never move** | Each workspace gets a random id like `swift-otter`. Its database, URL and ports come from the id, not the branch, so renaming the branch (T3 Code does, after the first message) moves nothing. Detached-HEAD worktrees work too. |
| **State lives in the worktree** | `.ship/workspace.json` holds the id, ports and names. There is no registry: `ship ls` reads `git worktree list`, so a worktree deleted behind ship's back simply stops being listed. |
| **Cloned databases** | Each workspace gets `ep_swift_otter`, a template copy of your source database (`pg_dump \| psql` when the source is in use). Reset it any time. |
| **Patched `.env` files** | Database names, proxy origins and callback URLs are rewritten per workspace; everything else is copied verbatim. Handling is configured per file and per variable. |
| **Local state carried over** | Gitignored files a checkout can't bring (sqlite databases, certs, fixtures) are copied into the new worktree. |
| **HTTPS for every workspace** | A Caddy container serves `https://swift-otter.ep.localhost` and proxies to the port ship allocated. Trust the CA once, no browser warnings after. |
| **Custom command sequences** | Per project: an ordered `install` scope, a `db` scope (migrate, seed) and a `dev` scope. `PORT` is set and `{port}` is substituted. Blank line ends a scope during `ship init`. |
| **Named ports** | A project that runs more than one server (web + API) declares extra ports, e.g. `api`. Each workspace gets its own `api` port next to the routed one, as `API_PORT` and `{port:api}`, so two workspaces never fight over `:3000`. |
| **Idempotent, resumable provision** | Every resource is probed first. A run that died halfway picks up where it stopped, and a finished one changes nothing. Concurrent runs queue on a lock, so two worktrees never get the same id or port. |
| **Fresh base** | A new worktree branches from the just-fetched `origin/main` (or `origin/<base>`); the main checkout is left alone. |
| **PR-aware listing and cleanup** | `ship ls` streams PR status from `gh` into the table. `ship gc` preselects workspaces whose PR is merged and tears them down, remote branch included. |
| **Orphan sweeps** | `gc --orphans` removes databases and routes no workspace claims — what a worktree deleted outside ship left behind. `gc --sessions` deletes Claude Code and Pi transcripts whose worktree is gone. |
| **Agent transcript cleanup** | Teardown removes the worktree's coding-agent session directories so transcripts don't pile up for dead branches. Toggle with `ship config sessions off`. |
| **Editor integration** | Detects `$VISUAL`/`$EDITOR`, then Zed, Cursor, VS Code, Sublime, then nvim/vim/vi. Remembers what worked. |
| **Self-updating** | `ship update` swaps the binary for the latest GitHub release. A background check runs at most hourly and prints a one-line notice when you're behind. |
| **Agent-ready** | Without a terminal every prompt takes its safe default or exits 1 naming the flag to pass; every failure exits nonzero. `ship create` opens the editor only with a terminal (`--editor` / `--no-editor` override). `ls`, `projects` and `config show` take `--json`. `npx skills add timzolleis/ship -g` installs an agent skill for any agent. Color drops when stdout isn't a TTY or `NO_COLOR` is set. |
| **Never guesses** | `ship init` fills a field only from evidence in the repo and lists what it left empty, with the reason. Projects without Postgres work: every database step skips. |

## Install

Prebuilt macOS binaries (`ship-darwin-arm64`, `ship-darwin-x64`) are attached to
every [GitHub release](https://github.com/timzolleis/ship/releases/latest):

```bash
curl -fsSL -o ~/.local/bin/ship \
  https://github.com/timzolleis/ship/releases/latest/download/ship-darwin-arm64
chmod +x ~/.local/bin/ship
```

Or build from source:

```bash
git clone https://github.com/timzolleis/ship && cd ship
cargo build --release
cp target/release/ship ~/.local/bin/ship
```

Afterwards `ship update` keeps a release build current. Source builds report
version `dev` and never self-update.

### Prerequisites

- **Docker**, for the Caddy proxy and (by default) the Postgres container ship runs `createdb`/`pg_dump`/`psql` in
- **git** 2.5+ (worktrees)
- **gh** (GitHub CLI), optional, for PR status in `ls`, `down` and `gc`
- macOS for `proxy trust`, `open url` and `update`; everything else is plain POSIX

## Quick start

```bash
# 1. Register a project (run inside the repo; confirm what it detected)
cd ~/IdeaProjects/elternportal
ship init

# 2. Start the proxy and trust its CA — once per machine
ship proxy start
ship proxy trust

# 3. Create a workspace for a branch
ship create ep tim/ep-241

# 4. Work in it
cd ../elternportal-tim-ep-241
ship up --open              # dev server + https://swift-otter.ep.localhost

# Or: any worktree another tool made
cd ~/.t3/worktrees/elternportal/t3-1234 && ship provision

# 5. Tear it down when the PR is merged
ship gc                     # or: ship down ep tim/ep-241
```

## Command reference

```
Project setup
  ship init                             Register the current directory (detects, then asks)
  ship init --alias ep --dev-cmd ...    Override what it detects
  ship projects [--json]                List registered projects
  ship config show [alias] [--all] [--json]  Show env handling and copy paths with file line numbers
  ship config sessions [on|off]         Delete agent transcripts on teardown (default on)
  ship config worktree-root [path|--clear]   Put new worktrees from `ship create` at <root>/<repo>/<branch_slug>

Workspace lifecycle
  ship create [project] [branch]        Create or resume a workspace
  ship create ep feat --base develop    Branch off a specific base
  ship create ep feat --no-editor       Don't open the editor (--editor forces it)
  ship create ep feat --bare            Worktree + copied files + .env (database URL empty) + install; no database, port or route
  ship provision [path] [--bare]        Provision a worktree (default: the one you are in); safe to repeat
  ship down [project] [branch|id]       Tear down (cwd workspace, or a picker)
  ship down --force                     Skip confirmation and dirty-worktree checks
  ship ls [project] [--no-pr] [--json]  List workspaces (PR status streams in)

Day to day
  ship up [--open]                      Start dev server + proxy (workspace or project root)
  ship open [branch] [editor|url|db]    Open editor, browser, or psql
  ship reset                            Drop the workspace DB, re-clone, re-run db commands
  ship db exec "<sql>"                  Run SQL against the workspace database
  ship sync <project>                   Fetch, fast-forward main, install, migrate source DB

Cleanup
  ship gc [--force] [--dry-run] [--sync]     Tear down workspaces whose PR is merged
  ship gc --orphans   [--force] [--dry-run]  Remove databases and routes no workspace claims
  ship gc --sessions  [--force] [--dry-run]  Delete agent transcripts with no worktree left

Proxy
  ship proxy start | stop | status      Caddy container lifecycle
  ship proxy ls                         List routes
  ship proxy add <domain> <port>        Add a route by hand
  ship proxy rm <domain>                Remove a route
  ship proxy trust                      Trust the Caddy CA in the macOS keychain
  ship proxy edit                       Open the Caddyfile in $EDITOR, reload on exit
  ship proxy next-port                  Print the next free port

  ship update                           Install the latest release

Agents
  npx skills add timzolleis/ship -g     Install the agent skill (Pi, Claude Code, Codex, ...)
  npx skills update                     Refresh it
```

## Commands in detail

### `ship init`

Run inside the repository. Registers it under an alias and walks through what it
detected. It never guesses: a field is filled only from evidence in the repo, and
anything it couldn't tell is left empty and listed at the end with the reason.

1. **Alias and path.** Defaults to the first three letters of the directory name.
2. **`.env` detection.** Every `.env` and `.env.*` (not `.example`, `.sample`, `.template`)
   outside `node_modules`, `dist`, `.next` and friends is scanned. Variables are proposed
   with a handling based on their name and value:

   | Variable | Value | Proposed handling |
   |---|---|---|
   | `DATABASE_URL`, `*_DATABASE_URL` | a Postgres URL | `database_url` — swap the trailing `/name` |
   | `*_URL` | contains `.localhost` | `proxy_url` — swap the origin for the workspace domain |
   | `*_CALLBACK_URL` | starts with `http://localhost` | `dev_url` — replace with `http://localhost:{port}<path>` |

   Confirm the table with enter, or pick individual rows to change. `plain` copies a
   value untouched, which is what a worktree-relative sqlite `DATABASE_URL` needs.
   Handling is stored per file, so the same variable name can be rewritten in one
   package and left alone in another. Choices you made before survive a re-run. A
   gitignored env file with nothing to rewrite is still listed, so it gets copied.
3. **Local state.** Gitignored `.db`, `.sqlite`, `.pem`, `.key`, `.crt` files are proposed
   for the project's `copy` list, as their containing directory when that is itself
   ignored (so a sqlite file travels with its `-wal`/`-shm` siblings). Sizes are shown
   before you tick them.
4. **Database.** User, host, port and source database come from the Postgres
   `DATABASE_URL`s, which must agree. The Docker container is the one publishing that
   port (running or stopped); with none, the `local` runtime, which only reaches
   `localhost:5432`. No Postgres URL, disagreeing URLs, or an unanswering Docker — no
   database, and every database step skips.
5. **Command scopes.** Three ordered lists, each ending on a blank line. Seeded from the
   repo root: the package manager from `packageManager` or the one lockfile,
   `prisma/schema.prisma` or `drizzle.config.*` for migrations, the `dev` script.
   - `install` runs after the worktree exists (`pnpm install`, ...)
   - `db` runs after the database is cloned and on `ship reset` (`pnpm exec prisma migrate deploy`, seeds, ...)
   - `dev` runs on `ship up`; the last entry is the long-running server. `PORT` is set and `{port}` is replaced
6. **Named ports.** Only from `--port`: there is nothing in a repo to detect them from.
   `--port api=3000` keeps the main checkout on `:3000`; a bare `--port api` takes a free
   port. Stored ones survive a re-run.
7. **Root route.** `https://<alias>.localhost` is registered for the main checkout, so
   `ship up` from the project root works too.

Re-running `ship init` on a known alias updates it. Every prompt defaults to the
stored value. Without a terminal it takes what it detected (or stored); flags win over
both:

```bash
ship init --alias ep --path . \
  --db-container postgres --db-user dashboard --db-source dashboard \
  --install-cmd "pnpm install" --install-cmd "pnpm db generate" \
  --db-cmd "pnpm db migrate:deploy" \
  --dev-cmd "pnpm web dev -p {port}" \
  --port api=3000
```

`ship config show` prints the resulting env handling and copy list together with the
line numbers in `config.json`, for when you'd rather edit the file directly.

### `ship create`

```bash
ship create ep tim/ep-241            # explicit
ship create                          # pick the project, type the branch
ship create ep tim/ep-241 --base develop
ship create ep tim/ep-241 --no-editor
ship create ep tim/ep-241 --bare     # cheap: worktree and install only
```

`--bare` makes a tier-0 workspace for an agent that only reads and edits code: the
worktree, the `copy` paths, the `.env` files copied as they are except `database_url`
vars, which are emptied (`DATABASE_URL=`) so migrations and tests can't reach the source
database, and the `install` scope. `pnpm install` commands run with
`--offline --frozen-lockfile` first and fall back to the command as written (about 5 s
with a warm store). Its workspace file has an id and `bare: true`, so `ls`, `down` and
`gc` see it; `ls` shows `bare` in the PORT column. `ship provision` without `--bare`
upgrades it, keeping its id: database, port, route, patched `.env`. `ship up` does the
same before it starts the server.

**Worktree root.** `ship config worktree-root ~/worktrees` sends every new
worktree to `<root>/<repo>/<branch_slug>` (`<repo>` is the main checkout's directory
name) instead of the project's `dirPattern`. `--clear` undoes it. A branch already
checked out elsewhere is provisioned where it is.

What happens, in order: steps 1–2 make the worktree, the rest is `ship provision`.

1. **Fetch base.** `git fetch`, then pick the start ref: the main checkout's upstream
   (`origin/main`), or `origin/<base>` with `--base`. The main checkout is not pulled,
   installed or migrated; that is `ship sync`. A failed fetch is a warning.
2. **Worktree** at the configured `dirPattern`: an existing branch, or a new one from
   the start ref, created with `--no-track` so `git push` never targets main. A branch
   already checked out in another worktree (one another tool made, say) is used where it is.
3. **Provision** it, below. Then the **editor** opens. The first time, ship asks whether
   to always do this (`autoOpenEditor`). Without a terminal it never opens, whatever
   the preference, so agents don't get an editor window per workspace. `--editor` /
   `--no-editor` override both.

### `ship provision`

```bash
ship provision                   # the worktree you are in
ship provision ~/.t3/worktrees/ep/t3-1234
ship provision --bare
```

Gives a worktree everything a workspace has. Whoever made the worktree calls it — an
agent app's worktree hook, a multiplexer action, you after `git worktree add` — so
there is one place that sets workspaces up and one place to look when it goes wrong.
The project comes from git (the main checkout behind `git rev-parse
--git-common-dir`). It never fetches and never opens an editor. It fails in a checkout
of a project ship doesn't know (run `ship init` in the main checkout first) and in the
main checkout itself. A detached HEAD is fine.

1. **Probe.** The workspace file, database and proxy route are each checked. If all
   exist, ship prints the URL and stops. If some exist, it resumes and skips those
   steps. If the database server is unreachable, it stops before touching anything.
2. **Workspace file.** A new workspace draws its id (`swift-otter`, from a word list
   in the binary), its port and named ports, and derives its database name and domain
   from the id. The draw skips any id a live workspace or an orphaned route or database
   answers to, and any port something already listens on. It is written to
   `.ship/workspace.json` before anything else, so a crash later is visible to
   `ship ls` and retryable. `.ship/` holds a `.gitignore` of `*`, so `git status` stays
   clean.
3. **Copy** the project's `copy` paths into the worktree. A missing source is a warning.
4. **Env.** Each configured `.env` is copied and its variables rewritten. The changes
   are printed as a before/after diff.
5. **Database** and **install** run side by side. The database is a
   `CREATE DATABASE ... TEMPLATE` copy of the source; while anything is connected to the
   source, Postgres refuses that, and ship falls back to `createdb` + `pg_dump | psql`.
6. **db** scope runs inside the worktree, migrating the clone.
7. **Proxy route** is added to the Caddyfile and Caddy is reloaded.

**Concurrency.** Two runs on one worktree (a setup hook and a `ship up` starting
together) queue on `.ship/.lock`; the second finds the work done. Handing out ids and
ports runs under `~/.config/ship/.lock`, so parallel provisions never collide.

**Hooking up a tool.** Any tool that makes worktrees runs `ship provision <path>`
once the worktree exists:

- **T3 Code**: a project script with `runOnWorktreeCreate: true` and `async: false`
  (so the agent waits for it), command `ship provision "$T3CODE_WORKTREE_PATH"`. T3
  renames the branch after the first message; the workspace's names don't move.
  When T3 deletes a settled thread's worktree, `ship gc --orphans` sweeps what it left.
- **rex**: [`rex/`](rex/) has two palette actions. *Ship: New Workspace…* opens a
  session whose first terminal runs `ship create`, then opens `ship up` and a shell
  beside the agent. *Ship: Open Workspace…* opens or switches to a workspace's session.
  Copy both files to `~/.config/rex/` and add `require("ship")` to `init.lua`.
- **By hand**: `git worktree add ../x && ship provision ../x`.

### `ship down` and `ship gc`

Both run the same checklist per workspace, live: proxy route, database, worktree,
local branch, remote branch, agent sessions. A step that fails is shown as a warning.
Until the worktree is gone the workspace stays listed, so the next run retries it;
whatever is left after the worktree went is an orphan for `ship gc --orphans`. Steps
skip what is already gone, and a database still in use (a dev server left running) is
dropped with `dropdb --force`.

The local branch is deleted only when that loses nothing: every commit on it is also on
another branch, a tag, or a remote, or its PR is closed or merged (a squash merge leaves
the original commits on the branch alone). Otherwise it is kept and the checklist says
why: `kept — 2 unpushed commits`.

- **`ship down`** inside a worktree tears down that one. Outside, with no arguments, it
  opens a multi-select picker over every workspace with PR status filling in as `gh`
  answers. `ship down <project> <branch-or-id>` names one; the id works for a
  detached HEAD.
- **`ship gc`** looks up every workspace's PR first, then opens the picker with merged
  ones pre-checked. It forces the worktree removal and deletes the remote branch.
  `--force` skips the picker and takes exactly the merged set. `--sync` fast-forwards
  and migrates the affected projects afterwards.
- **`ship gc --orphans`** lists every route matching a project's `proxyDomainPattern`
  and every database on its server matching `database.namePattern` that no workspace
  claims, with ports and sizes. These are what a worktree deleted outside ship (T3 Code
  removes settled threads' worktrees itself) leaves behind. `{id}` matches only a word
  pair ship draws (`swift-otter`), so a hand-added route like `console.znb.localhost`
  never shows up. An unreachable server is skipped, not treated as empty.
- **`ship gc --sessions`** finds coding-agent transcript directories whose flattened
  path falls under a project's worktree prefix but no longer exists on disk. Only paths
  ship could have created are considered.

All three modes accept `--dry-run`.

### `ship up`

Run inside a worktree or the project root. In a worktree it runs `ship provision`
first — a no-op when it is already provisioned. Starts the proxy container if it isn't
running, ensures the route, prints the URL, then runs the `dev` scope in order. All
but the last command run to completion; the last one is the server and blocks. Every
command gets `PORT` set to the workspace port, and one `<NAME>_PORT` per named port
(`api` → `API_PORT`, `admin-api` → `ADMIN_API_PORT`); `{port}` and `{port:<name>}` are
substituted, and an unknown name fails before anything runs. A port the project named
after the workspace was provisioned is allocated here and saved.
`--open` opens the browser two seconds in. A dev server that exits nonzero does not
fail `ship up`.

### `ship open`

```bash
ship open                      # current workspace in the editor
ship open 241                  # branch or id: exact, then */241, then substring
ship open tim/ep-241 url       # that workspace's HTTPS URL
ship open db                   # psql into the current workspace's database
```

Outside a workspace with no branch given, a picker appears.

### `ship reset`, `ship db exec`, `ship sync`

- **`ship reset`** drops the workspace database, clones it again from the source, and
  re-runs the `db` scope. Run inside a workspace.
- **`ship db exec "<sql>"`** runs SQL against the current workspace's database without
  knowing its container, user or name. `"\dt"` works too.
- **`ship sync <project>`** is the base-sync step on its own: fetch, fast-forward main,
  install and migrate the source database when HEAD moved. `ship gc --sync` calls it
  for you; `ship create` does not.

### `ship ls`, `ship projects`

- **`ship ls [project]`** prints project, branch (the id in parentheses for a detached
  HEAD), port and PR. It reads every project's `git worktree list` and each worktree's
  `.ship/workspace.json`. The table draws at once and each PR cell swaps in as `gh`
  answers. `--no-pr` skips the lookup. `--json` prints each workspace's file, project,
  branch and path, plus `pr` (waiting for `gh`).
- **`ship projects`** lists registered aliases with their paths and database containers.
  `--json` prints alias, path, domain, port and whether it has a database.
- **`ship config show --json`** prints the stored config of the current project (or
  `alias`, or `--all`; outside a project, every project). It fails when `config.json`
  does not parse, which makes it the check after a hand edit.

### `ship proxy`

Ship runs Caddy 2 in a container named `ship-proxy` on ports 80 and 443 with the
Caddyfile from `~/.config/ship/` mounted read-only.

```
Browser → https://swift-otter.ep.localhost
       → ship-proxy (Caddy, ports 80/443, auto TLS)
       → reverse_proxy host.docker.internal:5175
       → your dev server
```

Caddy issues certificates from its own CA. `ship proxy trust` adds that CA to the macOS
system keychain once. `ship proxy edit` opens the Caddyfile in `$EDITOR` and reloads
Caddy when you exit. Ports are allocated from 5174 upwards (the root route registered by `ship init` takes the
first one), filling holes left by
removed routes.

### `ship update`

Compares the embedded version (the git short SHA of the release) against the latest
GitHub release tag, downloads the matching `ship-darwin-*` asset, ad-hoc codesigns it
and swaps it in place. Independently of that, every command spawns a background
version check when the last one is older than an hour, and prints
`ship <sha> is available` on stderr when you're behind. Debug builds skip all of this.

## How ship names things

A workspace's resources derive from the project alias and the workspace id, drawn once
when it is provisioned. Only the worktree directory `ship create` picks follows the
branch:

| Thing | Default pattern | `ep`, id `swift-otter`, branch `tim/ep-241` |
|---|---|---|
| Worktree (`ship create`) | `../<repo-dir>-{branch_slug}/` | `../elternportal-tim-ep-241/` |
| Database | `{alias}_{id_safe}` | `ep_swift_otter` |
| Proxy domain | `{id}.{alias}.localhost` | `swift-otter.ep.localhost` |
| Root route | `{alias}.localhost` | `ep.localhost` |
| Port | next free from 5174, root route first | `5175` |

`id_safe` turns `-` into `_`. `branch_slug` turns `/` into `-`. The patterns live in the
project config and can be edited, within rules ship checks on every load:

| Pattern | Placeholders | Must hold | Other characters |
|---|---|---|---|
| `proxyDomainPattern` | `{id}`, `{project}` | `{id}` | `a-z 0-9 - .`, valid DNS labels |
| `database.namePattern` | `{id_safe}`, `{project}` | `{id_safe}` | `a-z 0-9 _`, at most 63 bytes |
| `dirPattern` | `{branch_slug}`, `{project}` | `{branch_slug}` | anything but `{ }` |

The alias fills `{project}`, so `ship init` refuses an alias that would break a name
(`my-app` in a database name, say).
Coming from a ship with branch-named workspaces? See [MIGRATING.md](MIGRATING.md).

### What a workspace looks like on disk

```
~/IdeaProjects/
├── elternportal/                      # main repo, where you ran `ship init`
│   ├── apps/dashboard/.env            # source .env, read but never modified
│   └── ...
└── elternportal-tim-ep-241/           # git worktree on branch tim/ep-241
    ├── .ship/workspace.json           # id, ports, names (ignored by git)
    ├── apps/dashboard/.env            # copied and patched
    ├── packages/db/.env               # copied and patched
    └── development/sqlite-data/       # copied from the `copy` list
```

```
# Postgres, inside the `postgres` container
dashboard          # source, never modified
ep_swift_otter     # clone

# ~/.config/ship/Caddyfile
swift-otter.ep.localhost {
    reverse_proxy host.docker.internal:5175
}

# elternportal-tim-ep-241/.ship/workspace.json
{
  "id": "swift-otter",
  "port": 5175,
  "dbName": "ep_swift_otter",
  "proxyDomain": "swift-otter.ep.localhost",
  "created": "2026-09-16"
}
```

### `.env` patching

| Handling | Before | After |
|---|---|---|
| `database_url` | `postgres://u:p@localhost:5432/dashboard` | `postgres://u:p@localhost:5432/ep_swift_otter` |
| `proxy_url` | `https://ep.localhost/some/path` | `https://swift-otter.ep.localhost/some/path` |
| `dev_url` (path `/api/auth`) | `http://localhost:3000/api/auth` | `http://localhost:5175/api/auth` |
| `dev_url` (port `api`) | `http://localhost:3000` | `http://localhost:5176` |
| `port` (port `api`) | `3000` | `5176` |
| `workspace_value` (value `memory`) | `s3` | `memory` |
| `plain` | `file:../../dev/database.db` | `file:../../dev/database.db` |

`dev_url` and `port` take the routed port, or the named port in `"port"`.
`workspace_value` gives every workspace the same `"value"` in place of the main
checkout's, e.g. `{ "type": "workspace_value", "value": "memory" }` for in-memory
storage in workspaces. `ship init` never proposes it; write it into `config.json`. Only `KEY=VALUE` lines whose key is configured are touched. Comments, blank lines and
unconfigured keys are preserved byte for byte.

## Configuration

All state lives in `~/.config/ship/`:

| File | Contents |
|---|---|
| `config.json` | Projects, editor, `autoOpenEditor`, `deleteAgentSessions` |
| `update-cache.json` | Last release check |
| `Caddyfile` | Proxy routes, one block per domain |
| `caddy-data/` | Caddy TLS certificates and the CA (`caddy/pki/authorities/local/root.crt`) |
| `caddy-config/` | Caddy runtime state |

### Example `config.json`

```json
{
  "editor": "zed",
  "autoOpenEditor": true,
  "deleteAgentSessions": true,
  "projects": {
    "ep": {
      "path": "/Users/tim/IdeaProjects/elternportal",
      "domain": "ep.localhost",
      "port": 5174,
      "ports": { "api": 3000 },
      "database": {
        "runtime": { "_tag": "docker", "container": "postgres" },
        "user": "dashboard",
        "source": "dashboard",
        "host": "localhost",
        "port": 5432,
        "namePattern": "ep_{id_safe}"
      },
      "commands": {
        "install": ["pnpm install", "pnpm db generate"],
        "db": ["pnpm db migrate:deploy", "pnpm db seed"],
        "dev": ["pnpm web dev -p {port}"]
      },
      "env": {
        "files": {
          "apps/dashboard/.env": {
            "DATABASE_URL": { "type": "database_url" },
            "BASE_URL": { "type": "proxy_url" },
            "BETTER_AUTH_URL": { "type": "proxy_url" },
            "OAUTH_CALLBACK_URL": { "type": "dev_url", "path": "/api/auth/callback" },
            "API_URL": { "type": "dev_url", "port": "api" }
          },
          "apps/console/.env": {
            "DATABASE_URL": { "type": "plain" }
          }
        }
      },
      "copy": ["development/sqlite-data", "certs/localhost.pem"],
      "worktree": {
        "dirPattern": "../elternportal-{branch_slug}/",
        "proxyDomainPattern": "{id}.ep.localhost"
      }
    }
  }
}
```

`ports` names extra ports beside the routed `port`, each with the main checkout's
value. Every workspace gets its own (`ports` in its `.ship/workspace.json`), from the
same pool as the routes, so no two collide. None is routed through the proxy.

`database.runtime` can also be `{ "_tag": "local" }` to run the Postgres CLI tools on
the host instead of inside a container. Leave `database` out for a project without
Postgres. ship refuses a config in an older shape and points at
[MIGRATING.md](MIGRATING.md).

### Agent sessions

Coding agents keep transcripts outside the worktree, keyed by its path. Ship knows the
stores of Claude Code (`~/.claude/projects`) and Pi (`~/.pi/agent/sessions`,
`~/.Claude Code/agent/sessions`). Teardown deletes the directories for the removed
worktree; `ship config sessions off` keeps them, and `ship gc --sessions` cleans up
later. Ship only ever considers directories under a registered project's worktree
prefix.

## Development

```bash
cargo run -- <args>            # version reports "dev", update checks disabled
cargo check
cargo clippy                   # must stay warning-free
cargo test
cargo build --release          # target/release/ship
```

Layout: `commands/` render and prompt, `services/` do IO, `domain/` is pure logic,
`ui/` holds the table, picker, live-table and progress widgets. See `CLAUDE.md` for
the conventions.

Every push to `main` builds and codesigns both macOS binaries and publishes a release
tagged with the commit's short SHA, which is also the version `ship --version` reports.

## Built with

- [clap](https://github.com/clap-rs/clap), [dialoguer](https://github.com/console-rs/dialoguer),
  [serde](https://serde.rs), [ureq](https://github.com/algesten/ureq)
- [Caddy](https://caddyserver.com) for automatic HTTPS

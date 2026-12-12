# Migrating to workspace files

ship used to keep every workspace in `~/.config/ship/workspaces.json` and name its
database and proxy domain after the branch. Now each worktree carries its own
`.ship/workspace.json`, and names come from a random id (`swift-otter`), never the
branch. ship does not convert old state. It stops and links here if it finds:

- `~/.config/ship/workspaces.json`, or
- a `config.json` in an older shape (`Config format has changed` / `doesn't match this ship`).

There are two ways to migrate.

**Easiest:** before you upgrade, run `ship down` on each workspace with the old binary,
then upgrade, then `ship init` each project again. You lose nothing you can't
recreate.

**Keep running workspaces:** hand the prompt below to a coding agent (Claude Code,
Codex, ...). It edits files only. It never drops a database without asking.

## Prompt

````text
Migrate my ship (https://github.com/timzolleis/ship) state to the workspace-file
format. Follow these steps in order and show me what you changed at the end.

0. Back up: copy ~/.config/ship to ~/.config/ship/backup-<timestamp>/ (config.json,
   workspaces.json, Caddyfile). Do not continue if this fails.

1. config.json: edit every entry under "projects" (key = alias) so it has this shape:
   - "domain" (string) and "port" (number) are required: the main checkout's route.
     If one is missing, read the Caddyfile (~/.config/ship/Caddyfile). If a block
     for "<alias>.localhost" exists, take its domain and its reverse_proxy port.
     Otherwise use "<alias>.localhost" and the lowest port >= 5174 that no Caddyfile
     route, project port, project "ports" value or workspace uses.
   - "database", if present, needs "runtime", "user", "source", "host", "port" and
     "namePattern". Defaults: host "localhost", port 5432. If the project has
     "worktree.dbNamePattern", move it to "database.namePattern" and delete it from
     "worktree". If there is no "database", just delete "worktree.dbNamePattern".
   - In "database.namePattern", replace {branch_slug_safe} with {id_safe}.
     In "worktree.proxyDomainPattern", replace {branch_slug} with {id}.
     Leave "worktree.dirPattern" alone: it still uses the branch.
     The rules ship enforces: proxyDomainPattern holds {id} and otherwise only
     {project} and a-z 0-9 - . ; namePattern holds {id_safe} and otherwise only
     {project} and a-z 0-9 _ , at most 63 bytes resolved. If an alias has "-" and
     the namePattern inlines it, replace it with "_" there.
   - "env": if it has "autoDetected" and "files" is a list, convert it to
     "files": { "<each path>": <a copy of autoDetected> } and delete "autoDetected".
   Keep everything else as it is. Write JSON with 2-space indents and a trailing
   newline.

2. workspaces.json: for each entry (fields: project, branch, path, port, ports,
   dbName, proxyDomain, created, bare):
   - If "path" no longer exists on disk, skip it. List it under "dead" for step 3.
   - Otherwise create "<path>/.ship/.gitignore" containing "*", and
     "<path>/.ship/workspace.json":
       { "id": <id>, "port": <port>, "ports": <ports, omit if empty>,
         "dbName": <dbName, omit if absent>, "proxyDomain": <proxyDomain>,
         "created": <created>, "bare": true (only if bare) }
     <id> is the first dot-separated label of proxyDomain (for a bare entry with
     an empty proxyDomain, the branch with "/" replaced by "-", lowercased).
     Keep port, dbName and proxyDomain exactly as they are: the database and route
     already exist under those names.
   - Then rename workspaces.json to workspaces.json.migrated. Do not delete it.

3. Leftovers. `ship gc --orphans` only finds names built from a drawn id
   (adjective-noun), so it will never see branch-named leftovers. For each "dead"
   entry from step 2, list its database (dbName) and route (proxyDomain), plus any
   database on a project's server or route in the Caddyfile that looks like
   "<alias>_<something>" / "<something>.<alias>.localhost" that no workspace from
   step 2 claims. Show me the list and ask before removing anything. For each one I
   approve: pg_dump it to the backup folder from step 0, then drop it
   (`dropdb --force`), and remove the route with `ship proxy rm <domain>`.

4. Verify: run `ship list`. Every workspace from step 2 must show up. Then run
   `ship config show <alias>` for each project, and `ship gc --orphans --dry-run`.
   Report any error verbatim.
````

## What changes for migrated workspaces

They keep their old names: a migrated workspace's id may be `feat-login`, not an
adjective-noun pair. That is fine while it lives. `ship down` removes its database
and route by the names in its file. If its worktree is ever deleted outside ship,
`ship gc --orphans` won't find its leftovers. Remove them by hand as in step 3.

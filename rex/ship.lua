-- ship workspaces as rex sessions. ship provisions, rex lays out the windows:
-- one session per workspace, labelled <project>/<branch>, with an agent, a dev
-- server (`ship up`) and a shell, all in the worktree.
--
-- Install: copy this file and ship-session.sh to ~/.config/rex/, add
-- `require("ship")` to ~/.config/rex/init.lua, then `rex config reload`.
--
--   Ship: New Workspace…   pick a project, type a branch → ship create
--   Ship: Open Workspace…  pick one from `ship ls` → its session
--
-- Both take their answers as args too (`rex do ship_new project=ep
-- branch=feat/x`), so a script or agent can run them without a person.
--
-- Actions get 30 s, and provisioning (install, database clone) takes longer,
-- so a new workspace's first terminal runs ship-session.sh, where the work is
-- visible, and that opens the other windows when the worktree is ready.

local M = {}

local HOME = os.getenv("HOME")
local SHELL = "com.superlogical.terminal.shell"
-- A full path, never a PATH lookup: rex terminals get the login shell's PATH,
-- where ~/.local/bin (set up by an interactive rc file) is missing and an older
-- ship elsewhere can answer.
M.ship = os.getenv("SHIP_BIN") or (HOME .. "/.local/bin/ship")
M.session_script = HOME .. "/.config/rex/ship-session.sh"
M.agent = { os.getenv("SHIP_AGENT") or "claude" }
M.dev = { M.ship, "up" }

local function ship_json(args)
  local argv = { M.ship }
  for _, a in ipairs(args) do
    argv[#argv + 1] = a
  end
  local r, err = rex.exec(argv, { timeout = 20 })
  if r == nil then
    error(err, 0)
  end
  if not r.ok then
    error("ship " .. table.concat(args, " ") .. ": " .. r.stderr, 0)
  end
  return rex.json.decode(r.stdout)
end

local function terminal(cwd, command, keep_open)
  local options = { cwd = cwd, command = command }
  if keep_open then
    options.exit = { on_completion = false }
  end
  return rex.layout.block({ flavor = SHELL, options = options })
end

-- The session already showing this workspace, so opening twice switches to it.
local function session_labelled(label)
  local listed = rex.call("session.list") or {}
  for _, s in ipairs(listed.sessions or {}) do
    if s.label == label then
      return s.session_id
    end
  end
end

local function show(session_id)
  pcall(rex.client.queue, "session.select", { session_id = session_id })
  return { session_id = session_id }
end

-- A workspace's label everywhere in rex: ship's own, `(id)` when detached.
function M.label(ws)
  return ws.project .. "/" .. (ws.branch or ("(" .. ws.id .. ")"))
end

-- Opens a provisioned workspace: dev, shell, then the agent, which ends up
-- the active window.
function M.open(ws)
  local label = M.label(ws)
  local existing = session_labelled(label)
  if existing then
    return show(existing)
  end
  local created, err = rex.call("session.create", {
    label = label,
    initial_windows = {
      { window_label = "dev", layout = terminal(ws.path, M.dev, true) },
      { window_label = "shell", layout = terminal(ws.path, nil) },
      { window_label = "agent", layout = terminal(ws.path, M.agent) },
    },
  })
  if created == nil then
    error(err, 0)
  end
  return show(created.session_id)
end

-- Makes a workspace: a session whose one terminal runs `ship create`, then
-- opens dev and shell and becomes the agent.
function M.new(project, branch)
  local label = project .. "/" .. branch
  local existing = session_labelled(label)
  if existing then
    return show(existing)
  end
  local root = ship_json({ "projects", "--json" })
  local cwd = HOME
  for _, p in ipairs(root) do
    if p.alias == project then
      cwd = p.path
    end
  end
  local command = { "env", "SHIP_BIN=" .. M.ship, "sh", M.session_script, "new", project, branch }
  for _, a in ipairs(M.agent) do
    command[#command + 1] = a
  end
  local created, err = rex.call("session.create", {
    label = label,
    initial_windows = {
      { window_label = "agent", layout = terminal(cwd, command, true) },
    },
  })
  if created == nil then
    error(err, 0)
  end
  return show(created.session_id)
end

rex.action({
  name = "ship_new",
  title = "Ship: New Workspace…",
  description = "Create a worktree for a branch, provision it, and open it with an agent, ship up and a shell",
  keywords = "worktree branch workspace provision",
  args = { project = "string?", branch = "string?" },
  run = function(ctx, args)
    local project = args.project
    if project == nil then
      local items = {}
      for _, p in ipairs(ship_json({ "projects", "--json" })) do
        items[#items + 1] = { id = p.alias, subtitle = p.path, icon = "folder" }
      end
      project = rex.ui.pick({ title = "Project", items = items })
      if project == nil then
        return
      end
    end
    local branch = args.branch
      or rex.ui.input({ title = "Branch", placeholder = "feat/…", confirm = "Create workspace" })
    if branch == nil or branch == "" then
      return
    end
    return M.new(project, branch)
  end,
})

rex.action({
  name = "ship_open",
  title = "Ship: Open Workspace…",
  description = "Open a provisioned workspace with an agent, ship up and a shell, or switch to it",
  keywords = "worktree branch workspace",
  args = { workspace = "string?" },
  run = function(ctx, args)
    local workspaces = ship_json({ "ls", "--json", "--no-pr" })
    local chosen = args.workspace
    if chosen == nil then
      local items = {}
      for _, ws in ipairs(workspaces) do
        items[#items + 1] = {
          id = ws.path,
          title = M.label(ws),
          subtitle = ws.proxyDomain ~= "" and ("https://" .. ws.proxyDomain) or "bare",
          detail = ws.id,
          icon = "branch",
        }
      end
      chosen = rex.ui.pick({ title = "Workspace", items = items })
      if chosen == nil then
        return
      end
    end
    -- A path, an id, or a label.
    for _, ws in ipairs(workspaces) do
      if ws.path == chosen or ws.id == chosen or M.label(ws) == chosen then
        return M.open(ws)
      end
    end
    error("no workspace " .. chosen .. "; see ship ls", 0)
  end,
})

return M

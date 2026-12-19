---
name: heffy
description: Install Heffy on Windows, check that it is ready with heffy-cli doctor --json, and add Heffy's MCP server to Claude Code, Codex, Cursor or OpenCode without touching the other entries. Heffy is a voice and screen assistant; through MCP a coding agent can look at the screen, run tasks and stop them, but never approve a confirmation or change a safety setting.
---

# Heffy: install it and connect it to a coding agent

Heffy is a voice and screen assistant for Windows 10 and 11 (64-bit). The person holds Ctrl+Space, says what they
want, and Heffy does it on the screen. It asks the person before anything that can't be undone, like sending,
deleting, paying or typing a password. Through MCP you, the coding agent, can ask Heffy to look at the screen and
do things in the apps the person uses. The person's own app stays in charge of safety.

Work through the steps in order and tell the person what you did after each one.

## 1. Install

Skip this step if `C:\Program Files\Heffy\bin\heffy-cli.exe` already exists.

Ask the person before you install, because Windows will ask them for administrator rights. Then run this in
PowerShell:

```powershell
irm https://raw.githubusercontent.com/arcticloud/heffy/main/scripts/install.ps1 | iex
```

The script downloads `Heffy-windows-x64.msi` from the latest release of `arcticloud/heffy`, checks its SHA-256
against the release's `SHA256SUMS`, and only then starts the normal Windows installer. If the hash does not match,
it deletes the file and installs nothing. To install a particular version, set `$env:HEFFY_VERSION = "v0.2.0"`
first. If the script says there is no published release yet, stop and tell the person; don't look for the
installer anywhere else.

The installer puts `heffy-cli.exe` in `C:\Program Files\Heffy\bin` and adds that folder to PATH. A terminal that
was already open doesn't see the new PATH, so use the full path in it.

## 2. Let the person finish the setup

The person opens **Heffy** from the Start menu. The first run asks them to connect a model, paste its key and
agree to what Heffy shares. You can't do this part for them: keys go into Windows Credential Manager through the
app, and the consent belongs to the person. Wait until they say it's done.

## 3. Check that Heffy is ready

```powershell
& "C:\Program Files\Heffy\bin\heffy-cli.exe" doctor --json
```

It prints one JSON object and exits with 0 when Heffy is ready and 1 when it isn't. Read `ok` first. If it is
false, show the person the `fixes` list as it is, because each item is a step they can do. Run the check again
after they've done it. Without `--json` the same check prints plain lines for a person.

The schema (version 1) is stable. Fields may be added later; none will be renamed or removed without a new
`schema` number.

```json
{
  "schema": 1,
  "name": "heffy",
  "version": "0.2.0",
  "ok": true,
  "checks": {
    "brain":       {"ok": true, "required": true,  "status": "running", "detail": "...", "fix": null},
    "app":         {"ok": true, "required": true,  "status": "connected", "detail": "...", "fix": null},
    "screen":      {"ok": true, "required": true,  "status": "ready", "detail": "...", "fix": null},
    "model":       {"ok": true, "required": true,  "status": "ready", "detail": "...", "fix": null},
    "speech":      {"ok": true, "required": false, "status": "ready", "detail": "...", "fix": null},
    "permissions": {"ok": true, "required": false, "status": "ok", "detail": "...", "fix": null},
    "safety":      {"ok": true, "required": false, "status": "confirmations_on", "detail": "...", "fix": null}
  },
  "fixes": []
}
```

`ok` at the top is true when every check with `"required": true` is ok. `detail` and `fix` are sentences for the
person, and `fix` is null when there is nothing to do. These are the values `status` can take:

| Check | Status values |
|---|---|
| `brain` | `running`, `not_running`, `not_heffy` (another program holds the port), `stale`, `unresponsive` (it answered nothing usable), `not_installed` |
| `app` | `connected`, `not_connected`, `several`, `unknown` |
| `screen` | `ready`, `held` (the app is not showing the screen right now), `no_frames`, `stale` (Heffy was just stopped and no newer picture has arrived), `unknown` |
| `model` | `ready`, `not_set`, `key_missing`, `key_rejected`, `no_credit`, `model_missing`, `no_vision`, `server_down`, `unreachable`, `check_failed`, `not_signed_in`, `unchecked` (doctor has no model list of this provider, so it is not ready), `unknown` |
| `speech` | `ready`, `off`, `not_ready`, `unknown` |
| `permissions` | `ok`, `microphone_blocked`, `needs_permissions`, `unknown` |
| `safety` | `confirmations_on`, `confirmations_off`, `unknown` |

The screen, model, speech and safety checks come from the brain that the running app started, so they say
`unknown` until the app is open. `screen` is not ready while the app holds the screen back from Heffy (`detail`
gives the app's reason) or has not sent a picture yet, and in that case `heffy_observe` fails too. For `model`, the
brain asks the provider for its model list with the saved key. That request is free and spends no tokens, and
the answer is reused for five minutes. `ready` means the provider took the key and lists the chosen model. The
report never contains a key. It only says whether the key reached the brain and what the provider answered.

## 4. Add Heffy to your MCP config

Print the entry for your own tool. It already has the absolute path of the installed program:

```powershell
& "C:\Program Files\Heffy\bin\heffy-cli.exe" mcp --print-config --client claude    # or codex, cursor, opencode
```

Add only the `heffy` entry. Leave every other server, model, provider, key and environment variable as it is,
and if a `heffy` entry is already there, replace only that one. Where the entry goes:

- In Claude Code, run `claude mcp add --transport stdio --scope user heffy -- "C:\Program Files\Heffy\bin\heffy-cli.exe" mcp`,
  or merge the printed `mcpServers.heffy` into the project's `.mcp.json`.
- In Codex, add the printed `[mcp_servers.heffy]` table to `~/.codex/config.toml`. Don't use `codex mcp add` for
  Heffy. The table sets `startup_timeout_sec = 30`, which that command leaves out, and Heffy's first start can
  take longer than Codex's default 10 seconds. If a `heffy` entry was added with the command before, replace its
  table with the printed one.
- In Cursor, merge the printed `mcpServers.heffy` into `~/.cursor/mcp.json`, or `.cursor/mcp.json` in the project.
- In OpenCode, run `opencode --version` first. On 2.x and newer, merge the printed `mcp.servers.heffy` into
  `opencode.json` in the project, or into `~/.config/opencode/opencode.json`. On 1.x, servers sit directly under
  `mcp`, so put the same `heffy` object at `mcp.heffy` in that file instead.

Keep the path quoted or in a JSON array, because it contains a space. In JSON every backslash is doubled, and the
printed entry already does that. After the change, the person may need to restart the tool so it picks up the server.

## 5. What you can do through MCP

| Tool | What it does |
|---|---|
| `heffy_observe` | Returns the latest screenshot (JPEG), the mode and the task list. |
| `heffy_run_task` | Starts a task in plain words, for example "open the Downloads folder". Returns `task_id`. |
| `heffy_task_status` | Shows one task: its notes and whether it has finished. |
| `heffy_tasks` | Lists this session's tasks. |
| `heffy_act` | Runs command lines such as `click 120 340` through Heffy's safety checks. Coordinates are JPEG pixels. |
| `heffy_point` | Hands one short mouse step, like `Click the "Apply" button`, to the pointer model, if one is set up. |
| `heffy_decide` | Asks yes/no, choice or score questions about the screen without acting. |
| `heffy_stop` | Stops the current task and everything waiting in line. |
| `heffy_set_mode` | Switches between `dry-run`, `background` and `guide` while nothing runs. |

Start with `dry-run` when you try something new, because then Heffy only shows where it would click.
`background` works inside one app the person picked. `drive` moves the person's real mouse, and only the person can
allow it in the app. Poll `heffy_task_status` until the task has finished instead of starting it again.

## 6. Rules you must follow

- **Never answer a confirmation for the person.** When a step needs their OK, Heffy asks them on the screen and
  only their own click counts. Tell them what is waiting and let them decide. Don't try to click Yes on Heffy's
  prompt, and don't send `heffy_act` lines at Heffy's own windows. Heffy refuses that anyway.
- **Never try to change a safety setting.** Confirmations, Drive, the risk checker and the wake word belong to
  the person. Don't edit anything in `%APPDATA%\Heffy`, `%LOCALAPPDATA%\Heffy` or `%USERPROFILE%\.heffy`, and don't
  connect to the brain's control port or read its token file yourself. Use the MCP tools only.
- **Never touch keys.** Don't read Heffy's entries in Credential Manager and don't ask the person to paste a key
  into the chat. Keys go into Heffy's own settings window.
- **Say what you are about to do** before a task that sends, deletes, buys or changes something, even if
  confirmations are off.
- **Stop when asked.** If the person says stop, call `heffy_stop` right away. The person can also stop everything
  without you: Esc twice, or say "Heffy, stop".

## Stopping a task

- You call `heffy_stop`. It cancels the running task and everything waiting, and Heffy needs a fresh screenshot
  before it acts again.
- The person presses Esc twice, or says "Heffy, stop" if the wake word is on. In Drive and Dry-run, touching the
  mouse or keyboard stops it too.
- To remove Heffy from your tool, delete only the `heffy` entry you added (or run `claude mcp remove heffy` or
  `codex mcp remove heffy`).

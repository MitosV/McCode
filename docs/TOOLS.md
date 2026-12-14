# MCP tools

`mccode` serves these tools over stdio. The server works on the project it runs in: `MCCODE_PROJECT`
when set, else the topmost Gradle project holding the current directory.

## Choosing an instance

Every in-game tool takes an optional `instance`. When it is omitted the server picks **the only live
instance of the project that can serve the call**; with none or with several it fails and lists the
live ids. Pass `instance` whenever more than one instance can answer.

A **client** serves both bridges: its own client bridge and the integrated server bridge, which is
open only while the client is in a world. A **dedicated server** serves only the server bridge.

| Call | Goes to |
| --- | --- |
| `client_status`, `player_state`, `world_state`, `screen_info`, `press_key`, `look`, `type_text`, `send_chat`, `wait_ticks`, `screenshot` | the client bridge of a client |
| `command` | the dedicated server of the instance, or the integrated server of a client |
| `call`, `ops` | `target` when given, else the own bridge of the instance (client bridge of a client, server bridge of a server) |

Instances outlive the session: closing the MCP transport stops the server process, never the games.
Instance records live in the user cache, so any session can list and stop what another one started;
the record of a dead process is dropped at the next listing.

## Tools

### `runs`

Lists the Gradle run tasks of the project. It runs Gradle once, so the first call takes as long as
a build.

- Arguments: none.
- Output: `{ "runs": [{ "project": ":", "task": "runClient", "main": "…" }] }`.
- Errors: no project, no Gradle, `gradle mccodePrepare failed` with the last lines of its output.

### `launch`

Starts a client or a server of the project and waits until its bridge answers.

| Argument | Type | Default | Meaning |
| --- | --- | --- | --- |
| `side` | `"client"` \| `"server"` |: | Which game to start |
| `headless` | boolean | `true` | Hidden client window; a server is always headless |
| `join` | string |: | Id of a live **server** instance of this project the client joins right after start |
| `address` | string |: | `host:port` of an external server the client joins right after start; excludes `join` |
| `mods_dir` | string |: | Extra mods loaded next to the bridge: a jar or a folder of jars, relative to the project root or absolute |
| `online` | boolean | `false` | Sign the client in with the Microsoft account stored by `mccode login` (needed by online-mode servers) |

- Output: `{ "id": "client-1", "side": "client", "pid": 1234, "port": 41231, "server_port": 41232, "game_port": null, "game_dir": "…", "log_path": "…" }`.
  `port` is the bridge port, `server_port` the integrated server bridge of a client (`null` for a
  dedicated server), `game_port` the port a dedicated server listens on for players (`null` for a
  client).
- `online` needs a one-time `mccode login` with `MCCODE_MSA_CLIENT_ID` set to an Azure app client id
  approved for the Minecraft services API. The refresh token lives in `<cache>/mccode/account.json`
  (mode 600); the access token is minted on every launch and passed on the command line, never
  written to the argfile.
- Ids are `client-N` / `server-N`, unique per project; a client launched with `join` gets
  `--quickPlayMultiplayer 127.0.0.1:<game_port>` and its player name is the id without the dash.
- Errors: `join needs a client launch`, `unknown instance id`, `is not a dedicated server`, `has no
  game port`, and a startup failure: `<id> exited during startup (<status>)` or `<id> did not open
  its bridge port <port> within 180 s`, both followed by the last lines of the instance log. A
  failed launch leaves no instance behind.

### `instances`

| Argument | Type | Default | Meaning |
| --- | --- | --- | --- |
| `all` | boolean | `false` | List the instances of every project instead of this one |

- Output: `{ "instances": [{ "id", "project_root", "side", "pid", "port", "server_port", "game_port", "game_dir", "log_path", "headless", "started_at" }] }`,
  sorted by start time. The bridge token is never part of any output.

### `stop`

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | string | Instance id, e.g. `client-1` |

- Output: `{ "id": "client-1", "pid": 1234, "stopped": true }`.
- Kills the whole process tree (SIGTERM to the process group, SIGKILL after 15 s; `taskkill /T /F`
  on Windows) and removes the record.
- Errors: `unknown instance id <id>; live ids: …`.

### `logs`

| Argument | Type | Default | Meaning |
| --- | --- | --- | --- |
| `id` | string |: | Instance id |
| `lines` | integer | `60` | Lines to return, counted from the end of the log; capped at 500 |
| `contains` | string |: | Keep only the lines holding this text, case-insensitively, before taking the last ones |

- Output: `{ "lines": ["…"] }`.

### `doctor`

Runs the environment checks and returns them; it never fails. See [SETUP.md](SETUP.md) for each
check.

- Arguments: none.
- Output: `{ "checks": [{ "name": "gradle", "status": "ok" | "warn" | "fail", "detail": "…" }] }`.

### `ops`

| Argument | Type | Default | Meaning |
| --- | --- | --- | --- |
| `instance` | string |: | Instance id |
| `target` | `"client"` \| `"server"` | own bridge | Bridge to ask |

- Output: `{ "ops": ["client.status", "input.key", "mymod.portal_state", …] }`; every op the bridge
  announced, including the ops a mod registered under its own id.

### `call`

| Argument | Type | Default | Meaning |
| --- | --- | --- | --- |
| `instance` | string |: | Instance id |
| `op` | string |: | Op name, e.g. `input.key` |
| `args` | object | `{}` | Arguments with the names the bridge expects |
| `target` | `"client"` \| `"server"` | own bridge | Bridge to call |

- Output: `{ "result": … }`: the raw result of the op.
- Errors: `bridge error <code>: <message>` when the game refuses the op (`no_player`, `no_world`,
  `no_server`, `bad_args`, …), `<op> got no answer from the bridge of <id> within 35 s` when the
  game thread is blocked.

Ops the bridge answers out of the box:

| Bridge | Ops |
| --- | --- |
| client | `client.status`, `client.player`, `client.world`, `client.screen`, `screenshot`, `input.key`, `input.mouse`, `input.scroll`, `input.cursor`, `input.look`, `input.type`, `input.release_all`, `input.held`, `wait.ticks`, `chat.send`, `chat.recent`, `window.resize`, `window.framerate`, `screen.close`, `audio.get`, `audio.set`, `game.quit`, `log.recent`, `renderdoc.init`, `renderdoc.capture`, `renderdoc.latest` |
| server | `server.status`, `command.run`, `players.list`, `world.info`, `game.quit`, `log.recent` |

### `command`

Runs a command on the server bridge of an instance and returns what the command printed.

| Argument | Type | Default | Meaning |
| --- | --- | --- | --- |
| `instance` | string |: | Instance id |
| `command` | string |: | Command without the leading slash, e.g. `time set day` |

- Output: `{ "result": { "command": "time set day", "ok": true, "output": ["Set the time to 1000"], "truncated": false } }`.
  `output` holds at most 500 captured lines; a thrown command answers `ok: false` with `exception`.
  `call` with `op: "command.run"` adds `args: { "as": "<player name>" }` to run in a player's
  context.
- Errors: `the integrated server of <id> is not listening on port <port>: open a singleplayer world
  first` when a client is not in a world.

### `screenshot`

| Argument | Type | Default | Meaning |
| --- | --- | --- | --- |
| `instance` | string |: | Instance id |
| `max_width` | integer | `1280` | A wider capture is scaled down to this width; `0` also means 1280 |
| `inline` | boolean | `false` | Also attach the PNG to the answer as image content |

- Output: `{ "path": "<game_dir>/screenshots/<unix-millis>.png", "width": 1280, "height": 720 }`. The
  file is always saved, under the game directory of the instance, never inside the project.

### `client_status`, `player_state`, `world_state`, `screen_info`

Read-only client state; each takes `instance` (optional) and answers `{ "result": … }`.

| Tool | `result` |
| --- | --- |
| `client_status` | `running`, `loading`, `fps`, `world_loaded`, `player_ready`, `integrated_server`, `screen`, `window: {width, height, scaled_width, scaled_height}` |
| `player_state` | `name`, `uuid`, `pos`, `block_pos`, `velocity`, `yaw`, `pitch`, `facing`, `dimension`, `health`, `max_health`, `food`, `air`, `xp_level`, `on_ground`, `in_water`, `sneaking`, `sprinting`, `creative`, `flying`, `selected_slot`, `main_hand`, `off_hand`, `hotbar[9]`, `looking_at` |
| `world_state` | `dimension`, `time_of_day`, `raining`, `thundering`, `difficulty`, `entity_count`, `players_online` |
| `screen_info` | `screen` (class name) and `title` with `widgets[]` (`type`, `message`, `x`, `y`, `width`, `height`, `center_x`, `center_y`, `active`, `visible`, `focused`, capped at 60); `screen: null` in the world |

- Errors: `bridge error no_player` (no player yet), `bridge error no_world`.

### `press_key`

| Argument | Type | Default | Meaning |
| --- | --- | --- | --- |
| `instance` | string |: | Instance id |
| `key` | string |: | Action (`forward`, `back`, `left`, `right`, `jump`, `sneak`, `sprint`, `attack`, `use`, `pick_item`, `drop`, `inventory`, `chat`, `command`, `playerlist`, `swap_hands`, `screenshot`, `togglePerspective`, `advancements`, `socialInteractions`), slot (`hotbar.1`…`hotbar.9`), mouse button (`mouse_left`, `right_click`, `middle_click`), GLFW key (`w`, `escape`, `f3`, `space`) or translation key (`key.keyboard.left.shift`); a combination joins keys with `+` (`f3+b`, `f3+g`, `left.shift+key.mouse.left`) |
| `action` | string | `"tap"` | `tap`, `press`, `release` or `hold` |
| `hold_ticks` | integer |: | Ticks the key stays down; required by `hold` |

- A combination presses its keys in order, keeps them down while the last one goes down, and releases
  them in reverse order, so `f3+b` toggles hitboxes without opening the debug screen. Minecraft reads
  combinations from GLFW's physical key state; the bridge reports the keys it holds there too.

- Output: `{ "result": { "key": "key.keyboard.w", "action": "hold", "release_at_tick": 1234 } }`.
- A held key is reasserted every tick, so it survives opening and closing a screen; `press` holds
  until `release` or `input.release_all` (through `call`).

### `look`

| Argument | Type | Default | Meaning |
| --- | --- | --- | --- |
| `instance` | string |: | Instance id |
| `yaw` | number |: | Degrees; 0 faces south, positive turns right |
| `pitch` | number |: | Degrees; -90 looks straight up, 90 straight down |
| `relative` | boolean | `false` | Treat `yaw`/`pitch` as shifts of the current view |

- Output: `{ "result": { "yaw": 90.0, "pitch": 0.0 } }`, the view after the change. At least one of
  `yaw` and `pitch` is needed.
- Errors: `bridge error no_player` outside a world.

### `type_text`, `send_chat`, `wait_ticks`

| Tool | Arguments | `result` |
| --- | --- | --- |
| `type_text` | `instance`, `text`: typed into the open screen, character by character | `{ "typed": 5, "screen": "ChatScreen" }` |
| `send_chat` | `instance`, `message`: a leading `/` sends it as a command | `{ "sent": "hi", "as_command": false }` |
| `wait_ticks` | `instance`, `ticks`: 20 per second, 400 at most | `{ "waited_ticks": 20 }` |

- Errors: `bridge error bad_args: ticks maximum 400 (20 seconds)`; `bridge error no_screen` when
  `type_text` has no open screen; `bridge error no_player` for `send_chat` outside a world.

### `run_test`

Runs a YAML end-to-end script; the format is in [TEST_SCRIPTS.md](TEST_SCRIPTS.md).

| Argument | Type | Meaning |
| --- | --- | --- |
| `path` | string | Script file, relative to the project root or absolute |
| `yaml` | string | The script itself |

- Exactly one of the two; anything else is an error, and so is a script that fails validation; no
  game is launched then.
- Output: `{ "name", "passed", "duration_ms", "steps": [{ "index", "name", "action", "passed", "duration_ms", "detail", "screenshot"? }], "failure"?: { "index", "message", "log_tail" } }`.
  `failure.index` is `0` when the run failed before the first step; `log_tail` holds the last 30
  lines of the log of the failing instance.
- Every finished step is pushed as it happens: a progress notification when the request carried a
  `progressToken` (`progress` = steps done, `total` = steps, `message` =
  `step N/M <action> <name>: ok|FAIL …`) and always a logging notification of level `info` from
  `mccode.test`.
- The run stops at the first failing step and stops the instances it started, also after a failure
  or a timeout, unless the script sets `keep: true`.

## Errors

A failing tool answers with `isError: true` and the message as text; nothing else. The messages that
name an instance always list the live ids, so the next call can pass the right `instance`.

## Claude Code code mode

Every tool answers with `structuredContent` and an `outputSchema`, so a script can read the result
without parsing text: the fields of the schemas above are the fields of the returned object. Chain
the tools and keep the ids:

```js
const client = await mccode.launch({ side: "client" });
const setup = await mccode.command({ instance: client.id, command: "time set noon" });
if (!setup.result.ok) throw new Error(setup.result.output.join("\n"));
const shot = await mccode.screenshot({ instance: client.id });
await mccode.stop({ id: client.id });
```

`run_test` streams its steps, so a long script reports progress while the call is still open.

## Other MCP clients

Any client that speaks MCP stdio can run the server: the command is the one of the template
`.mcp.json`, and only the config file differs.

```json
{
  "mcpServers": {
    "mccode": {
      "command": "java",
      "args": ["-Xmx32m", "-XX:+UseSerialGC", "-XX:TieredStopAtLevel=1", ".mccode/Bootstrap.java"]
    }
  }
}
```

| Client | File |
| --- | --- |
| Codex | `~/.codex/config.toml`, as `[mcp_servers.mccode]` with `command` and `args` |
| Gemini CLI | `~/.gemini/settings.json` (or the project's `.gemini/settings.json`) |
| Cursor | `.cursor/mcp.json` of the project, or `~/.cursor/mcp.json` |

The server must start **in the project root**: `Bootstrap.java` reads `.mccode/mccode.lock` from the
working directory and `mccode` finds the Gradle project from it. When a client starts the server
somewhere else, point `MCCODE_BIN` at a `mccode` executable instead (see [SETUP.md](SETUP.md)).

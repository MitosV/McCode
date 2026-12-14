---
name: mccode-e2e
description: "Verify a Minecraft mod change in a running game with the mccode MCP server: launch a headless instance of the project, set the world up, act as the player, then check state, screenshots and logs and stop it. Use after changing mod code and before calling the change done, or when asked to test a mod in-game."
---

# In-game verification loop

Drive a real instance of this project through the `mccode` tools. Instances outlive the MCP
session: stop every instance you started.

## Loop

1. `doctor`: fix every `fail` before launching.
2. `launch` `{ "side": "client" }` (or `"server"`). Keep the returned `id`; `headless` defaults to
   `true`. For a multiplayer check launch a server first, then
   `launch` `{ "side": "client", "join": "<server id>" }`.
3. Wait for the world: `client_status` until `world_loaded` is `true` (a joined client needs up to
   60 s). The integrated server bridge of a client only answers while it is in a world.
4. Set up with `command`: `time set noon`, `gamemode creative @a`, `give`, `tp`. Read
   `result.ok` and `result.output` of every command.
5. Act: `look` (`yaw`/`pitch`, or shifts with `relative`), `press_key` (`key`, or a combination
   such as `f3+b`; `action`: `tap`, `press`, `release` or `hold` with `hold_ticks`), `type_text`, `send_chat` (a leading `/`
   sends a command), `wait_ticks` (20 ticks per second, 400 at most).
6. Verify: `player_state`, `world_state` and `screen_info` for numbers, `screenshot` for what the
   client shows (`inline: true` to get the image too; the file is always saved under the game
   directory), `logs` with `contains` for mod output.
7. `stop` `{ "id": "<id>" }`.

## Rules

- Omit `instance` only when exactly one live instance can serve the call; with several, pass the
  id, otherwise the tool lists the live ids.
- Client ops (`player_state`, `press_key`, `look`, `screenshot`, …) need a client. `command` goes
  to the dedicated server of the instance, or to the integrated server of a client.
- A client that is not in a world has no player: state ops fail with `no_player`. Join a world
  first.
- `ops` lists every op the bridge answers, including the ops registered by mods; `call` runs one
  that has no tool of its own.
- Assert on state and logs; use the image for layout and rendering only.
- One instance per check. Launch few, stop each when its check is done.
- A repeatable check belongs in a script: see the `mccode-script` skill.

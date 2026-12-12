## End-to-end testing (McCode)

This project exposes the `mccode` MCP server (see `.mcp.json`). It launches Minecraft instances of
the project and drives them through a bridge mod that is injected at launch: no build file, no
`run/` directory and no output jar of the project is touched.

Verify a change in the game, not only by reading code:

1. `doctor`: check that this machine can launch the project.
2. `launch` with `side: "client"` (or `"server"`); keep the returned `id`.
3. `command` to set the world up (`time set noon`, `gamemode creative @a`), then `press_key`,
   `look`, `type_text` and `send_chat` to act as the player.
4. `player_state`, `world_state`, `screen_info`, `screenshot` and `logs` to verify the result.
5. `stop` the instances you started: they outlive the session.

Tools that take `instance` use the only live instance that can serve them when it is omitted.
`ops` lists every op the bridge answers, including the ops registered by mods, and `call` runs
one. `run_test` runs a YAML script of `.mccode/e2e/`; `mccode test` runs the same scripts from a terminal.

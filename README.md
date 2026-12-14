# McCode

McCode lets a coding agent test a Minecraft mod the way a player would. It starts real clients and
dedicated servers of your project, runs server commands, moves the player, reads game state, takes
screenshots and runs scripted end-to-end tests. Agents reach it over the Model Context Protocol
(MCP); people and CI reach it through the `mccode` command line.

It targets Fabric mods for Minecraft 1.21.1 (Fabric Loader 0.15 or newer, Java 21) built with
Fabric Loom or Architectury Loom, single- or multi-module.

## How it works

McCode has two parts:

- **`mccode`**, a single Rust binary. It is the MCP server and the CLI.
- **The bridge**, a small Fabric mod embedded in that binary. It opens a WebSocket on
  `127.0.0.1` inside the game and executes what `mccode` asks for on the game thread.

To launch an instance, `mccode` asks Gradle for the project's own `runClient` / `runServer`
configuration through an external init script, builds what those tasks need, and starts `java`
directly with three additions:

- `-Dfabric.addMods=<bridge.jar>`, so Fabric loads the bridge without it being in `mods/` or in
  your dependencies;
- a separate game directory per instance under the user cache
  (`~/.cache/mccode/runs/<project>/<instance>` on Linux), with its own ports, log and screenshots;
- a random token per instance that the bridge requires on every connection.

Your project is never modified: no build file changes, no `run/` directory, nothing in the output
jar. Running `runClient` from the IDE behaves exactly as before. Without the launch properties the
bridge stays inert, so a copy loaded by accident does nothing.

## Requirements

- JDK 21 on `PATH`.
- Gradle: the project's wrapper, `gradle` on `PATH`, or nothing at all, in which case `mccode`
  downloads the version named in `gradle/wrapper/gradle-wrapper.properties`.
- Linux without a display: `xvfb` (`xvfb-run`). Mesa's software renderer is enough; no GPU needed.
- macOS: clients need a logged-in desktop session. Dedicated servers do not.
- Windows: nothing else.

## Setup

### In a mod project

These files go in the project root and are committed. They contain no machine-specific paths.

```
.mcp.json                 MCP server entry for agents
.mccode/Bootstrap.java    starts the pinned mccode release
.mccode/mccode.lock       pinned version and SHA-256 of every release binary
```

The easiest way to add them is `mccode init` (see [Installing the binary](#installing-the-binary)),
which also adds the agent skills, an `AGENTS.md` section and an example test in `.mccode/e2e/smoke.yaml`:

```
cd my-mod
mccode init
```

The `.mcp.json` it writes is:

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

`java` runs `Bootstrap.java` as a single-file program. On first use it downloads the `mccode`
binary for your OS and CPU from the GitHub release pinned in `mccode.lock`, checks its SHA-256,
caches it and runs it. Later starts use the cache. Start your agent from the project root, since
the bootstrap reads `.mccode/mccode.lock` from the working directory.

Any MCP client works the same way: Claude Code, Codex, Gemini CLI, Cursor and others take the same
command and arguments. The file each client reads is listed in [docs/TOOLS.md](docs/TOOLS.md).

### Installing the binary

`mccode` only needs to be on your machine to run `mccode init` or to use the CLI directly.
Download the binary for your platform from the
[releases page](https://github.com/MitosV/McCode/releases), put it on `PATH`, and check the
machine from a mod project:

```
mccode doctor
```

`doctor` checks the project root, Gradle, the Java used by the run task, the display, the bridge
jar, the cache directory and local ports, and prints one `ok`, `warn` or `fail` line for each.
When `mccode` with the pinned version is on `PATH`, the bootstrap uses it instead of downloading.

## Using it from an agent

The agent works with instances. Each `launch` returns an id such as `client-1` or `server-2`.
Every other tool takes that id as `instance` and may omit it when only one live instance can
answer.

A typical check of a change:

```
launch        {"side": "server"}                         -> server-1
launch        {"side": "client", "join": "server-1"}     -> client-1, joins on its own
client_status                                            -> wait for world_loaded: true
command       {"command": "give @a minecraft:diamond 3"}
look          {"yaw": 90, "pitch": 0}
press_key     {"key": "forward", "action": "hold", "hold_ticks": 40}
wait_ticks    {"ticks": 45}
player_state                                             -> position, inventory, health
screenshot    {"inline": true}                           -> PNG saved in the game directory
logs          {"id": "client-1", "contains": "mymod"}
stop          {"id": "client-1"}
stop          {"id": "server-1"}
```

Several projects and several instances can run at the same time; each instance has its own game
directory and ports. Instances outlive the MCP session: `instances` also lists games started by
another session, and `stop` ends them.

| Tool | What it does |
| --- | --- |
| `doctor` | Checks that this machine can launch the project |
| `runs` | Lists the Gradle run tasks found in the project |
| `launch` | Starts a client or a dedicated server and waits until it answers; `join` connects a client to a server instance |
| `instances` | Lists running instances of this project, or of all projects |
| `stop` | Stops an instance and its whole process tree |
| `logs` | Returns the end of an instance log, optionally filtered |
| `command` | Runs a server command and returns its output |
| `client_status` | Window, frame rate, open screen, whether a world is loaded |
| `player_state` | Position, rotation, health, food, game mode, hotbar, target |
| `world_state` | Dimension, time, weather, nearby entities |
| `screen_info` | The open screen and its widgets with their coordinates |
| `press_key` | Presses, releases, taps or holds a key, a key binding or a combination such as `f3+b` |
| `look` | Turns the camera, absolutely or relative to the current view |
| `type_text` | Types into the focused text field |
| `send_chat` | Sends a chat message, or a command with a leading `/` |
| `wait_ticks` | Waits for the client to advance a number of ticks |
| `screenshot` | Captures the client framebuffer to a PNG |
| `ops` | Lists every bridge operation |
| `call` | Calls any bridge operation directly |
| `run_test` | Runs a YAML test script and reports progress step by step |

Every tool returns structured JSON with a declared output schema, so it can be chained from code
(for example Claude Code's code mode) as well as called one at a time. Errors come back as tool
errors with a message that says what to fix. The full reference is in
[docs/TOOLS.md](docs/TOOLS.md).

## Test scripts

Repeatable checks go in YAML files under `.mccode/e2e/`:

```yaml
name: smoke
instances:
  server: {side: server}
  player: {side: client, join: server}
steps:
  - command: {on: server, run: "time set noon"}
  - command: {on: server, run: "gamemode creative @a"}
  - look: {on: player, yaw: 90, pitch: 0}
  - key: {on: player, key: forward, action: hold, hold_ticks: 40}
  - wait: {on: player, ticks: 45}
  - expect: {on: player, op: client.player, path: creative, equals: true}
  - screenshot: {on: player, name: after-walk}
```

The runner validates the whole file before launching anything, starts the instances, waits for
joining clients to load the world, runs the steps in order and stops at the first failure, which
it reports with the end of the failing instance's log. It always stops the instances it started.

From an agent, `run_test {"path": ".mccode/e2e/smoke.yaml"}` reports progress as each step finishes. From
a terminal:

```
mccode test                                   # every .mccode/e2e/**/*.yaml
mccode test .mccode/e2e/smoke.yaml --junit build/e2e.xml
```

Actions, matchers (`equals`, `contains`, `gt`, `wait_for` with a timeout, ...) and the report
format are described in [docs/TEST_SCRIPTS.md](docs/TEST_SCRIPTS.md).

### In CI

The bootstrap passes its arguments through, so a mod's workflow needs no separate install:

```yaml
- uses: actions/setup-java@v5
  with: {distribution: temurin, java-version: '21'}
- run: sudo apt-get update && sudo apt-get install -y xvfb libgl1-mesa-dri
- run: xvfb-run -a java .mccode/Bootstrap.java test --junit build/e2e.xml
```

## Command line

```
mccode [serve]                                       MCP server over stdio (default)
mccode doctor                                        check this machine and project
mccode init [--force]                                install the project files
mccode launch <client|server> [--visible] [--join <id>]
mccode instances [--all]
mccode stop <id>
mccode logs <id> [--lines <n>]
mccode call <id> <op> [--args <json>] [--target <client|server>]
mccode test [FILES...] [--junit <path>] [--keep]
```

Commands that return data print JSON. The project is the Gradle build that contains the current
directory, or `MCCODE_PROJECT` when set.

## Troubleshooting

Start with `mccode doctor`. Then:

| Symptom | Fix |
| --- | --- |
| `launch` fails with `gradle mccodePrepare failed` | The project does not build. Run `./gradlew build` and fix it. |
| `exited during startup` | Read the log lines in the error, or `logs` with `contains: "Exception"`. A mod incompatibility is the usual cause. |
| `no display and xvfb-run is not installed` | Install `xvfb`, or run on a machine with a display. |
| A tool says several instances could answer | Pass `instance` with one of the listed ids. |
| `no_player` | The client is not in a world yet. Wait for `world_loaded`, or launch it with `join`. |
| The bootstrap cannot download | Set `MCCODE_BIN` to a local `mccode` binary, or put the pinned version on `PATH`. |

More cases, every environment variable and the bootstrap resolution order are in
[docs/SETUP.md](docs/SETUP.md).

## Building from source

```
./gradlew build                                        # bridge mod, copied to mcp/resources/bridge.jar
cargo build --release --manifest-path mcp/Cargo.toml   # mccode, with the bridge embedded
```

The bridge jar must be built first because the binary embeds it. Every push builds the bridge and
runs the Rust tests on Linux, macOS and Windows, plus an end-to-end run on Linux. Pushing a
`vX.Y.Z` tag publishes binaries for Linux (x86_64, aarch64), macOS (x86_64, aarch64) and Windows
(x86_64) together with a matching `mccode.lock`.

## License

See [LICENSE](LICENSE).

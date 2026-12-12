# Setup

## Installing into a project

A project cloned from the mod template already carries everything. For any other Gradle mod
project, run in the project root:

```
mccode init [--force]
```

It writes into the project root: the topmost directory holding a Gradle settings file, else the
nearest one holding a build file, else the current directory:

| File | Rule |
| --- | --- |
| `.mccode/Bootstrap.java`, `.mccode/mccode.lock` | written |
| `.claude/skills/mccode-e2e/SKILL.md`, `mccode-script/SKILL.md`, `mccode-debug/SKILL.md` | written |
| `.mccode/e2e/smoke.yaml` | written only when `.mccode/e2e/` holds no `*.yaml` at any depth |
| `.mcp.json` | created, or the `mccode` server added to the `mcpServers` object that is already there; every other key is kept |
| `AGENTS.md` | created with the testing section, or the section appended once to the file that exists |

A file that exists with different content is kept and reported as skipped, unless `--force`
overwrites it: `AGENTS.md` is never overwritten, only appended to, and `.mccode/e2e/` is never touched
when it already has scripts. `init` prints one line per file, `created`, `updated` or `skipped`
with the reason. A `.mcp.json` that is not valid JSON stops the run and is left untouched; the
files installed before it stay in place. The merged `.mcp.json` is rewritten as pretty JSON with
sorted keys.

Commit the installed files: they carry no machine-specific path.

## How the bootstrap finds the binary

`.mcp.json` starts `java .mccode/Bootstrap.java`, a single-file program that runs on any JDK 11 or
newer. It resolves the `mccode` binary in this order and runs it with inherited stdio (stdout is the
MCP channel, so every diagnostic goes to stderr):

1. **`MCCODE_BIN`**: used as is; the lock file, `PATH` and the network are not consulted.
2. **`mccode` on `PATH`**: used when `mccode --version` reports the version pinned in
   `.mccode/mccode.lock`. A different version is reported on stderr and ignored.
3. **Cached release binary**: `<cache>/mccode/bin/<version>/mccode-<triple>`.
4. **Download**: `https://github.com/<repo>/releases/download/v<version>/mccode-<triple>`, verified
   against `sha256.mccode-<triple>` of the lock file. A missing hash is refused, a mismatch deletes
   the download and fails.

`<repo>` is `MCCODE_REPO`, else the `repo` property of the lock, else `MitosV/McCode`. `<triple>` is
`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-apple-darwin`,
`aarch64-apple-darwin` or `x86_64-pc-windows-msvc.exe`; any other OS/arch has no release, so set
`MCCODE_BIN`. `<cache>` is `%LOCALAPPDATA%` on Windows, `~/Library/Caches` on macOS, else
`$XDG_CACHE_HOME` or `~/.cache`.

`Bootstrap.java` reads `.mccode/mccode.lock` from the **working directory**, so the MCP client has
to start the server in the project root.

## Environment variables

| Variable | Read by | Effect |
| --- | --- | --- |
| `MCCODE_BIN` | `Bootstrap.java` | Run this `mccode` executable; skips lock, `PATH` and download |
| `MCCODE_REPO` | `Bootstrap.java` | GitHub repository the release is downloaded from |
| `MCCODE_PROJECT` | `mccode` | Project root to work on, instead of the one holding the working directory |
| `MCCODE_GRADLE` | `mccode` | Gradle executable, instead of the wrapper or `gradle` on `PATH` |
| `MCCODE_BRIDGE_JAR` | `mccode` | Bridge jar to inject, instead of the one embedded in the binary |

The bridge itself is configured only by system properties the launcher sets on the game process
(`mccode.headless`, `mccode.client.port`, `mccode.server.port`, `mccode.token`); there is nothing
to configure in the game.

## What mccode writes, and where

Everything goes under `<cache>/mccode` (`dirs::cache_dir()`, so the same `<cache>` as above), never
into the project:

| Path | Content |
| --- | --- |
| `runs/<project-key>/<instance-id>/` | The game directory of an instance: `mccode.log`, `mccode.args`, `options.txt` or `server.properties`, `eula.txt`, `screenshots/` |
| `instances/<project-key>-<instance-id>.json` | Instance record: ports, pid, paths, bridge token |
| `bridge/bridge-<hash>.jar` | The embedded bridge jar, extracted under the first 12 hex digits of its sha256 |
| `dump-runs.gradle` | The Gradle init script that prints the run tasks |
| `gradle/<distribution>/` | A Gradle distribution downloaded from `gradle-wrapper.properties` |
| `bin/<version>/` | The release binary of the bootstrap |

`project-key` is a short hash of the canonical project root. The project's own build files, `run/`
directory and output jar are never written: the run configuration comes from an external
`--init-script`, the bridge is injected with `-Dfabric.addMods`, and each instance gets its own
`--gameDir`. `run` directories that Gradle itself creates while preparing the tasks are removed
again when they hold nothing.

## `mccode doctor`

`mccode doctor` prints one line per check, `[ok|warn|fail] name: detail`, and exits 1 when a check
fails (`warn` does not fail the run). The `doctor` MCP tool returns the same checks.

| Check | What it means | What to do |
| --- | --- | --- |
| `project_root` | `ok`: the project directory. `fail`: not inside a Gradle project, or `MCCODE_PROJECT` is not a directory | Start the agent in the mod folder, or set `MCCODE_PROJECT` |
| `gradle` | `ok`: the wrapper, `gradle` on `PATH` or `MCCODE_GRADLE`. `warn`: only `gradle/wrapper/gradle-wrapper.properties` is there, so the distribution will be downloaded. `fail`: no Gradle | Add the wrapper, install Gradle, or set `MCCODE_GRADLE` |
| `java` | `ok`: the JDK and the run task that will be used. `warn`: skipped, Gradle is not available. `fail`: the run configs could not be read, or the JDK of `runClient`/`runServer` does not exist | Build the project once; check the Loom and toolchain setup |
| `display` | Linux only. `ok`: `DISPLAY` or `WAYLAND_DISPLAY` is set, or `xvfb-run` is on `PATH`. `fail`: neither | Install xvfb, e.g. `sudo apt install xvfb` |
| `bridge_jar` | `ok`: `embedded (<path>)` or `override (<path>)`. `fail`: the jar cannot be extracted, or `MCCODE_BRIDGE_JAR` does not exist | Fix `MCCODE_BRIDGE_JAR`, or make the cache writable |
| `cache_dir` | `ok`: the cache directory. `fail`: it cannot be created or written | Fix the permissions, or set `XDG_CACHE_HOME` |
| `free_port` | `ok`: a free port on 127.0.0.1. `fail`: no port can be bound | Free ports, then retry |

## Troubleshooting

| Symptom | Cause | Fix |
| --- | --- | --- |
| `mccode bootstrap: cannot read .mccode/mccode.lock` | The server was started outside the project root | Start the agent in the project root, or set `MCCODE_BIN` |
| `mccode bootstrap: no sha256.<asset> in .mccode/mccode.lock` | The lock has no hash for this platform | Use the lock published with the release, or set `MCCODE_BIN` |
| `mccode bootstrap: sha256 mismatch` | The download does not match the lock; it was deleted | Run again; if it persists, set `MCCODE_BIN` to a binary you trust |
| `mccode bootstrap: downloading … returned HTTP 404` | No release asset for the pinned version | Update `.mccode/mccode.lock`, or set `MCCODE_BIN` |
| `mccode bootstrap: no mccode release for <os>/<arch>` | Unsupported platform | Set `MCCODE_BIN` to a `mccode` executable you built |
| `not inside a Gradle project` | The working directory is not in a Gradle project | Run from the mod folder, or set `MCCODE_PROJECT` |
| `no Gradle found for …` | No wrapper, no `gradle` on `PATH` | Add the wrapper, install Gradle, or set `MCCODE_GRADLE` |
| `gradle mccodePrepare failed in …` | The project does not build, or the run tasks cannot be configured | Read the last lines of the Gradle output in the error, fix the build |
| `no runClient task found; available tasks: …` | The project has no such run task | Check the Loom setup; tasks are picked from `:` then `:fabric`, then `:client` / `:server` |
| `no display available … and xvfb-run was not found` | Linux without a display | Install xvfb |
| A client never opens a window on macOS | Clients need a window server | Run the agent from a logged-in GUI session; a dedicated server needs none |
| `<id> exited during startup (<status>)` or `did not open its bridge port … within 180 s` | The game crashed or hung while starting | Read the end of the log in the error, or `logs` of the instance |
| `the integrated server of <id> is not listening` | The client is not in a world | Join a world first (`launch` with `join`, or drive the menus with `screen_info` and `press_key`) |
| `unknown instance id`, `no live instance`, `several live instances` | The id is wrong, dead or ambiguous | List with `instances` and pass `instance` |
| `bridge error no_player` / `no_world` / `no_server` / `no_screen` | The game is not in the state the op needs | Join a world, open a screen, or wait for the client to load |
| `<op> got no answer from the bridge of <id> within 35 s` | The game thread is blocked | Read `logs`; a long command or a frozen tick is the usual cause |
| `bridge error bad_args: ticks maximum 400 (20 seconds)` | `wait_ticks` above 400 | Split the wait into several calls |
| A screenshot is black or missing | The framebuffer is not ready, or the client has no rendering driver | Retry once the client is in a world; on a headless Linux box install Mesa (`libgl1-mesa-dri`) |

---
name: mccode-debug
description: Diagnose mccode launch failures, failing in-game tool calls and failing end-to-end tests using doctor checks, instance logs with a contains filter, the log_tail of a failed run and the usual causes. Use when a launch, a tool call or an e2e script fails, or when the game does not start.
---

# Debugging a launch or a test

## Order

1. `doctor` (tool or `mccode doctor`): one line per check, `[ok|warn|fail] name: detail`, exit
   code 1 when a check fails. Fix every `fail` first.
2. `instances` to see what is running; the record of a dead process is dropped on the next list.
3. `logs` `{ "id": "<id>", "lines": 200, "contains": "Exception" }`: `contains` keeps only the
   matching lines, case-insensitively, before the last ones are taken (60 by default, 500 at most).
4. After a failed `run_test` or `mccode test`: read `failure.message` and `failure.log_tail`, the
   last 30 lines of the log of the instance the failing step ran on. `failure.index` `0` means the
   run never reached the first step: a bad script, a launch that failed, or a client that never
   loaded its world.

## Checks

| Check | A `fail` means | Fix |
| --- | --- | --- |
| `project_root` | the server does not run in a Gradle project | start the agent in the mod folder, or set `MCCODE_PROJECT` |
| `gradle` | no wrapper and no `gradle` | add the wrapper, install Gradle, or set `MCCODE_GRADLE`; a `warn` means the distribution will be downloaded |
| `java` | the run config or its JDK is missing | build the project once, then check the Loom setup |
| `display` | Linux without `DISPLAY`/`WAYLAND_DISPLAY` and no `xvfb-run` | install xvfb |
| `bridge_jar` | the jar cannot be extracted, or `MCCODE_BRIDGE_JAR` is wrong | fix the path, or make the cache writable |
| `cache_dir` | the user cache is not writable | fix the permissions, or set `XDG_CACHE_HOME` |
| `free_port` | no free port on 127.0.0.1 | free ports, then retry |

## Usual causes of a failed tool call

- `unknown instance id`, `no live instance`, `several live instances`: pass the `instance` of a
  live instance from `instances`.
- `the integrated server of <id> is not listening`: the client is not in a world; join one first.
- `bridge error no_player`, `no_world`, `no_server`: the game is not in the state the op needs.
- `<op> got no answer from the bridge within 35 s`: the game thread is blocked; read the log.
- `ticks maximum 400`: split a long `wait_ticks` into several calls.
- `<id> exited during startup` or `did not open its bridge port within 180 s`: the game crashed or
  hung while starting; the error carries the end of its log.
- A script that fails validation: the message names the step and the offending key, and nothing
  was launched.
- `gradle mccodePrepare failed`: the project does not build, or it has no `runClient`/`runServer`
  task; the error carries the last lines of the Gradle output.

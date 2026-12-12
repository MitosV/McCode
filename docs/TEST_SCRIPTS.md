# Test scripts

A YAML script launches instances of the project, drives them through their bridge and
checks what came back. The whole file is validated before anything is launched; a bad
script never starts a game.

```yaml
name: smoke               # test name; prefixes the screenshot files
timeout: 300              # seconds for the whole test (default 300)
keep: false               # keep the instances running after the test (default false)
instances:                # alias -> spec, launched in the order they are written
  server: {side: server}
  player: {side: client, join: server, headless: true}
steps:                    # each step is a map with exactly one action plus an optional `name`
  - command: {on: server, run: "time set noon"}
  - name: aim
    look: {on: player, yaw: 90, pitch: 0}
```

## Instances

| Key | Meaning |
| --- | --- |
| `side` | `client` or `server`; required |
| `join` | alias of a **server** instance declared before this one; the client joins it right after start |
| `headless` | hidden client window (default `true`; a server is always headless) |

Before the first step the runner waits for every client that joins a server to report
`world_loaded=true` (60 s).

## Actions

Every action takes `on`, the alias it runs on. Without `on` it uses the only instance that
can serve it: the only client for client actions, the only dedicated server for server
actions (the only client when the script declares no server). Anything else is an error.

| Action | Fields | Bridge |
| --- | --- | --- |
| `command` | `run` (without the leading slash), `expect_contains` | server |
| `look` | `yaw`, `pitch` (degrees), `relative` (shifts instead of absolute) | client |
| `key` | `key`, `action` (`tap`, `press`, `release`, `hold`), `hold_ticks` | client |
| `type` | `text` | client |
| `chat` | `message` (a leading `/` sends a command) | client |
| `wait` | `ticks` (on a client) **or** `seconds` (no instance) | client |
| `wait_for` | `op`, `path`, matcher, `timeout` (default 30 s) | by op |
| `expect` | `op`, `path`, matcher | by op |
| `screenshot` | `name` | client |
| `call` | `op`, `args`, `target` (`client` or `server`), `save_as` | `target` |

- `command` runs on the dedicated server of the alias, or on the integrated server of a
  client. With `expect_contains` the step fails unless a line the command printed holds
  the text.
- `wait_for` polls every 500 ms until the matcher holds or the timeout passes; `expect`
  checks once.
- `screenshot` writes `<game_dir>/screenshots/<test name>-<step name>.png`, the step
  index when the step has no name.
- `call` runs any op the bridge answers; `save_as` names its result, and the name is
  reported in the detail of the step.

`path` is dot notation into the result of the op: `block_pos.x`, `hotbar.0.empty`. Without
a path the matcher looks at the whole result.

## Matchers

`expect` and `wait_for` take exactly one of:

| Matcher | Holds when |
| --- | --- |
| `equals` | the value equals the given one (numbers compare by value) |
| `not_equals` | the value differs, or the path holds no value |
| `contains` | a string: the value, or one of its items, holds the text; a list: the value holds every item |
| `gt`, `lt` | both sides are numbers and the value is greater, or smaller |
| `exists` | `true`: the path resolves; `false`: it does not |

## Result

```json
{
  "name": "smoke",
  "passed": false,
  "duration_ms": 41234,
  "steps": [
    {"index": 1, "name": null, "action": "command", "passed": true, "duration_ms": 31, "detail": "ran `time set noon`"}
  ],
  "failure": {"index": 4, "message": "creative equals true: got false", "log_tail": "..."}
}
```

`index` counts from 1; `0` means the run failed before the first step (a bad script, a
launch that failed, a client that never loaded its world). `log_tail` holds the last 30
lines of the log of the failing instance. The run stops at the first failing step and
stops the instances it started, unless `keep` is true; also after a failure or a timeout.

## CLI

```
mccode test [FILES...] [--junit <path>] [--keep]
```

Without files it runs every `.mccode/e2e/**/*.yaml` of the project. It prints one line per step
as it finishes, a summary per file and the log of a failed instance; `--junit` writes a
JUnit XML report (one `testsuite` per file, one `testcase` per step) and `--keep` leaves
the instances running. The exit code is 1 when any test failed.

```
.mccode/e2e/smoke.yaml
  ok   1 command (31 ms)
  FAIL 2 expect: creative equals true: got false
FAIL .mccode/e2e/smoke.yaml (smoke): 1/2 steps in 41234 ms
```

## MCP

`run_test` takes exactly one of `path` (relative to the project root) and `yaml` (the
script itself) and answers with the result above. Every step is sent as it finishes:

- a progress notification, when the request carried a `progressToken`: `progress` is the
  number of steps done, `total` the number of steps and `message`
  `step N/M <action> <name>: ok|FAIL ...`;
- a logging notification of level `info` with the same message and the fields of the step.

---
name: mccode-script
description: Write and run YAML end-to-end test scripts for a Minecraft mod with mccode, the .mccode/e2e/*.yaml format, its matchers, the run_test MCP tool and the `mccode test` CLI with JUnit output. Use when asked to add an automated in-game test, to turn a manual verification into a script, or to run the e2e suite of a project.
---

# End-to-end test scripts

A script launches instances of the project, drives them through the bridge and checks what came
back. The whole file is validated before anything is launched: a bad script never starts a game.

## Format

```yaml
name: smoke               # prefixes the screenshot files
timeout: 300              # seconds for the whole test (default 300)
keep: false               # keep the instances after the test (default false)
instances:                # alias -> spec, launched in the order they are written
  server: {side: server}
  player: {side: client, join: server, headless: true}
steps:                    # one action per step, plus an optional `name`
  - command: {on: server, run: "time set noon"}
  - name: aim
    look: {on: player, yaw: 90, pitch: 0}
```

Instances take `side` (`client` or `server`), `join` (alias of a server declared before it) and
`headless` (default `true`; a server is always headless). A client that joins a server must report
`world_loaded` within 60 s, or the run fails before the first step.

Actions, each with `on`; omit `on` when exactly one instance can serve the action:

| Action | Fields |
| --- | --- |
| `command` | `run` (no leading slash), `expect_contains` |
| `look` | `yaw`, `pitch` (degrees), `relative` |
| `key` | `key` (or a combination such as `f3+b`), `action` (`tap`, `press`, `release`, `hold`), `hold_ticks` |
| `type` | `text` |
| `chat` | `message` (a leading `/` sends a command) |
| `wait` | `ticks` (on a client) or `seconds` (no instance) |
| `wait_for` | `op`, `path`, one matcher, `timeout` (default 30 s) |
| `expect` | `op`, `path`, one matcher |
| `screenshot` | `name` |
| `call` | `op`, `args`, `target` (`client` or `server`), `save_as` |

`path` is dot notation into the result of the op (`block_pos.x`, `hotbar.0.empty`); without a path
the matcher looks at the whole result. `wait_for` polls every 500 ms, `expect` checks once.
`screenshot` writes `<game_dir>/screenshots/<test name>-<step name>.png`.

Matchers, exactly one per `expect` or `wait_for`: `equals` (numbers compare by value),
`not_equals`, `contains` (a text in a string or in one item of a list; a list of values that must
all be present), `gt`, `lt`, `exists` (`true` or `false`).

## Running

- MCP: `run_test` takes exactly one of `path` (relative to the project root) and `yaml` (the
  script itself). Every step arrives as a progress and a log notification. The answer is
  `{name, passed, duration_ms, steps: [{index, name, action, passed, duration_ms, detail, screenshot?}], failure?}`.
- CLI: `mccode test [FILES...] [--junit <path>] [--keep]` runs the given files, or every
  `.mccode/e2e/**/*.yaml` of the project, prints one line per step and exits 1 when a test failed.
  `--junit` writes one `testsuite` per file and one `testcase` per step.

The run stops at the first failing step and stops the instances it started, also after a failure
or a timeout, unless `keep` is true. `failure.index` is `0` when the run failed before the first
step; `failure.log_tail` holds the last 30 lines of the log of the failing instance.

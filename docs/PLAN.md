# McCode implementation plan

Rust MCP server + Fabric bridge mod for end-to-end testing of Minecraft mods on Windows, Linux and macOS.

## Hard requirements
- **Zero trace**: nothing of McCode in the tested project's build files, `run/` directory or output jar. A manual `runClient` from the IDE must work unchanged.
- **Template-ready**: cloning the mod template is the whole setup. No per-machine paths, no env vars, no manual installs beyond the JDK every mod developer already has.
- **Parallel instances**: N clients and N servers per project, across several projects at once.
- Works as standard MCP for any agent and is fully usable from Claude Code code mode.

## Validated (proof of concept, 2026-12-10)
1. An external Gradle init script (`--init-script`, `--no-configuration-cache`) dumps every `run*` JavaExec task: main class, JVM args, classpath, working dir. No project changes; works for multi-module projects because it reads the project's own run configs.
2. Launching `java` directly with those args plus `-Dfabric.addMods=<bridge.jar>` and `--gameDir <isolated dir>` loads the bridge and opens its socket in ~8 s, headless. Project `run/` untouched, output jar clean, no Gradle daemon held per instance.
3. Loom's `@argFile` only holds `-classpath`; it is dropped and the classpath passed through our own argfile (required on Windows: 32K command-line limit).

## Architecture
```
agent ──MCP stdio──▶ mccode (Rust, one process per agent session)
                        ├─ discovery: Gradle init script → run configs (cached by build-file hash)
                        ├─ instances: client-1, server-1, ... each with own gameDir, dynamic port, process tree
                        └─ ws ──▶ bridge mod (injected with fabric.addMods, never written to the project)
```
- Bridge jar is embedded in the binary (`include_bytes!`) and extracted to the user cache by content hash.
- Bridge config comes only from system properties set by the launcher (port 0 → real port reported back through the instance record).
- Per-instance gameDir: `<cache>/mccode/runs/<project-hash>/<instance-id>/`.
- Instance records in the user cache let any session list/stop instances started by another one.

## Cross-platform
| Concern | Linux | macOS | Windows |
|---|---|---|---|
| Kill process tree | process group | process group | Job Object |
| Classpath separator / argfile | `:` | `:` | `;` + mandatory argfile |
| GLFW main thread |: | `-XstartOnFirstThread` (inherited from Loom args) |; |
| Headless client | hidden window; Xvfb when no display; Mesa llvmpipe without GPU | hidden window, needs a logged-in GUI session | hidden window; Mesa llvmpipe without GPU |
| Dedicated server | always headless | always headless | always headless |

## Template bootstrap
`.mcp.json` (committed, no paths): `{"mcpServers":{"mccode":{"command":"java","args":["-Xmx32m","-XX:+UseSerialGC","-XX:TieredStopAtLevel=1",".mccode/Bootstrap.java"]}}}`.
`Bootstrap.java` is a single-file Java program (runs on any JDK 11+): picks the release binary for the OS/arch, downloads it once to the user cache, verifies its SHA-256 and runs it with inherited stdio. `mccode init` copies the same files into an existing project.

## Phases
Status (2026-12-11): phases 1-4, 6 and 7 done and verified on Linux against real Minecraft (Fabric Loom and Architectury Loom projects). Phase 5 workflows are written but have not run on GitHub; Windows and macOS are compile-checked only until they do.

1. **Core**: Rust crate (`rmcp`), discovery, launcher, instance registry, bridge protocol client, `mccode doctor` (JDK, display, GPU/Mesa, ports, clean-jar check). Verify rmcp supports structured output, output schemas and progress notifications before committing to it.
2. **Bridge**: port McpMinecraft's mod into this repo: sysprop-only config, port 0, instance id, renamed ops, no fabric-api.
3. **Tools**: instances (launch/stop/list/kill/logs), server (command with captured output, world, players), client (input, look/walk_to, GUI, screenshot to file + optional inline image), connect client↔server, wait/assert helpers. Small stable JSON results with `structuredContent` + `outputSchema`, fixed error codes.
4. **Test scripts**: YAML steps (`launch`, `run`, `press`, `look`, `wait`, `expect`, `screenshot`), streamed per-step progress over MCP; `mccode test .mccode/e2e/*.yaml` CLI with JUnit output for CI.
5. **Release**: GitHub Actions matrix (linux x64/arm64, macOS arm64/x64, windows x64), bridge jar built first and embedded, checksums published; headless smoke test on Linux CI.
6. **Docs and skills**: README, AGENTS reference, tool reference (technical English); skills: `mccode-e2e`, `mccode-script`, `mccode-debug`.
7. **Template**: apply bootstrap, skills, AGENTS testing section and `.mccode/e2e/smoke.yaml` to `../McTemplate`.

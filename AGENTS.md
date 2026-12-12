# McCode

Modern MCP server and Fabric bridge mod for end-to-end testing of Minecraft mods: headless instances, parallel multi-project support, a simple and reliable setup, server-side command execution, local player control, screenshots, real-time test scripts, headless-OS support, full Claude Code code mode and standard MCP compatibility, and specialized agent skills. All documentation is in technical English. Build/tests: `./gradlew build` (bridge mod) and `cargo test --manifest-path mcp/Cargo.toml` (MCP server).

## Code rules
- Comments: minimal, only for the non-obvious why. Technical English. No meta-comments ("added", "changed", "fixed", "as requested", "new").
- Always import types; never use fully qualified names inline (`Logging.log()`, not `com.dev.Logging.log()`).
- Use `var` (or the language's local type inference) for local variables.
- Follow the existing structure, naming and conventions of the codebase.
- The project build/tests must pass after every change.

## Git
- Commit messages in technical English, imperative mood (`Add retry to upload client`).
- Never add `Co-Authored-By` or any AI attribution to commits or PRs.

## Minecraft
Minecraft 1.21.1, Fabric Loader 0.20.1, Java 21. Mappings: **Yarn 1.21.1+build.3** only; never use another mapping set or intermediary names (`class_1234`, `method_5678`).
- Never guess MC/loader/library names. Verify against real sources: the `mc-knowledge` MCP (`search_docs`, `locate_minecraft_source`), the Loom-generated sources (`./gradlew genSources`) or the dependency sources jars in the Gradle cache.
- Prefer the loader API's events and registries; use a mixin only when no event exists, with the narrowest injection point.

## Structure
Single module. Client-only code lives in `com.mitosv.mccode.client` and is only reachable from the client entrypoint.

## Testing
Test in-game with this repo's own `mccode` MCP server (`.mcp.json` points at `mcp/target/release/mccode`; rebuild it after bridge or server changes): `launch`, `command`, `press_key`/`look`, then verify with `player_state`, `screenshot` and `logs`; `stop` every instance. Regression check: `mcp/target/release/mccode test .mccode/e2e/smoke.yaml`. Tool reference: `docs/TOOLS.md`.

## MCP server (Rust, `mcp/`)
- Rust 2024 edition, `rmcp` for MCP, `tokio` async. Must build and behave the same on Windows, Linux and macOS: no shell scripts, use `std::path` and platform `cfg` blocks where behavior differs.
- Shared types live in `mcp/src/model.rs`; cache paths in `mcp/src/paths.rs`. Never write inside the tested project: everything goes under `paths::cache_dir()`.
- Errors: `anyhow` with messages that tell the user what to fix. No `unwrap()` outside tests.
- Unit tests in the same file (`#[cfg(test)] mod tests`); no network or Minecraft in unit tests.
- Design reference: `docs/PLAN.md`.

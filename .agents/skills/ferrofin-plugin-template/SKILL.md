---
name: ferrofin-plugin-template
description: >-
  Guides development, building, testing, and releasing of Ferrofin WASM plugins
  following the ferrofin-plugin-template structure, sandbox model, WIT contract
  (ferrofin:plugin@0.5.0), and GitHub Pages manifest publishing flow. Use whenever
  editing plugin exports, Cargo.toml metadata, config pages, outbound HTTP calls,
  WIT contract files, or release workflows in this repository.
---

# Ferrofin WASM Plugin Template Guide

This repository follows the `ferrofin-plugin-template` skeleton for building a
sandboxed WebAssembly component (`wasm32-wasip2`) loaded by Ferrofin from
`{data_dir}/plugins/`.

## Repository Layout & Single Source of Truth

- `Cargo.toml`:
  - Must use `crate-type = ["cdylib"]` under `[lib]`.
  - `[package.metadata.ferrofin]` defines `guid`, `name`, `description`, `owner`, `category`, and `egress`.
  - `version` must be semver `MAJOR.MINOR.PATCH` (triggers automated releases on `main`).
- `build.rs`:
  - Reads `[package.metadata.ferrofin]` at compile time and emits `FERROFIN_PLUGIN_GUID`, `FERROFIN_PLUGIN_NAME`, `FERROFIN_PLUGIN_DESCRIPTION`, and `FERROFIN_PLUGIN_EGRESS`.
  - **Rule**: `src/lib.rs` must read identity (`descriptor()`) and egress (`declared_egress()`) from `env!("FERROFIN_PLUGIN_*")` rather than duplicating literals, so runtime identity never drifts from `manifest.json` (Ferrofin rejects mismatches at install time).
- `rust-toolchain.toml`:
  - Pins the Rust channel (`1.100.0`) and `targets = ["wasm32-wasip2"]`.
- `wit/ferrofin-plugin.wit`:
  - Contract `package ferrofin:plugin@0.5.0;`. The server refuses components built against a different contract version. To target a newer server, copy its `wit/ferrofin-plugin.wit` here and rebuild.
- `build.sh`:
  - Runs `cargo build --release --target wasm32-wasip2` and copies the `.wasm` into `dist/`.
- `.github/workflows/ci.yml` & `.github/workflows/release.yml` + `scripts/gen-manifest.sh`:
  - Actions are SHA-pinned. Bumping `version` in `Cargo.toml` and merging to `main` builds the `.wasm`, creates `vX.Y.Z` GitHub Release, regenerates `site/manifest.json` (URL, MD5 `checksum`, SHA-256 `sha256`, `targetAbi`), and deploys to `gh-pages`.
  - Repository URL for Ferrofin Dashboard (`Plugins -> Repositories`): `https://<owner>.github.io/<repo>/manifest.json`.

## Sandbox Security Boundary

Plugins run inside Ferrofin's WASM sandbox with **no filesystem** and **no sockets**.

- **Never add crates** that open sockets, spawn processes, or access the filesystem — they will fail to link or fail at runtime on `wasm32-wasip2`.
- All effects must go through `ferrofin::plugin::host`:
  - `log(level, message)` — server tracing log.
  - `get_config()` — reads persisted plugin config JSON (`{}` until saved).
  - `http_fetch(request)` — host-mediated HTTP/HTTPS only. Private/LAN/loopback hosts are denied by default unless the server operator sets `FERROFIN_WASM_PRIVATE_HTTP_ALLOW`. Public hosts must match `declared_egress()` (or `["*"]` when user-configured).
  - `query_items(query)` — read-only library projection (<= 1000 rows per call).
  - `get_state(key)` / `set_state(key, value)` — plugin-scoped K/V store (not visible in admin config).
  - `next_up(user_id, limit)` — user's next-episodes queue.
  - `write_media_segments(item_id, segments)` — persist plugin-scoped media segments.
- **Anonymous HTTP surface**: `handle_request(req)` handles `/Plugins/{guid}/web/*` and can be reached without auth. Always check `req.is_admin` / `req.is_authenticated` before performing privileged actions (such as `/test`).
- **Config pages trust model**: `config_pages()` serves HTML/JS that executes in the admin's browser with the admin's session using `ApiClient.getPluginConfiguration` and `ApiClient.updatePluginConfiguration`. Keep `web_transforms()` empty unless client-side injection into every user's browser is strictly required.

## `Guest` Trait Exports (`src/lib.rs`)

Implement `Guest` and `export!(Component)` via `wit_bindgen::generate!({ path: "wit", world: "plugin" })`:

- `descriptor()` — required; reads `FERROFIN_PLUGIN_GUID`, `FERROFIN_PLUGIN_NAME`, `CARGO_PKG_VERSION`, `FERROFIN_PLUGIN_DESCRIPTION`.
- `default_config()` — seed JSON on first install (`"{}"` if unused).
- `config_pages()` — dashboard settings HTML/JS (`vec![]` lets Ferrofin synthesize a generic JSON editor).
- `declared_egress()` — allowed outbound hosts (`["*"]` or explicit host list).
- `web_transforms()` — served `/web` patches (`vec![]` if unused).
- `handle_request(req)` — custom `/Plugins/{guid}/web/*` endpoints (`404` if unused).
- `tasks()` / `run_task(id)` — scheduled/on-demand tasks (`vec![]` if unused).
- `on_event(name, json)` — domain events (`LibraryChanged`, `PlaybackStart`, etc.).
- `provider_info()`, `remote_images()`, `scan_targets()`, `scan_media()`, `metadata_lookup()` — library scanner/provider hooks (return empty/`None`/`Ok(())` when unused).

## Development & Verification Loop

1. Run unit tests on the host target (since `.cargo` / `rust-toolchain.toml` targets `wasm32-wasip2`, pass `--target` explicitly on Windows/Linux/macOS):
   ```sh
   cargo test --target x86_64-pc-windows-msvc   # or x86_64-unknown-linux-gnu / aarch64-apple-darwin
   ```
2. Build the WASM component:
   ```sh
   cargo build --release --target wasm32-wasip2
   ```
   (Or run `./build.sh` on bash/macOS/Linux; on Windows copy `target/wasm32-wasip2/release/*.wasm` to `dist/`.)
3. Install manually for local testing:
   Copy `dist/*.wasm` into `{ferrofin_data_dir}/plugins/`, restart Ferrofin, and enable the plugin under **Dashboard -> Plugins**.
4. Verify before committing:
   - `[package.metadata.ferrofin]` in `Cargo.toml` matches runtime identity via `build.rs`.
   - Both `cargo test --target <host>` and `cargo build --release --target wasm32-wasip2` pass cleanly.
   - `wit/ferrofin-plugin.wit` matches the target server ABI (`ferrofin:plugin@0.5.0`).


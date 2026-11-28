# Ferrofin Webhook

A sandboxed WASM replacement for `jellyfin-plugin-webhook` for the Ferrofin media server, built on the `ferrofin-plugin-template` (`ferrofin:plugin@0.5.0`).

## Build & Test

Requires [rustup](https://rustup.rs/). `rust-toolchain.toml` pins the Rust channel and automatically installs the `wasm32-wasip2` target on first build.

```sh
# Run unit tests on your host target
cargo test --target x86_64-unknown-linux-gnu   # or x86_64-pc-windows-msvc

# Build the release WASM component into dist/
./build.sh
```

### Manual install (dev / air-gapped)

1. Copy `dist/ferrofin_plugin_webhook.wasm` into `{ferrofin_data_dir}/plugins/`.
2. Restart the Ferrofin server.
3. Enable and configure under **Dashboard → Plugins → Webhook**.

### Release & repository install

Bump `version` in `Cargo.toml` (semver `MAJOR.MINOR.PATCH`) and merge to `main`. The GitHub Actions release workflow builds the `.wasm`, publishes a `vX.Y.Z` GitHub Release, regenerates `site/manifest.json`, and deploys it to `gh-pages`:

```text
https://<owner>.github.io/<repo>/manifest.json
```

Identity (`guid`, `name`, `description`) and `egress` live in `[package.metadata.ferrofin]` inside `Cargo.toml` and are compiled into `src/lib.rs` via `build.rs`, keeping the runtime descriptor aligned with `manifest.json`.

## Configuration (Dashboard → Plugins → Webhook → Settings)

Focused release support for **Discord**, **Telegram**, and **Generic HTTP** webhooks (additional legacy backends remain supported in `src/lib.rs` if present in existing configs):

- **Discord**: Accepts either a full Discord webhook JSON payload (with `embeds`, `author`, `thumbnail`, `footer`, `color`, etc.) or plain text (auto-wrapped in an embed). String/hex `color` values are coerced to Discord integer colors and empty/non-HTTP URL fields are omitted automatically.
- **Telegram**: Sends via Bot API `sendMessage` with configurable `parse_mode` (`Plain text`, `HTML`, `Markdown`, `MarkdownV2`).
- **Generic HTTP**: Sends custom JSON or plain-text bodies with configurable headers, or `send_all_properties` JSON.
- **Per-event templates**: Set a default Handlebars template and optionally override per event (e.g., separate templates for `PlaybackStart` and `PlaybackStop`).

### Handlebars support

- `{{Var}}` / `{{{Var}}}` — JSON-escaped automatically inside JSON templates (`Discord` / `Generic` payloads starting with `{` or `[`), HTML-escaped when Telegram `parse_mode` is `HTML`, and raw in plain-text mode.
- Blocks & helpers: `{{#if_equals a b}}`, `{{#if_not_equals a b}}`, `{{#if_exist a}}`, `{{#if a}}`, `{{#unless a}}`, `{{else if ...}}`, unquoted `true`/`false`/numbers, `{{~ ... ~}}` whitespace control, `{{!-- ... --}}` comments, `url_encode`, `json_encode`, `html_encode`, `link_to`.
- Common variables: `NotificationType`, `Verb`, `Username`, `NotificationUsername`, `UserId`, `Name`, `ItemType`, `ItemId`, `Year`, `Overview`, `SeriesName`, `SeasonNumber00`, `EpisodeNumber00`, `PlaybackPosition`, `RunTime`, `PlayedToCompletion`, `DeviceName`, `ClientName`, `ServerName`, `ServerUrl`, `ServerId`, `AvatarUrl`, `MentionType`, `EmbedColor`, `Timestamp`.

## Security notes

- `declared_egress` uses `["*"]` from `Cargo.toml` for user-configured webhook URLs (the host logs a warning at load). Build with `--features strict-egress` to restrict egress to hosted services only.
- LAN/private webhook targets require `FERROFIN_WASM_PRIVATE_HTTP_ALLOW` on the Ferrofin server.
- `POST /Plugins/{id}/web/test` is in the anonymous-reachable plugin URL space and enforces `req.is_admin`.
- `web_transforms()` is empty: nothing is injected into users' browsers.

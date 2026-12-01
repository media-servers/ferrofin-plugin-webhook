# Ferrofin Webhook Plugin

A sandboxed WebAssembly (`wasm32-wasip2`) notification plugin for the [Ferrofin](https://github.com/mangoleaf/ferrofin) media server, built against `ferrofin:plugin@0.5.0`.

Send playback, library, user, and server notifications to **Discord**, **Telegram**, **Slack**, **ntfy**, **Gotify**, **Pushover**, **Pushbullet**, or any **Generic HTTP** webhook — with per-event colors, custom Handlebars templates, and an interactive Live Preview in the Ferrofin dashboard.

## Features

- **8 Notification Services**:
  - **Discord**: Full JSON embed payloads or plain text (auto-wrapped in an embed), per-event embed colors, `@everyone`/`@here` mentions, custom bot username/avatar, and automatic URL/color cleanup.
  - **Telegram**: Bot API `sendMessage` with `Plain text`, `HTML`, `Markdown`, or `MarkdownV2` formatting.
  - **Slack**: Webhook payloads with optional per-event colored attachments, bot username/icon, and `mrkdwn` support.
  - **ntfy**, **Gotify**, **Pushover**, **Pushbullet**, and **Generic HTTP** (custom headers, raw JSON body, or send-all-properties mode).
- **Per-Event Colors & Templates**: Configure separate embed colors and Handlebars templates for each notification type (`PlaybackStart`, `PlaybackStop`, `ItemAdded`, etc.) or fall back to a default template.
- **Dashboard Live Preview**: Real-time visual preview in **Settings** with Discord Markdown rendering, sanitized Telegram HTML preview, Slack `mrkdwn` preview, and push card previews.
- **Automatic Metadata Enrichment (No API Key Needed)**:
  - Parses `SeasonNumber` / `EpisodeNumber` (`S01E02`, `1x02`) from media file paths when omitted by the host projection.
  - Automatically fetches `Overview` from **TVMaze** (for series/episodes) and **Wikipedia** (for movies), cached in plugin state.
- **Public + Local URLs**: Configure `Server URL` for public/artwork URLs (`{{ServerUrl}}`) and `Local URL` for clickable redirect links (`{{LocalUrl}}`).

## Installation

### Option 1: Ferrofin Plugin Repository (Recommended)

1. In Ferrofin, open **Dashboard → Plugins → Repositories** and add:
   ```text
   https://media-servers.github.io/ferrofin-plugin-webhook/manifest.json
   ```
2. Open **Dashboard → Plugins → Catalog**, select **Webhook**, and click **Install**.
3. Restart Ferrofin, then enable and configure **Webhook** under **Dashboard → Plugins**.

### Option 2: Manual Install

1. Download `ferrofin_plugin_webhook.wasm` from [Releases](https://github.com/media-servers/ferrofin-plugin-webhook/releases) (or build from source with `./build.sh`).
2. Copy it into `{ferrofin_data_dir}/plugins/` named by the plugin GUID so Catalog updates continue to work:
   ```sh
   cp dist/ferrofin_plugin_webhook.wasm {ferrofin_data_dir}/plugins/228e29dd-d211-401c-ab76-372c81280e25.wasm
   ```
3. Restart Ferrofin and enable **Webhook** under **Dashboard → Plugins**.

## Configuration

Open **Dashboard → Plugins → Webhook → Settings**:

- **Server Name** (`{{ServerName}}`): Display name used in embed footers and messages.
- **Server URL** (`{{ServerUrl}}`): Base URL (no trailing slash) used for artwork/avatar image URLs.
- **Local URL** (`{{LocalUrl}}` / `{{LinkUrl}}`): Base URL used for clickable links in messages (falls back to `Server URL` when left blank).
- **Destinations**: Add one or more Discord, Telegram, Generic HTTP, Slack, ntfy, Gotify, Pushover, or Pushbullet destinations, pick events, customize per-event colors/templates, and click **Send Test** (no save required) or **Save Settings**.

### Handlebars Templates

- **Escaping modes**:
  - **JSON templates** (Discord/Slack/Generic templates starting with `{` or `[`): `{{Var}}` and `{{{Var}}}` are automatically JSON-string-escaped so quotes and newlines in titles or `Overview` always produce valid JSON.
  - **Telegram `HTML` mode**: `{{Var}}` HTML-escapes while `{{{Var}}}` inserts raw text.
  - **Plain-text / Markdown modes**: variables are rendered without HTML entity escaping.
- **Conditionals & Helpers**:
  - `{{#if_equals A B}}...{{else}}...{{/if_equals}}`, `{{#if_not_equals A B}}...{{/if_not_equals}}`, `{{#if_exist Var}}...{{/if_exist}}`, `{{#if Var}}...{{/if}}`, `{{#unless Var}}...{{/unless}}`, `{{else if_equals ...}}`
  - Unquoted literals (`true`, `false`, numbers), whitespace control (`{{~ ... ~}}`), and comments (`{{!-- ... --}}`)
  - Helpers: `{{url_encode X}}`, `{{json_encode X}}`, `{{html_encode X}}`, `{{link_to Url Text}}`
- **Common Variables**:
  `NotificationType`, `Verb`, `Username`, `NotificationUsername`, `UserId`, `Name`, `ItemType`, `ItemId`, `Year`, `Overview`, `SeriesName`, `SeasonNumber`, `SeasonNumber00`, `EpisodeNumber`, `EpisodeNumber00`, `PlaybackPosition`, `RunTime`, `PlayedToCompletion`, `DeviceName`, `ClientName`, `ServerName`, `ServerUrl`, `LocalUrl`, `ServerId`, `AvatarUrl`, `MentionType`, `EmbedColor`, `EmbedColorHex`, `Timestamp`.

## Development & Building

Requires [rustup](https://rustup.rs/). `rust-toolchain.toml` pins the Rust toolchain and `wasm32-wasip2` target.

```sh
# Run unit tests on your host target
cargo test --target x86_64-unknown-linux-gnu   # or x86_64-pc-windows-msvc

# Build the release WASM component into dist/
./build.sh
```

### Releasing

1. Bump `version` in `Cargo.toml` (semver `MAJOR.MINOR.PATCH`) and merge/push to `main`.
2. `.github/workflows/release.yml` automatically builds `dist/ferrofin_plugin_webhook.wasm`, creates a `vX.Y.Z` GitHub Release, regenerates `site/manifest.json` via `scripts/gen-manifest.sh`, and deploys it to `gh-pages`.

## Security & Sandbox

- Runs inside Ferrofin's WASM sandbox with **no filesystem** and **no raw sockets**; all outbound requests go through `host::http_fetch`.
- `declared_egress` uses `["*"]` from `Cargo.toml` because webhook URLs are user-configured (build with `--features strict-egress` to pin hosted providers only).
- Private/LAN webhook targets (such as local Gotify, ntfy, or self-hosted endpoints) require `FERROFIN_WASM_PRIVATE_HTTP_ALLOW` on the Ferrofin server.
- Plugin web routes (`/Plugins/{id}/web/test` and `/web/sync`) enforce `req.is_admin`.
- `web_transforms()` returns an empty list (no JavaScript is injected into user playback sessions).

//! Ferrofin Webhook — a sandboxed WASM replacement for jellyfin-plugin-webhook.
//!
//! Destinations: generic, discord, slack, telegram, gotify, pushbullet, pushover, ntfy.
//! (SMTP is impossible in the sandbox: plugins have no sockets. Use an HTTP mail
//! API through the `generic` destination instead.)
//!
//! COMPILE NOTES (I could not build this; see README):
//!  * If the template's `src/lib.rs` has a different `wit_bindgen::generate!` /
//!    `export!` header than below, keep the template's header.
//!  * Calls into `host::*` are wrapped in the small functions right below the
//!    imports. If rustc says "expected `&X`, found `X`" (or the reverse), change
//!    only those wrappers.

mod template;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use template::{format_utc, pad_num, render, render_json, render_plain, ticks_to_hms, Vars};

wit_bindgen::generate!({
    path: "wit",
    world: "plugin",
});

use ferrofin::plugin::host;
// `generate!` already defines the types the world itself `use`s (ConfigPage, ImageCandidate,
// ItemSummary, MetadataResult, PluginDescriptor, PluginRequest, PluginResponse,
// ProviderDescriptor, TaskDescriptor, WebTransform) at the crate root, so only import the rest.
use ferrofin::plugin::types::{HttpRequest, HttpResponse, ItemQuery, LogLevel};

/// Compiled from `[package.metadata.ferrofin]` in Cargo.toml via build.rs.
const PLUGIN_ID: &str = env!("FERROFIN_PLUGIN_GUID");
const MAX_LIBRARY_ITEMS_PER_EVENT: usize = 25;

// ------------------------------------------------------- host wrappers

#[cfg(target_arch = "wasm32")]
fn log(level: LogLevel, msg: &str) {
    host::log(level, msg);
}
#[cfg(not(target_arch = "wasm32"))]
fn log(_level: LogLevel, _msg: &str) {}

#[cfg(target_arch = "wasm32")]
fn fetch(req: HttpRequest) -> Result<HttpResponse, String> {
    host::http_fetch(&req)
}
#[cfg(not(target_arch = "wasm32"))]
fn fetch(_req: HttpRequest) -> Result<HttpResponse, String> {
    Err("http_fetch unavailable outside wasm32".into())
}

#[cfg(target_arch = "wasm32")]
fn query(q: ItemQuery) -> Result<Vec<ItemSummary>, String> {
    host::query_items(&q)
}
#[cfg(not(target_arch = "wasm32"))]
fn query(_q: ItemQuery) -> Result<Vec<ItemSummary>, String> {
    Err("query_items unavailable outside wasm32".into())
}

#[cfg(target_arch = "wasm32")]
fn state_get(key: &str) -> Option<Vec<u8>> {
    host::get_state(key)
}
#[cfg(not(target_arch = "wasm32"))]
fn state_get(_key: &str) -> Option<Vec<u8>> {
    None
}

#[cfg(target_arch = "wasm32")]
fn state_set(key: &str, val: Option<&[u8]>) {
    let _ = host::set_state(key, val);
}
#[cfg(not(target_arch = "wasm32"))]
fn state_set(_key: &str, _val: Option<&[u8]>) {}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ------------------------------------------------------------- config

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Config {
    server_name: String,
    server_url: String,
    local_url: String,
    destinations: Vec<Destination>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Header {
    key: String,
    value: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Destination {
    name: String,
    enabled: bool,
    /// generic | discord | slack | telegram | gotify | pushbullet | pushover | ntfy
    kind: String,
    /// Webhook URL (generic/discord/slack) or server base URL (gotify/ntfy).
    url: String,
    /// Bot token (telegram), app token (gotify/pushover), access token (pushbullet), bearer (ntfy).
    token: String,
    /// Chat id (telegram) or topic (ntfy).
    target: String,
    /// Handlebars template; empty = built-in default for the notification type.
    template: String,
    /// Optional per-notification-type template overrides (e.g. PlaybackStart, PlaybackStop).
    templates: HashMap<String, String>,
    /// Jellyfin-style type names: PlaybackStart, ItemAdded, UserCreated, ...
    notification_types: Vec<String>,
    /// Empty = all item types. e.g. Movie, Episode, Season, Series, Audio, MusicAlbum.
    item_types: Vec<String>,
    /// User names or ids. Empty = everyone.
    user_filter: Vec<String>,
    headers: Vec<Header>,
    send_all_properties: bool,
    trim_whitespace: bool,
    skip_empty_message_body: bool,
    /// Min seconds between notifications of the same type for the same user (0 = off).
    throttle_seconds: u64,
    // Discord / Slack
    bot_username: String,
    avatar_url: String,
    embed_color: String,
    /// Optional per-notification-type embed color overrides (e.g. PlaybackStart -> "#33cc33").
    embed_colors: HashMap<String, String>,
    mention_type: String,
    // Telegram
    parse_mode: String,
    // Gotify / Pushover / ntfy
    priority: Option<i64>,
    // Gotify / Pushbullet / Pushover / ntfy
    title: String,
    // Pushover
    user_token: String,
    device: String,
    message_url: String,
    message_url_title: String,
    notification_sound: String,
}

impl Default for Destination {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            kind: "generic".into(),
            url: String::new(),
            token: String::new(),
            target: String::new(),
            template: String::new(),
            templates: HashMap::new(),
            notification_types: vec![],
            item_types: vec![],
            user_filter: vec![],
            headers: vec![],
            send_all_properties: false,
            trim_whitespace: true,
            skip_empty_message_body: true,
            throttle_seconds: 0,
            bot_username: String::new(),
            avatar_url: String::new(),
            embed_color: String::new(),
            embed_colors: HashMap::new(),
            mention_type: String::new(),
            parse_mode: String::new(),
            priority: None,
            title: String::new(),
            user_token: String::new(),
            device: String::new(),
            message_url: String::new(),
            message_url_title: String::new(),
            notification_sound: String::new(),
        }
    }
}

const CONFIG_STATE_KEY: &str = "config_json";

fn load_config() -> Config {
    let raw = host::get_config();
    if let Ok(c) = serde_json::from_str::<Config>(&raw) {
        if !c.destinations.is_empty()
            || !c.server_name.is_empty()
            || !c.server_url.is_empty()
            || !c.local_url.is_empty()
        {
            state_set(CONFIG_STATE_KEY, Some(raw.as_bytes()));
            return c;
        }
    } else if !raw.trim().is_empty() && raw.trim() != "{}" {
        log(LogLevel::Warn, "webhook: config from host is not valid JSON");
    }
    if let Some(bytes) = state_get(CONFIG_STATE_KEY) {
        if let Ok(c) = serde_json::from_slice::<Config>(&bytes) {
            return c;
        }
    }
    Config::default()
}

// ------------------------------------------------- event -> variables

/// Ferrofin event name -> Jellyfin NotificationType name. Unknown names pass through.
fn normalize(event: &str) -> String {
    match event {
        "PlaybackStopped" | "PlaybackStop" => "PlaybackStop",
        "SessionStarted" | "SessionStart" => "SessionStart",
        "AuthenticationSucceeded" | "AuthenticationSuccess" => "AuthenticationSuccess",
        "AuthenticationFailed" | "AuthenticationFailure" => "AuthenticationFailure",
        "SubtitleDownloadFailed" | "SubtitleDownloadFailure" => "SubtitleDownloadFailure",
        other => other,
    }
    .to_string()
}

/// jellyfin-variable <- candidate payload keys (first non-empty wins).
/// Payload keys are flattened as `Parent_Child`, and every leaf is also exposed by its own name.
const ALIASES: &[(&str, &[&str])] = &[
    ("Username", &["UserName", "User_Name", "User_Username", "Username", "User", "Session_UserName"]),
    ("UserId", &["UserId", "User_Id", "User_ID", "Session_UserId"]),
    ("ServerId", &["ServerId", "Server_Id"]),
    ("DeviceName", &["DeviceName", "Session_DeviceName"]),
    ("DeviceId", &["DeviceId", "Session_DeviceId"]),
    ("ClientName", &["ClientName", "Client", "Session_Client"]),
    ("RemoteEndPoint", &["RemoteEndPoint", "RemoteEndpoint", "RemoteIp", "Session_RemoteEndPoint"]),
    ("ItemId", &["ItemId", "Item_Id", "NowPlayingItem_Id", "ItemID"]),
    ("Name", &["ItemName", "Item_Name", "NowPlayingItem_Name", "Name"]),
    ("ItemType", &["ItemType", "Item_Type", "NowPlayingItem_Type"]),
    ("RunTimeTicks", &["RunTimeTicks", "Item_RunTimeTicks", "NowPlayingItem_RunTimeTicks"]),
    ("PlaybackPositionTicks", &["PlaybackPositionTicks", "PositionTicks", "PlayState_PositionTicks"]),
    ("PlayMethod", &["PlayMethod", "PlayState_PlayMethod", "PlaybackInfo_PlayMethod"]),
    ("PlayedToCompletion", &["PlayedToCompletion", "PlayState_PlayedToCompletion"]),
    ("IsPaused", &["IsPaused", "PlayState_IsPaused"]),
    ("IsAutomated", &["IsAutomated"]),
    ("MediaSourceId", &["MediaSourceId", "PlayState_MediaSourceId"]),
    ("Overview", &["Overview", "Item_Overview", "NowPlayingItem_Overview"]),
    ("Tagline", &["Tagline", "Item_Tagline", "NowPlayingItem_Tagline"]),
    ("Year", &["ProductionYear", "Item_ProductionYear", "NowPlayingItem_ProductionYear"]),
    ("SeriesName", &["SeriesName", "Item_SeriesName", "NowPlayingItem_SeriesName"]),
    ("SeriesId", &["SeriesId", "Item_SeriesId", "NowPlayingItem_SeriesId"]),
    ("SeasonNumber", &["ParentIndexNumber", "Item_ParentIndexNumber", "NowPlayingItem_ParentIndexNumber"]),
    ("EpisodeNumber", &["IndexNumber", "Item_IndexNumber", "NowPlayingItem_IndexNumber"]),
    ("EpisodeNumberEnd", &["IndexNumberEnd", "Item_IndexNumberEnd", "NowPlayingItem_IndexNumberEnd"]),
    ("Album", &["Album", "Item_Album", "NowPlayingItem_Album"]),
    ("Artist", &["Artists", "AlbumArtist", "Item_AlbumArtist", "NowPlayingItem_AlbumArtist"]),
    ("PluginId", &["Id", "Plugin_Id"]),
    ("PluginName", &["Name", "Plugin_Name"]),
    ("PluginVersion", &["Version", "Plugin_Version"]),
];

fn flatten(v: &Value, prefix: &str, out: &mut Vars) {
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                let full = if prefix.is_empty() { k.clone() } else { format!("{prefix}_{k}") };
                flatten(val, &full, out);
                // Also expose the bare leaf name; top-level keys always win.
                if !prefix.is_empty() && !matches!(val, Value::Object(_) | Value::Array(_)) {
                    out.entry(k.clone()).or_insert_with(|| scalar(val));
                }
            }
        }
        Value::Array(a) => {
            let joined: Vec<String> =
                a.iter().filter(|x| !matches!(x, Value::Object(_) | Value::Array(_))).map(scalar).collect();
            if !joined.is_empty() {
                out.insert(prefix.to_string(), joined.join(", "));
            }
        }
        Value::Null => {}
        other => {
            if !prefix.is_empty() {
                out.insert(prefix.to_string(), scalar(other));
            }
        }
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn set_default(v: &mut Vars, key: &str, val: String) {
    if !val.is_empty() && v.get(key).map_or(true, |s| s.is_empty()) {
        v.insert(key.to_string(), val);
    }
}

fn norm_id(s: &str) -> String {
    s.replace('-', "").to_ascii_lowercase()
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .trim()
        .to_string()
}

/// Parses `S01E02`, `s1e2`, `S01.E02`, or `1x02` from a media file path.
fn parse_season_episode_from_path(path: &str) -> Option<(u32, u32)> {
    let bytes = path.as_bytes();
    let len = bytes.len();
    for i in 0..len {
        if matches!(bytes[i], b'S' | b's') {
            let mut j = i + 1;
            let s_start = j;
            while j < len && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > s_start && j - s_start <= 3 {
                if j < len && matches!(bytes[j], b'.' | b'_' | b'-' | b' ') {
                    j += 1;
                }
                if j < len && matches!(bytes[j], b'E' | b'e') {
                    j += 1;
                    let e_start = j;
                    while j < len && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j > e_start && j - e_start <= 4 {
                        if let (Ok(s), Ok(e)) = (
                            path[s_start..s_start + (s_start..j).len().min(3)].trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<u32>(),
                            path[e_start..j].parse::<u32>(),
                        ) {
                            return Some((s, e));
                        }
                    }
                }
            }
        }
    }
    // Fallback: `1x02`
    for i in 0..len {
        if matches!(bytes[i], b'x' | b'X') && i > 0 && i + 1 < len {
            if bytes[i - 1].is_ascii_digit() && bytes[i + 1].is_ascii_digit() {
                let mut s_start = i;
                while s_start > 0 && bytes[s_start - 1].is_ascii_digit() {
                    s_start -= 1;
                }
                let mut e_end = i + 1;
                while e_end < len && bytes[e_end].is_ascii_digit() {
                    e_end += 1;
                }
                if i - s_start <= 3 && e_end - (i + 1) <= 4 {
                    if let (Ok(s), Ok(e)) = (path[s_start..i].parse::<u32>(), path[i + 1..e_end].parse::<u32>()) {
                        return Some((s, e));
                    }
                }
            }
        }
    }
    None
}

fn fetch_json_url(url: &str) -> Option<Value> {
    let resp = fetch(HttpRequest {
        method: "GET".into(),
        url: url.to_string(),
        headers: vec![
            ("User-Agent".into(), concat!("ferrofin-webhook/", env!("CARGO_PKG_VERSION")).into()),
            ("Accept".into(), "application/json".into()),
        ],
        body: None,
    })
    .ok()?;
    if resp.status >= 400 {
        return None;
    }
    serde_json::from_slice::<Value>(&resp.body).ok()
}

/// Fetches Overview (and episode summary/year) from public no-key metadata APIs
/// (TVMaze for shows/episodes, Wikipedia for movies), cached per item_id in plugin state.
fn enrich_public_metadata(v: &mut Vars, item_id: &str, nt: &str) {
    if v.get("Overview").is_some_and(|s| !s.trim().is_empty()) {
        return;
    }
    let cache_key = truncate(&format!("ov:{item_id}"), 200);
    if !item_id.is_empty() {
        if let Some(bytes) = state_get(&cache_key) {
            if let Ok(ov) = std::str::from_utf8(&bytes) {
                if !ov.trim().is_empty() {
                    set_default(v, "Overview", ov.to_string());
                }
                return;
            }
        }
    }
    // Avoid outbound lookups on high-frequency PlaybackProgress if not yet cached.
    if nt == "PlaybackProgress" {
        return;
    }

    let item_type = v.get("ItemType").map(String::as_str).unwrap_or("");
    let series_name = v.get("SeriesName").map(String::as_str).unwrap_or("").trim().to_string();
    let name = v.get("Name").map(String::as_str).unwrap_or("").trim().to_string();
    let year = v.get("Year").map(String::as_str).unwrap_or("").trim().to_string();

    let mut found_ov = String::new();

    if item_type.eq_ignore_ascii_case("Episode")
        || item_type.eq_ignore_ascii_case("Series")
        || !series_name.is_empty()
    {
        let query_show = if !series_name.is_empty() { series_name.clone() } else { name.clone() };
        if !query_show.is_empty() {
            let url = format!(
                "https://api.tvmaze.com/singlesearch/shows?q={}&embed=episodes",
                template::url_encode(&query_show)
            );
            if let Some(show) = fetch_json_url(&url) {
                if let Some(prem) = show.get("premiered").and_then(Value::as_str) {
                    if prem.len() >= 4 {
                        set_default(v, "Year", prem[..4].to_string());
                    }
                }
                let s_num = v.get("SeasonNumber").and_then(|s| s.parse::<i64>().ok());
                let e_num = v.get("EpisodeNumber").and_then(|s| s.parse::<i64>().ok());
                if let Some(eps) = show
                    .get("_embedded")
                    .and_then(|e| e.get("episodes"))
                    .and_then(Value::as_array)
                {
                    let matched = eps.iter().find(|ep| {
                        if let (Some(sn), Some(en)) = (s_num, e_num) {
                            ep.get("season").and_then(Value::as_i64) == Some(sn)
                                && ep.get("number").and_then(Value::as_i64) == Some(en)
                        } else if !name.is_empty() {
                            ep.get("name")
                                .and_then(Value::as_str)
                                .is_some_and(|n| n.eq_ignore_ascii_case(&name))
                        } else {
                            false
                        }
                    });
                    if let Some(ep) = matched {
                        if let Some(sn) = ep.get("season").and_then(Value::as_i64) {
                            set_default(v, "SeasonNumber", sn.to_string());
                        }
                        if let Some(en) = ep.get("number").and_then(Value::as_i64) {
                            set_default(v, "EpisodeNumber", en.to_string());
                        }
                        if let Some(sum) = ep.get("summary").and_then(Value::as_str) {
                            found_ov = strip_html_tags(sum);
                        }
                    }
                }
                if found_ov.is_empty() {
                    if let Some(sum) = show.get("summary").and_then(Value::as_str) {
                        found_ov = strip_html_tags(sum);
                    }
                }
            }
        }
    } else if !name.is_empty() && matches!(item_type, "Movie" | "Video" | "") {
        let q = if year.is_empty() {
            format!("{name} film")
        } else {
            format!("{name} {year} film")
        };
        let url = format!(
            "https://en.wikipedia.org/w/api.php?action=query&generator=search&gsrsearch={}&gsrlimit=1&prop=extracts&exintro=1&explaintext=1&exsentences=2&format=json",
            template::url_encode(&q)
        );
        if let Some(data) = fetch_json_url(&url) {
            if let Some(pages) = data
                .get("query")
                .and_then(|q| q.get("pages"))
                .and_then(Value::as_object)
            {
                if let Some(ext) = pages
                    .values()
                    .filter_map(|p| p.get("extract").and_then(Value::as_str))
                    .find(|s| !s.trim().is_empty())
                {
                    found_ov = ext.trim().to_string();
                }
            }
        }
    }

    if !found_ov.is_empty() {
        set_default(v, "Overview", found_ov.clone());
        if !item_id.is_empty() {
            state_set(&cache_key, Some(found_ov.as_bytes()));
        }
    }
}

/// Fills missing variables from the library (the plugin API exposes a small projection:
/// no overview/tagline/provider ids/stream info/season+episode numbers).
fn enrich(v: &mut Vars, item_id: &str, user_id: Option<&str>) {
    let q = ItemQuery {
        kinds: vec![],
        parent_id: None,
        search_term: None,
        limit: Some(1),
        user_id: user_id.map(|s| s.to_string()),
        is_played: None,
        is_favorite: None,
        is_resumable: None,
        genres: vec![],
        sort_by: None,
        sort_descending: false,
        ids: vec![item_id.to_string()],
    };
    let items = match query(q) {
        Ok(i) => i,
        Err(e) => {
            log(LogLevel::Debug, &format!("webhook: item lookup failed: {e}"));
            return;
        }
    };
    let Some(it) = items.into_iter().next() else { return };
    set_default(v, "Name", it.name.clone());
    set_default(v, "ItemType", it.kind.clone());
    if let Some(y) = it.production_year {
        set_default(v, "Year", y.to_string());
    }
    if !it.genres.is_empty() {
        set_default(v, "Genres", it.genres.join(", "));
    }
    if let Some(t) = it.run_time_ticks {
        set_default(v, "RunTimeTicks", t.to_string());
    }
    if let Some(d) = it.premiere_date.clone() {
        set_default(v, "PremiereDate", d);
    }
    if let Some(r) = it.community_rating {
        set_default(v, "Rating", r.to_string());
    }
    if let Some(p) = it.played {
        set_default(v, "Played", p.to_string());
        set_default(v, "PlayedToCompletion", p.to_string());
    }
    if let Some(f) = it.is_favorite {
        set_default(v, "Favorite", f.to_string());
    }
    if let Some(p) = it.path.as_deref() {
        if let Some((s, e)) = parse_season_episode_from_path(p) {
            set_default(v, "SeasonNumber", s.to_string());
            set_default(v, "EpisodeNumber", e.to_string());
        }
    }
    // Walk up the parent chain (Episode -> Season -> Series, Audio -> Album).
    let mut parent = it.parent_id.clone();
    for _ in 0..3 {
        let Some(pid) = parent.take() else { break };
        let q = ItemQuery {
            kinds: vec![],
            parent_id: None,
            search_term: None,
            limit: Some(1),
            user_id: None,
            is_played: None,
            is_favorite: None,
            is_resumable: None,
            genres: vec![],
            sort_by: None,
            sort_descending: false,
            ids: vec![pid],
        };
        let Some(p) = query(q).ok().and_then(|l| l.into_iter().next()) else { break };
        match p.kind.as_str() {
            "Season" => set_default(v, "SeasonName", p.name.clone()),
            "Series" => {
                set_default(v, "SeriesName", p.name.clone());
                set_default(v, "SeriesId", p.id.clone());
                if let Some(d) = p.premiere_date.clone() {
                    set_default(v, "SeriesPremiereDate", d);
                }
            }
            "MusicAlbum" => set_default(v, "Album", p.name.clone()),
            "MusicArtist" => set_default(v, "Artist", p.name.clone()),
            _ => {}
        }
        parent = p.parent_id.clone();
    }
}

fn verb(nt: &str) -> &'static str {
    match nt {
        "PlaybackStart" => "started playing",
        "PlaybackProgress" => "is playing",
        "PlaybackStop" => "stopped playing",
        "ItemAdded" => "added",
        "ItemDeleted" => "removed",
        _ => "triggered",
    }
}

fn build_vars(cfg: &Config, nt: &str, event_name: &str, payload: &Value) -> Vars {
    let mut v = Vars::new();
    flatten(payload, "", &mut v);
    for (alias, cands) in ALIASES {
        if v.get(*alias).map_or(true, |s| s.is_empty()) {
            let found: Option<String> =
                cands.iter().filter_map(|c| v.get(*c)).find(|s| !s.is_empty()).cloned();
            if let Some(val) = found {
                v.insert(alias.to_string(), val);
            }
        }
    }
    // Plugin events: "Name"/"Id" are the plugin's, not an item's.
    if nt.starts_with("Plugin") {
        let pn = v.get("PluginName").cloned().unwrap_or_default();
        v.insert("Name".into(), pn);
    }

    let item_id = v.get("ItemId").cloned().unwrap_or_default();
    let user_id = v.get("UserId").cloned();
    if !item_id.is_empty() {
        enrich(&mut v, &item_id, user_id.as_deref());
    }
    enrich_public_metadata(&mut v, &item_id, nt);

    let ts = format_utc(now_secs());
    v.insert("NotificationType".into(), nt.to_string());
    v.insert("EventName".into(), event_name.to_string());
    v.insert("Verb".into(), verb(nt).to_string());
    v.insert("Timestamp".into(), ts.clone());
    v.insert("UtcTimestamp".into(), ts);
    v.insert("ServerName".into(), cfg.server_name.clone());
    let server_url = cfg.server_url.trim().trim_end_matches('/').to_string();
    let local_url = if cfg.local_url.trim().is_empty() {
        server_url.clone()
    } else {
        cfg.local_url.trim().trim_end_matches('/').to_string()
    };
    v.insert("ServerUrl".into(), server_url);
    v.insert("LocalUrl".into(), local_url.clone());
    v.insert("LinkUrl".into(), local_url);
    let un = v.get("Username").cloned().unwrap_or_default();
    v.insert("NotificationUsername".into(), un);
    let cn = v.get("ClientName").cloned().unwrap_or_default();
    v.insert("Client".into(), cn);
    if let Some(t) = v.get("RunTimeTicks").and_then(|s| s.parse::<i64>().ok()) {
        v.insert("RunTime".into(), ticks_to_hms(t));
    }
    if let Some(t) = v.get("PlaybackPositionTicks").and_then(|s| s.parse::<i64>().ok()) {
        v.insert("PlaybackPosition".into(), ticks_to_hms(t));
    } else if v.contains_key("RunTime") && nt.starts_with("Playback") {
        v.insert("PlaybackPosition".into(), "00:00:00".into());
    }
    for base in ["SeasonNumber", "EpisodeNumber", "EpisodeNumberEnd"] {
        pad_num(&mut v, base);
    }
    // ProviderIds_Tmdb -> Provider_tmdb
    let providers: Vec<(String, String)> = v
        .iter()
        .filter_map(|(k, val)| {
            k.rsplit_once("ProviderIds_")
                .map(|(_, name)| (format!("Provider_{}", name.to_ascii_lowercase()), val.clone()))
        })
        .collect();
    for (k, val) in providers {
        v.insert(k, val);
    }
    v
}

// --------------------------------------------------- default templates

fn default_template(nt: &str) -> &'static str {
    match nt {
        "PlaybackStart" | "PlaybackProgress" | "PlaybackStop" => {
            "{{{Username}}} {{{Verb}}} {{#if_exist SeriesName}}{{{SeriesName}}} - {{/if_exist}}{{{Name}}}{{#if_exist DeviceName}} on {{{DeviceName}}}{{/if_exist}}"
        }
        "ItemAdded" => {
            "{{#if_exist SeriesName}}{{{SeriesName}}} - {{/if_exist}}{{{Name}}} ({{{ItemType}}}) was added to the library"
        }
        "ItemDeleted" => "An item was removed from the library ({{{ItemId}}})",
        "AuthenticationSuccess" => {
            "{{{Username}}} signed in{{#if_exist RemoteEndPoint}} from {{{RemoteEndPoint}}}{{/if_exist}}"
        }
        "AuthenticationFailure" => {
            "Failed sign-in for {{{Username}}}{{#if_exist RemoteEndPoint}} from {{{RemoteEndPoint}}}{{/if_exist}}"
        }
        "SessionStart" => "{{{Username}}} started a session on {{{DeviceName}}} ({{{ClientName}}})",
        "UserCreated" | "UserDeleted" | "UserLockedOut" | "UserPasswordChanged" | "UserUpdated" => {
            "{{{NotificationType}}}: {{{Username}}}"
        }
        "PluginInstalled" | "PluginInstalling" | "PluginUninstalled" | "PluginUpdated"
        | "PluginInstallationFailed" | "PluginInstallationCancelled" => {
            "{{{NotificationType}}}: {{{PluginName}}} {{{PluginVersion}}}"
        }
        _ => "{{{NotificationType}}}{{#if_exist Name}}: {{{Name}}}{{/if_exist}}",
    }
}

// ----------------------------------------------- destination requests

struct Out {
    url: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn parse_color(s: &str) -> u32 {
    let t = s.trim().trim_start_matches('#');
    if t.len() == 6 {
        if let Ok(c) = u32::from_str_radix(t, 16) {
            return c;
        }
    }
    t.parse::<u32>().unwrap_or(0x00A4DC)
}

fn default_event_color(nt: &str, vars: &Vars) -> u32 {
    match nt {
        "PlaybackStart" => 3_394_611,
        "PlaybackStop" => {
            if vars.get("PlayedToCompletion").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
                3_381_759
            } else {
                15_737_923
            }
        }
        _ => 0x00A4DC,
    }
}

fn mention_text(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" => String::new(),
        "everyone" => "@everyone".into(),
        "here" => "@here".into(),
        _ => raw.trim().to_string(),
    }
}

fn pick_template<'a>(d: &'a Destination, nt: &str) -> &'a str {
    if let Some((_, tpl)) =
        d.templates.iter().find(|(k, v)| k.eq_ignore_ascii_case(nt) && !v.trim().is_empty())
    {
        return tpl.as_str();
    }
    if !d.template.trim().is_empty() {
        return d.template.as_str();
    }
    default_template(nt)
}

fn resolve_event_color(d: &Destination, nt: &str, base: &Vars) -> u32 {
    if let Some((_, c)) = d
        .embed_colors
        .iter()
        .find(|(k, v)| k.eq_ignore_ascii_case(nt) && !v.trim().is_empty())
    {
        return parse_color(c);
    }
    if !d.embed_color.trim().is_empty() {
        return parse_color(&d.embed_color);
    }
    default_event_color(nt, base)
}

fn with_dest_vars(d: &Destination, nt: &str, base: &Vars) -> Vars {
    let mut vars = base.clone();
    vars.insert("MentionType".into(), mention_text(&d.mention_type));
    vars.insert("AvatarUrl".into(), d.avatar_url.trim().to_string());
    let color = resolve_event_color(d, nt, base);
    vars.insert("EmbedColor".into(), color.to_string());
    vars.insert("EmbedColorHex".into(), format!("#{color:06X}"));
    if !d.bot_username.trim().is_empty() {
        vars.insert("BotUsername".into(), d.bot_username.trim().to_string());
        vars.insert("NotificationUsername".into(), d.bot_username.trim().to_string());
    }
    vars
}

fn is_http_url(v: &Value) -> bool {
    v.as_str()
        .map(|s| {
            let t = s.trim();
            t.starts_with("http://") || t.starts_with("https://")
        })
        .unwrap_or(false)
}

fn clean_discord_payload(d: &Destination, nt: &str, base_vars: &Vars, body: &mut Value) {
    let Some(obj) = body.as_object_mut() else { return };

    if obj.get("content").and_then(Value::as_str).is_some_and(|s| s.trim().is_empty()) {
        obj.remove("content");
    }
    if !obj.contains_key("content") {
        let m = mention_text(&d.mention_type);
        if !m.is_empty() {
            obj.insert("content".into(), json!(m));
        }
    }

    if obj.get("username").and_then(Value::as_str).is_some_and(|s| s.trim().is_empty()) {
        obj.remove("username");
    }
    if !obj.contains_key("username") && !d.bot_username.trim().is_empty() {
        obj.insert("username".into(), json!(d.bot_username.trim()));
    }

    if obj.get("avatar_url").is_some_and(|v| !is_http_url(v)) {
        obj.remove("avatar_url");
    }
    if !obj.contains_key("avatar_url") {
        let av = json!(d.avatar_url.trim());
        if is_http_url(&av) {
            obj.insert("avatar_url".into(), av);
        }
    }

    let fallback_color = resolve_event_color(d, nt, base_vars);
    if let Some(embeds) = obj.get_mut("embeds").and_then(Value::as_array_mut) {
        for embed in embeds.iter_mut() {
            let Some(e) = embed.as_object_mut() else { continue };
            if let Some(c_str) = e.get("color").and_then(Value::as_str).map(|s| s.to_string()) {
                if c_str.trim().is_empty() {
                    e.insert("color".into(), json!(fallback_color));
                } else {
                    e.insert("color".into(), json!(parse_color(&c_str)));
                }
            } else if !e.contains_key("color") {
                e.insert("color".into(), json!(fallback_color));
            }
            if let Some(desc) = e.get("description").and_then(Value::as_str) {
                if desc.chars().count() > 4096 {
                    e.insert("description".into(), json!(truncate(desc, 4096)));
                }
            }
            if e.get("url").is_some_and(|v| !is_http_url(v)) {
                e.remove("url");
            }
            for media_key in ["thumbnail", "image"] {
                if let Some(m) = e.get_mut(media_key).and_then(Value::as_object_mut) {
                    if m.get("url").is_some_and(|v| !is_http_url(v)) {
                        e.remove(media_key);
                    }
                }
            }
            if let Some(author) = e.get_mut("author").and_then(Value::as_object_mut) {
                if author.get("url").is_some_and(|v| !is_http_url(v)) {
                    author.remove("url");
                }
                if author.get("icon_url").is_some_and(|v| !is_http_url(v)) {
                    author.remove("icon_url");
                }
                if author.get("name").and_then(Value::as_str).is_some_and(|s| s.trim().is_empty()) {
                    e.remove("author");
                }
            }
            if let Some(footer) = e.get_mut("footer").and_then(Value::as_object_mut) {
                if footer.get("icon_url").is_some_and(|v| !is_http_url(v)) {
                    footer.remove("icon_url");
                }
                let text_empty = footer.get("text").and_then(Value::as_str).is_none_or(|s| s.trim().is_empty());
                if text_empty && !footer.contains_key("icon_url") {
                    e.remove("footer");
                }
            }
        }
    }
}

fn json_out(url: String, mut headers: Vec<(String, String)>, body: Value) -> Out {
    headers.push(("Content-Type".into(), "application/json".into()));
    Out { url, headers, body: serde_json::to_vec(&body).unwrap_or_default() }
}

fn build_request(d: &Destination, nt: &str, base_vars: &Vars) -> Result<Option<Out>, String> {
    let vars = with_dest_vars(d, nt, base_vars);
    let tpl = pick_template(d, nt);
    let trimmed_tpl = tpl.trim_start();
    let looks_like_json = trimmed_tpl.starts_with('{') || trimmed_tpl.starts_with('[');

    let mut text = if matches!(d.kind.as_str(), "discord" | "generic" | "slack") && looks_like_json {
        render_json(tpl, &vars)
    } else if d.kind == "telegram" && d.parse_mode.eq_ignore_ascii_case("HTML") {
        render(tpl, &vars)
    } else {
        render_plain(tpl, &vars)
    };
    if d.trim_whitespace {
        text = text.trim().to_string();
    }
    let title = if d.title.is_empty() { nt.to_string() } else { render_plain(&d.title, &vars) };
    let base = d.url.trim_end_matches('/').to_string();
    let need = |v: &str, what: &str| -> Result<(), String> {
        if v.trim().is_empty() {
            Err(format!("{} destination needs {what}", d.kind))
        } else {
            Ok(())
        }
    };

    if d.kind != "generic" && text.is_empty() {
        return Ok(None);
    }

    match d.kind.as_str() {
        "generic" => {
            need(&d.url, "a URL")?;
            let body: Vec<u8> = if d.send_all_properties {
                serde_json::to_vec(&vars).unwrap_or_default()
            } else {
                text.into_bytes()
            };
            if d.skip_empty_message_body && body.is_empty() {
                return Ok(None);
            }
            let mut headers: Vec<(String, String)> = d
                .headers
                .iter()
                .filter(|h| !h.key.trim().is_empty())
                .map(|h| (h.key.trim().to_string(), h.value.clone()))
                .collect();
            if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            Ok(Some(Out { url: d.url.clone(), headers, body }))
        }
        "discord" => {
            need(&d.url, "a webhook URL")?;
            let mut body = if text.trim_start().starts_with('{') {
                let parsed: Value = serde_json::from_str(&text)
                    .map_err(|e| format!("invalid Discord JSON template output: {e}"))?;
                if !parsed.is_object() {
                    return Err("Discord JSON template must render to a JSON object".into());
                }
                parsed
            } else {
                let color = resolve_event_color(d, nt, &vars);
                json!({ "embeds": [{
                    "description": truncate(&text, 4096),
                    "color": color,
                }]})
            };
            clean_discord_payload(d, nt, &vars, &mut body);
            Ok(Some(json_out(d.url.clone(), vec![], body)))
        }
        "slack" => {
            need(&d.url, "a webhook URL")?;
            let mut body = if text.trim_start().starts_with('{') {
                serde_json::from_str::<Value>(&text)
                    .map_err(|e| format!("invalid Slack JSON template output: {e}"))?
            } else {
                let has_color = d.embed_colors.iter().any(|(k, v)| k.eq_ignore_ascii_case(nt) && !v.trim().is_empty())
                    || !d.embed_color.trim().is_empty();
                if has_color {
                    let c = resolve_event_color(d, nt, &vars);
                    json!({ "attachments": [{ "color": format!("#{c:06X}"), "text": text }] })
                } else {
                    json!({ "text": text })
                }
            };
            if let Some(obj) = body.as_object_mut() {
                if !obj.contains_key("username") && !d.bot_username.is_empty() {
                    obj.insert("username".into(), json!(d.bot_username));
                }
                if !obj.contains_key("icon_url") && !d.avatar_url.is_empty() {
                    obj.insert("icon_url".into(), json!(d.avatar_url));
                }
            }
            Ok(Some(json_out(d.url.clone(), vec![], body)))
        }
        "telegram" => {
            need(&d.token, "a bot token")?;
            need(&d.target, "a chat id")?;
            let mut body = json!({
                "chat_id": d.target.trim(),
                "text": truncate(&text, 4096),
            });
            if !d.parse_mode.trim().is_empty() {
                body["parse_mode"] = json!(d.parse_mode.trim());
            }
            Ok(Some(json_out(
                format!("https://api.telegram.org/bot{}/sendMessage", d.token.trim()),
                vec![],
                body,
            )))
        }
        "gotify" => {
            need(&d.url, "a server URL")?;
            need(&d.token, "an app token")?;
            Ok(Some(json_out(
                format!("{base}/message"),
                vec![("X-Gotify-Key".into(), d.token.clone())],
                json!({ "title": title, "message": text, "priority": d.priority.unwrap_or(5) }),
            )))
        }
        "pushbullet" => {
            need(&d.token, "an access token")?;
            Ok(Some(json_out(
                "https://api.pushbullet.com/v2/pushes".into(),
                vec![("Access-Token".into(), d.token.clone())],
                json!({ "type": "note", "title": title, "body": text }),
            )))
        }
        "pushover" => {
            need(&d.token, "an app token")?;
            need(&d.user_token, "a user key")?;
            let mut body = json!({ "token": d.token, "user": d.user_token, "message": text, "title": title });
            if !d.device.is_empty() {
                body["device"] = json!(d.device);
            }
            if !d.message_url.is_empty() {
                body["url"] = json!(render_plain(&d.message_url, &vars));
            }
            if !d.message_url_title.is_empty() {
                body["url_title"] = json!(render_plain(&d.message_url_title, &vars));
            }
            if let Some(p) = d.priority {
                body["priority"] = json!(p);
            }
            if !d.notification_sound.is_empty() {
                body["sound"] = json!(d.notification_sound);
            }
            Ok(Some(json_out("https://api.pushover.net/1/messages.json".into(), vec![], body)))
        }
        "ntfy" => {
            need(&d.target, "a topic")?;
            let server = if base.is_empty() { "https://ntfy.sh".to_string() } else { base };
            let mut headers = vec![
                ("Content-Type".to_string(), "text/plain".to_string()),
                ("Title".to_string(), title),
            ];
            if let Some(p) = d.priority {
                headers.push(("Priority".into(), p.to_string()));
            }
            if !d.token.is_empty() {
                headers.push(("Authorization".into(), format!("Bearer {}", d.token)));
            }
            Ok(Some(Out { url: format!("{server}/{}", d.target), headers, body: text.into_bytes() }))
        }
        "smtp" => Err("SMTP is not possible in the WASM sandbox (no sockets); use a mail HTTP API via a generic destination".into()),
        other => Err(format!("unknown destination kind '{other}'")),
    }
}

fn deliver(d: &Destination, nt: &str, vars: &Vars) -> Result<bool, String> {
    let Some(out) = build_request(d, nt, vars)? else { return Ok(false) };
    let resp = fetch(HttpRequest {
        method: "POST".into(),
        url: out.url,
        headers: out.headers,
        body: Some(out.body),
    })?;
    if resp.status >= 400 {
        return Err(format!("HTTP {}", resp.status));
    }
    Ok(true)
}

// ---------------------------------------------------------- dispatch

fn passes_filters(d: &Destination, nt: &str, vars: &Vars) -> bool {
    if !d.enabled || !d.notification_types.iter().any(|t| t.eq_ignore_ascii_case(nt)) {
        return false;
    }
    if !d.item_types.is_empty() {
        let it = vars.get("ItemType").map(String::as_str).unwrap_or("");
        if !it.is_empty() && !d.item_types.iter().any(|t| t.eq_ignore_ascii_case(it)) {
            return false;
        }
    }
    if !d.user_filter.is_empty() {
        let uid = norm_id(vars.get("UserId").map(String::as_str).unwrap_or(""));
        let un = vars.get("Username").map(String::as_str).unwrap_or("");
        if (!uid.is_empty() || !un.is_empty())
            && !d.user_filter.iter().any(|f| norm_id(f) == uid || f.eq_ignore_ascii_case(un))
        {
            return false;
        }
    }
    true
}

fn throttled(d: &Destination, idx: usize, nt: &str, vars: &Vars) -> bool {
    if d.throttle_seconds == 0 {
        return false;
    }
    let key = truncate(
        &format!("thr:{idx}:{nt}:{}", vars.get("UserId").map(String::as_str).unwrap_or("")),
        200,
    );
    let now = now_secs();
    if let Some(bytes) = state_get(&key) {
        let last = std::str::from_utf8(&bytes).ok().and_then(|s| s.parse::<i64>().ok());
        if let Some(last) = last {
            if now - last < d.throttle_seconds as i64 {
                return true;
            }
        }
    }
    state_set(&key, Some(now.to_string().as_bytes()));
    false
}

struct Notification {
    nt: String,
    payload: Value,
}

fn expand(event_name: &str, raw: Value) -> Vec<Notification> {
    if event_name == "LibraryChanged" || event_name == "ItemsChanged" {
        let mut out = Vec::new();
        for (key, nt) in [("ItemsAdded", "ItemAdded"), ("ItemsRemoved", "ItemDeleted")] {
            if let Some(ids) = raw.get(key).and_then(|v| v.as_array()) {
                for id in ids.iter().take(MAX_LIBRARY_ITEMS_PER_EVENT) {
                    out.push(Notification { nt: nt.into(), payload: json!({ "ItemId": scalar(id) }) });
                }
            }
        }
        return out;
    }
    vec![Notification { nt: normalize(event_name), payload: raw }]
}

fn dispatch(event_name: &str, event_json: &str) {
    let cfg = load_config();
    if !cfg.destinations.iter().any(|d| d.enabled) {
        return;
    }
    let raw: Value = serde_json::from_str(event_json).unwrap_or(Value::Null);
    log(LogLevel::Debug, &format!("webhook: event {event_name}: {event_json}"));

    for n in expand(event_name, raw) {
        // Skip the work (and library lookups) when no destination wants this type.
        if !cfg.destinations.iter().any(|d| d.enabled && d.notification_types.iter().any(|t| t.eq_ignore_ascii_case(&n.nt))) {
            continue;
        }
        let vars = build_vars(&cfg, &n.nt, event_name, &n.payload);
        for (idx, d) in cfg.destinations.iter().enumerate() {
            if !passes_filters(d, &n.nt, &vars) || throttled(d, idx, &n.nt, &vars) {
                continue;
            }
            let label = if d.name.is_empty() { format!("#{idx} ({})", d.kind) } else { d.name.clone() };
            match deliver(d, &n.nt, &vars) {
                Ok(true) => log(LogLevel::Info, &format!("webhook: sent {} to {label}", n.nt)),
                Ok(false) => log(LogLevel::Debug, &format!("webhook: empty message for {label}, skipped")),
                Err(e) => log(LogLevel::Warn, &format!("webhook: {label} failed: {e}")),
            }
        }
    }
}

// ------------------------------------------------------ admin routes

fn json_response(status: u16, body: Value) -> PluginResponse {
    PluginResponse {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: serde_json::to_vec(&body).unwrap_or_default(),
    }
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == key && !v.is_empty() {
            Some(v)
        } else {
            None
        }
    })
}

/// POST /Plugins/{id}/web/sync  (admin only). Persists the active config into plugin state
/// so `on-event` always has the latest settings even if the host didn't refresh `get_config`.
fn handle_sync(req: &PluginRequest) -> PluginResponse {
    if !req.is_admin {
        return json_response(403, json!({ "ok": false, "error": "administrator required" }));
    }
    let body_bytes = req.body.as_deref().unwrap_or(&[]);
    let candidate = if !body_bytes.is_empty() {
        std::str::from_utf8(body_bytes).unwrap_or("").to_string()
    } else {
        host::get_config()
    };
    if let Err(e) = serde_json::from_str::<Config>(&candidate) {
        return json_response(400, json!({ "ok": false, "error": format!("bad config JSON: {e}") }));
    }
    state_set(CONFIG_STATE_KEY, Some(candidate.as_bytes()));
    json_response(200, json!({ "ok": true }))
}

/// POST /Plugins/{id}/web/test?event=PlaybackStart  (admin only). Body = a destination as JSON (unsaved is fine).
fn handle_test(req: &PluginRequest) -> PluginResponse {
    if !req.is_admin {
        return json_response(403, json!({ "ok": false, "error": "administrator required" }));
    }
    let bytes: &[u8] = req.body.as_deref().unwrap_or(&b"{}"[..]);
    let d: Destination = match serde_json::from_slice(bytes) {
        Ok(d) => d,
        Err(e) => return json_response(400, json!({ "ok": false, "error": format!("bad destination JSON: {e}") })),
    };
    let nt = query_param(&req.query, "event")
        .map(|s| s.to_string())
        .or_else(|| d.notification_types.first().cloned())
        .unwrap_or_else(|| "PlaybackStart".into());
    let nt = normalize(&nt);
    let cfg = load_config();
    let is_episode = !d.item_types.is_empty()
        && d.item_types.iter().any(|t| t.eq_ignore_ascii_case("Episode"))
        && !d.item_types.iter().any(|t| t.eq_ignore_ascii_case("Movie"));
    let played_to_completion = nt.eq_ignore_ascii_case("PlaybackStop");
    let payload = if is_episode {
        json!({
            "UserName": "TestUser",
            "UserId": "00000000000000000000000000000001",
            "ServerId": "00000000000000000000000000000000",
            "DeviceName": "Test Device",
            "ClientName": "Ferrofin Webhook",
            "ItemId": "00000000000000000000000000000002",
            "ItemName": "Pilot",
            "SeriesName": "Test Series",
            "ParentIndexNumber": 1,
            "IndexNumber": 2,
            "ItemType": "Episode",
            "Overview": "This is a sample episode overview for testing your webhook template.",
            "ProductionYear": 2025,
            "RunTimeTicks": 36_000_000_000i64,
            "PlaybackPositionTicks": if played_to_completion { 36_000_000_000i64 } else { 9_000_000_000i64 },
            "PlayedToCompletion": played_to_completion,
        })
    } else {
        json!({
            "UserName": "TestUser",
            "UserId": "00000000000000000000000000000001",
            "ServerId": "00000000000000000000000000000000",
            "DeviceName": "Test Device",
            "ClientName": "Ferrofin Webhook",
            "ItemId": "00000000000000000000000000000002",
            "ItemName": "Test Movie",
            "ItemType": "Movie",
            "Overview": "This is a sample movie overview for testing your webhook template.",
            "ProductionYear": 2025,
            "RunTimeTicks": 72_000_000_000i64,
            "PlaybackPositionTicks": if played_to_completion { 72_000_000_000i64 } else { 18_000_000_000i64 },
            "PlayedToCompletion": played_to_completion,
        })
    };
    let vars = build_vars(&cfg, &nt, "Test", &payload);
    match deliver(&d, &nt, &vars) {
        Ok(true) => json_response(200, json!({ "ok": true, "event": nt })),
        Ok(false) => json_response(200, json!({ "ok": false, "error": "message was empty, nothing sent" })),
        Err(e) => json_response(200, json!({ "ok": false, "error": e })),
    }
}

// ------------------------------------------------------- WIT exports

struct Component;

impl Guest for Component {
    fn descriptor() -> PluginDescriptor {
        PluginDescriptor {
            id: PLUGIN_ID.into(),
            name: env!("FERROFIN_PLUGIN_NAME").into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: env!("FERROFIN_PLUGIN_DESCRIPTION").into(),
        }
    }

    fn default_config() -> String {
        serde_json::to_string(&Config::default()).unwrap_or_else(|_| "{}".into())
    }

    fn config_pages() -> Vec<ConfigPage> {
        vec![ConfigPage {
            name: "ferrofin-webhook".into(),
            content: include_str!("config_page.html").replace("__PLUGIN_ID__", PLUGIN_ID).into_bytes(),
            enable_in_main_menu: false,
        }]
    }

    /// Destinations are user-configured, so "*" is required for arbitrary webhook URLs
    /// (the host logs a warning for it). Build with `--features strict-egress` to pin
    /// the hosted services only (no generic/self-hosted destinations then).
    fn declared_egress() -> Vec<String> {
        if cfg!(feature = "strict-egress") {
            [
                "discord.com",
                "discordapp.com",
                "hooks.slack.com",
                "api.telegram.org",
                "api.pushover.net",
                "api.pushbullet.com",
                "ntfy.sh",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect()
        } else {
            let list: Vec<String> = env!("FERROFIN_PLUGIN_EGRESS")
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            if list.is_empty() { vec!["*".into()] } else { list }
        }
    }

    // No JS injection into users' browsers.
    fn web_transforms() -> Vec<WebTransform> {
        vec![]
    }

    fn handle_request(request: PluginRequest) -> PluginResponse {
        let path = request.path.trim_end_matches('/');
        match (request.method.to_ascii_uppercase().as_str(), path) {
            ("POST", "/test") => handle_test(&request),
            ("POST", "/sync") => handle_sync(&request),
            _ => json_response(404, json!({ "error": "not found" })),
        }
    }

    fn provider_info() -> Option<ProviderDescriptor> {
        None
    }
    fn remote_images(_item: ItemSummary) -> Result<Vec<ImageCandidate>, String> {
        Ok(vec![])
    }
    fn scan_targets() -> Vec<String> {
        vec![]
    }
    fn scan_media(_item: ItemSummary) -> Result<(), String> {
        Ok(())
    }
    fn tasks() -> Vec<TaskDescriptor> {
        vec![]
    }
    fn run_task(task_id: String) -> Result<(), String> {
        Err(format!("unknown task '{task_id}'"))
    }

    fn on_event(event_name: String, event_json: String) {
        dispatch(&event_name, &event_json);
    }

    fn metadata_lookup(
        _item: ItemSummary,
        _provider_ids: Vec<(String, String)>,
    ) -> Result<Option<MetadataResult>, String> {
        Ok(None)
    }
}

export!(Component);

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_vars(pairs: &[(&str, &str)]) -> Vars {
        let mut v = Vars::new();
        for (k, val) in pairs {
            v.insert((*k).to_string(), (*val).to_string());
        }
        v
    }

    #[test]
    fn discord_json_template_played_and_stopped() {
        let start_tpl = r#"{
            "content": "{{MentionType}}",
            "avatar_url": "{{ServerUrl}}/Users/{{UserId}}/Images/Primary",
            "username": "{{NotificationUsername}}",
            "embeds": [{
                "author": {
                    {{#if_equals ItemType 'Episode'}}
                        "name": "Playback Started • {{{SeriesName}}} S{{SeasonNumber00}}E{{EpisodeNumber00}} ~ {{{Name}}}",
                    {{else}}
                        "name": "Playback Started • {{{Name}}} ({{Year}})",
                    {{/if_equals}}
                    "url": "{{ServerUrl}}/web/#/details?id={{ItemId}}&serverId={{ServerId}}"
                },
                "thumbnail": {
                    "url": "{{ServerUrl}}/Items/{{ItemId}}/Images/Primary"
                },
                "description": "> {{{Overview}}}\n\n``[{{PlaybackPosition}}/{{RunTime}}]``",
                "color": "3394611",
                "footer": {
                    "text": "{{{ServerName}}}",
                    "icon_url": "{{AvatarUrl}}"
                },
                "timestamp": "{{Timestamp}}"
            }]
        }"#;

        let stop_tpl = r#"{
            "content": "{{MentionType}}",
            "avatar_url": "{{ServerUrl}}/Users/{{UserId}}/Images/Primary",
            "username": "{{NotificationUsername}}",
            "embeds": [{
                "author": {
                    {{#if_equals ItemType 'Episode'}}
                        {{#if_equals PlayedToCompletion true}}
                            "name": "Playback Completed • {{{SeriesName}}} S{{SeasonNumber00}}E{{EpisodeNumber00}} ~ {{{Name}}}",
                        {{else}}
                            "name": "Playback Stopped • {{{SeriesName}}} S{{SeasonNumber00}}E{{EpisodeNumber00}} ~ {{{Name}}}",
                        {{/if_equals}}
                    {{else}}
                        {{#if_equals PlayedToCompletion true}}
                            "name": "Playback Completed • {{{Name}}} ({{Year}})",
                        {{else}}
                            "name": "Playback Stopped • {{{Name}}} ({{Year}})",
                        {{/if_equals}}
                    {{/if_equals}}
                    "url": "{{ServerUrl}}/web/#/details?id={{ItemId}}&serverId={{ServerId}}"
                },
                "thumbnail": {
                    "url": "{{ServerUrl}}/Items/{{ItemId}}/Images/Primary"
                },
                "description": "> {{{Overview}}}\n\n``[{{PlaybackPosition}}/{{RunTime}}]``",
                {{#if_equals PlayedToCompletion true}}
                    "color": "3381759",
                {{else}}
                    "color": "15737923",
                {{/if_equals}}
                "footer": {
                    "text": "{{{ServerName}}}",
                    "icon_url": "{{AvatarUrl}}"
                },
                "timestamp": "{{Timestamp}}"
            }]
        }"#;

        let mut d = Destination {
            kind: "discord".into(),
            url: "https://discord.com/api/webhooks/123/abc".into(),
            mention_type: "Here".into(),
            ..Default::default()
        };
        d.templates.insert("PlaybackStart".into(), start_tpl.into());
        d.templates.insert("PlaybackStop".into(), stop_tpl.into());

        let vars = sample_vars(&[
            ("ServerUrl", "https://media.example.com"),
            ("ServerName", "Home & Theater"),
            ("ServerId", "srv1"),
            ("UserId", "u1"),
            ("NotificationUsername", "Alice"),
            ("ItemId", "it1"),
            ("ItemType", "Episode"),
            ("SeriesName", "Tom & Jerry"),
            ("SeasonNumber00", "01"),
            ("EpisodeNumber00", "05"),
            ("Name", "Pilot \"One\""),
            ("Overview", "Line 1 \"quoted\"\nLine 2"),
            ("PlaybackPosition", "00:10:00"),
            ("RunTime", "00:45:00"),
            ("PlayedToCompletion", "true"),
            ("Timestamp", "2026-11-29T00:00:00Z"),
        ]);

        let out_start = build_request(&d, "PlaybackStart", &vars).unwrap().unwrap();
        let json_start: Value = serde_json::from_slice(&out_start.body).unwrap();
        assert_eq!(json_start["content"], "@here");
        assert_eq!(json_start["username"], "Alice");
        assert_eq!(json_start["avatar_url"], "https://media.example.com/Users/u1/Images/Primary");
        assert_eq!(
            json_start["embeds"][0]["author"]["name"],
            "Playback Started • Tom & Jerry S01E05 ~ Pilot \"One\""
        );
        assert_eq!(json_start["embeds"][0]["color"], 3394611);
        assert!(json_start["embeds"][0]["footer"].get("icon_url").is_none());

        let out_stop = build_request(&d, "PlaybackStop", &vars).unwrap().unwrap();
        let json_stop: Value = serde_json::from_slice(&out_stop.body).unwrap();
        assert_eq!(
            json_stop["embeds"][0]["author"]["name"],
            "Playback Completed • Tom & Jerry S01E05 ~ Pilot \"One\""
        );
        assert_eq!(json_stop["embeds"][0]["color"], 3381759);
    }

    #[test]
    fn discord_plain_template_wraps_in_embed() {
        let d = Destination {
            kind: "discord".into(),
            url: "https://discord.com/api/webhooks/123/abc".into(),
            template: "{{Username}} played {{Name}}".into(),
            embed_color: "#FF00AA".into(),
            ..Default::default()
        };
        let vars = sample_vars(&[("Username", "Bob"), ("Name", "Tom & Jerry")]);
        let out = build_request(&d, "PlaybackStart", &vars).unwrap().unwrap();
        let body: Value = serde_json::from_slice(&out.body).unwrap();
        assert_eq!(body["embeds"][0]["description"], "Bob played Tom & Jerry");
        assert_eq!(body["embeds"][0]["color"], 0xFF00AA);
    }

    #[test]
    fn telegram_parse_mode_controls_html_escaping() {
        let vars = sample_vars(&[("Name", "Tom & Jerry")]);
        let d_plain = Destination {
            kind: "telegram".into(),
            token: "tok".into(),
            target: "123".into(),
            template: "Playing {{Name}}".into(),
            ..Default::default()
        };
        let out_plain = build_request(&d_plain, "PlaybackStart", &vars).unwrap().unwrap();
        let body_plain: Value = serde_json::from_slice(&out_plain.body).unwrap();
        assert_eq!(body_plain["text"], "Playing Tom & Jerry");
        assert!(body_plain.get("parse_mode").is_none());

        let d_html = Destination {
            parse_mode: "HTML".into(),
            template: "<b>{{Name}}</b>".into(),
            ..d_plain
        };
        let out_html = build_request(&d_html, "PlaybackStart", &vars).unwrap().unwrap();
        let body_html: Value = serde_json::from_slice(&out_html.body).unwrap();
        assert_eq!(body_html["text"], "<b>Tom &amp; Jerry</b>");
        assert_eq!(body_html["parse_mode"], "HTML");
    }

    #[test]
    fn generic_json_template_escapes_strings() {
        let vars = sample_vars(&[("Name", "Movie \"X\""), ("NotificationType", "PlaybackStart")]);
        let d = Destination {
            kind: "generic".into(),
            url: "https://example.com/hook".into(),
            template: r#"{"event":"{{NotificationType}}","title":"{{{Name}}}"}"#.into(),
            ..Default::default()
        };
        let out = build_request(&d, "PlaybackStart", &vars).unwrap().unwrap();
        let body: Value = serde_json::from_slice(&out.body).unwrap();
        assert_eq!(body["event"], "PlaybackStart");
        assert_eq!(body["title"], "Movie \"X\"");
    }

    #[test]
    fn ferrofin_real_playback_payload_normalizes_and_renders() {
        let start_raw = json!({
            "SessionId": "sess-1",
            "UserId": "u-1",
            "UserName": "Vinay",
            "DeviceName": "Chrome",
            "ClientName": "Jellyfin Web",
            "ItemId": "",
            "PositionTicks": 600_000_000i64,
            "MediaInfo": {
                "Name": "Pilot",
                "SeriesName": "Severance",
                "Artists": [],
                "MediaType": "Video",
                "ExtraType": null
            },
            "Item": {
                "Id": "item-1",
                "ExtraType": null
            }
        });
        let expanded = expand("PlaybackStopped", start_raw);
        assert_eq!(expanded.len(), 1);
        assert_eq!(expanded[0].nt, "PlaybackStop");

        let cfg = Config {
            server_name: "Home".into(),
            server_url: "https://media.example.com/".into(),
            local_url: "http://192.168.1.50:8096/".into(),
            destinations: vec![Destination {
                enabled: true,
                kind: "discord".into(),
                url: "https://discord.com/api/webhooks/1/2".into(),
                notification_types: vec!["PlaybackStart".into(), "PlaybackStop".into()],
                ..Default::default()
            }],
        };

        let vars = build_vars(&cfg, &expanded[0].nt, "PlaybackStopped", &expanded[0].payload);
        assert_eq!(vars.get("Username").map(String::as_str), Some("Vinay"));
        assert_eq!(vars.get("Name").map(String::as_str), Some("Pilot"));
        assert_eq!(vars.get("SeriesName").map(String::as_str), Some("Severance"));
        assert_eq!(vars.get("ServerUrl").map(String::as_str), Some("https://media.example.com"));
        assert_eq!(vars.get("LocalUrl").map(String::as_str), Some("http://192.168.1.50:8096"));
        assert_eq!(vars.get("PlaybackPosition").map(String::as_str), Some("00:01:00"));
        assert!(passes_filters(&cfg.destinations[0], &expanded[0].nt, &vars));

        let out = build_request(&cfg.destinations[0], &expanded[0].nt, &vars).unwrap().unwrap();
        let body: Value = serde_json::from_slice(&out.body).unwrap();
        assert_eq!(
            body["embeds"][0]["description"],
            "Vinay stopped playing Severance - Pilot on Chrome"
        );
    }

    #[test]
    fn discord_per_notification_type_colors() {
        let mut d = Destination {
            kind: "discord".into(),
            url: "https://discord.com/api/webhooks/1/2".into(),
            embed_color: "#112233".into(),
            template: r#"{"embeds":[{"description":"{{Name}}","color":"{{EmbedColor}}"}]}"#.into(),
            ..Default::default()
        };
        d.embed_colors.insert("PlaybackStart".into(), "#00FF00".into());
        d.embed_colors.insert("PlaybackStop".into(), "#FF0000".into());

        let vars = sample_vars(&[("Name", "Test")]);
        let start = build_request(&d, "PlaybackStart", &vars).unwrap().unwrap();
        let stop = build_request(&d, "PlaybackStop", &vars).unwrap().unwrap();
        let added = build_request(&d, "ItemAdded", &vars).unwrap().unwrap();

        let js_start: Value = serde_json::from_slice(&start.body).unwrap();
        let js_stop: Value = serde_json::from_slice(&stop.body).unwrap();
        let js_added: Value = serde_json::from_slice(&added.body).unwrap();

        assert_eq!(js_start["embeds"][0]["color"], 0x00FF00);
        assert_eq!(js_stop["embeds"][0]["color"], 0xFF0000);
        assert_eq!(js_added["embeds"][0]["color"], 0x112233);
    }

    #[test]
    fn path_parsing_and_html_stripping_work() {
        assert_eq!(
            parse_season_episode_from_path("/tv/Severance/Season 01/Severance - S01E05 - Ep.mkv"),
            Some((1, 5))
        );
        assert_eq!(
            parse_season_episode_from_path("D:\\Shows\\Show.2x12.mp4"),
            Some((2, 12))
        );
        assert_eq!(
            strip_html_tags("<p>Mark &amp; Helly&#39;s <b>plan</b>.</p>"),
            "Mark & Helly's plan."
        );
    }

    #[test]
    fn slack_with_per_event_color_formats_attachment() {
        let mut d = Destination {
            kind: "slack".into(),
            url: "https://hooks.slack.com/services/a/b/c".into(),
            template: "{{Username}} played {{Name}}".into(),
            ..Default::default()
        };
        d.embed_colors.insert("PlaybackStart".into(), "#33cc33".into());
        let vars = sample_vars(&[("Username", "Alex"), ("Name", "Pilot")]);
        let out = build_request(&d, "PlaybackStart", &vars).unwrap().unwrap();
        let body: Value = serde_json::from_slice(&out.body).unwrap();
        assert_eq!(body["attachments"][0]["color"], "#33CC33");
        assert_eq!(body["attachments"][0]["text"], "Alex played Pilot");
    }
}
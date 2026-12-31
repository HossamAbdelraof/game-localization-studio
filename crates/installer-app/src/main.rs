#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Game Language Installer: shows both online platform translations and local
//! translation packs, installs them with verified backups, and restores originals.
use eframe::egui;
use game_translation_adapters::{InstalledGame, game_title, installed_games, resolve_game_root};
use game_translation_app_ui::{MUTED, OK, WARN};
use game_translation_catalog_core::{CatalogClient, PackSummary};
use game_translation_installer_core::{
    BACKUP_FOLDER, InstalledPackStatus, Restored, install_pack, installed_status,
    read_archive_manifest, restore_originals, set_aside_backups,
};
use game_translation_lab_core::{CharacterProfile, Gender, sanitize_wiki_avatar_url, visual_text};
use game_translation_pack::{game_id_from_title, read_pack, sha256_hex};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender, channel},
    time::Duration,
};

/// Set `CATALOG_URL` when building a release that talks to a hosted catalog.
const DEFAULT_CATALOG: &str = match option_env!("CATALOG_URL") {
    Some(url) if !url.is_empty() => url,
    _ => "https://game-localization-studio.vercel.app",
};

/// Max local zip size read during directory scanning (512 MiB).
const MAX_LOCAL_SCAN_BYTES: u64 = 512 * 1024 * 1024;
/// Max character avatar image size (2 MiB).
const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;
const AVATAR_USER_AGENT: &str = "GameTranslationLab/1.0";

const ACCENT_LOCAL: egui::Color32 = egui::Color32::from_rgb(120, 185, 255);
const ACCENT_BOTH: egui::Color32 = egui::Color32::from_rgb(180, 145, 255);
const ACCENT_DIALECT: egui::Color32 = egui::Color32::from_rgb(142, 198, 255);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilterTab {
    All,
    Platform,
    Local,
    Installed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PackSource {
    Local,
    Platform,
    LocalAndPlatform,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalPack {
    path: PathBuf,
    game_id: String,
    game_title: String,
    locale: String,
    release: String,
    dialect: Option<String>,
    sha256: String,
    archive_bytes: u64,
    has_renpy_scripts: bool,
    file_count: usize,
    characters: Vec<CharacterProfile>,
}

#[derive(Clone, Debug, Default)]
struct LocalScan {
    packs: Vec<LocalPack>,
    rejected: Vec<(PathBuf, String)>,
}

struct Game {
    id: String,
    info: InstalledGame,
    installed: Result<Vec<InstalledPackStatus>, String>,
}

impl Game {
    fn new(info: InstalledGame) -> Self {
        let installed = installed_status(&info.path, &info.path.join(BACKUP_FOLDER));
        Self { id: game_id_from_title(&info.title), info, installed }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Availability {
    Install,
    Installed,
    Update,
    Repair,
}

#[derive(Clone, Debug)]
struct TranslationEntry {
    game_id: String,
    game_title: String,
    locale: String,
    source: PackSource,
    platform: Option<PackSummary>,
    local: Option<LocalPack>,
    installed: Option<InstalledPackStatus>,
}

impl TranslationEntry {
    fn status(&self) -> Availability {
        match &self.installed {
            None => Availability::Install,
            Some(inst) if inst.broken => Availability::Repair,
            Some(inst) => {
                if let Some(pack) = &self.platform {
                    if pack.sha256.eq_ignore_ascii_case(&inst.pack_sha256) {
                        Availability::Installed
                    } else {
                        Availability::Update
                    }
                } else if let Some(local) = &self.local {
                    if local.sha256.eq_ignore_ascii_case(&inst.pack_sha256) {
                        Availability::Installed
                    } else {
                        Availability::Update
                    }
                } else {
                    Availability::Installed
                }
            }
        }
    }

    fn matches_tab(&self, tab: FilterTab) -> bool {
        match tab {
            FilterTab::All => true,
            FilterTab::Platform => self.platform.is_some(),
            FilterTab::Local => self.local.is_some() || (self.installed.is_some() && self.platform.is_none()),
            FilterTab::Installed => self.installed.is_some(),
        }
    }

    fn local_differs_from_installed(&self) -> bool {
        let Some(local) = &self.local else { return false };
        match &self.installed {
            None => true,
            Some(inst) => inst.broken || !local.sha256.eq_ignore_ascii_case(&inst.pack_sha256),
        }
    }

    fn platform_differs_from_installed(&self) -> bool {
        let Some(pack) = &self.platform else { return false };
        match &self.installed {
            None => true,
            Some(inst) => inst.broken || !pack.sha256.eq_ignore_ascii_case(&inst.pack_sha256),
        }
    }
}

#[cfg(test)]
fn availability(installed: &[InstalledPackStatus], pack: &PackSummary) -> Availability {
    let entry = TranslationEntry {
        game_id: pack.game_id.clone(),
        game_title: pack.game_title.clone(),
        locale: pack.locale.clone(),
        source: PackSource::Platform,
        platform: Some(pack.clone()),
        local: None,
        installed: installed.iter().find(|p| p.locale == pack.locale).cloned(),
    };
    entry.status()
}

/// Merge platform packs, local packs, and installed statuses for one game.
fn entries_for_game(
    game_id: &str,
    game_title: &str,
    platform_packs: &[PackSummary],
    local_packs: &[LocalPack],
    installed: &[InstalledPackStatus],
) -> Vec<TranslationEntry> {
    let mut by_locale: BTreeMap<String, TranslationEntry> = BTreeMap::new();

    for pack in platform_packs.iter().filter(|p| p.game_id == game_id) {
        let key = pack.locale.to_lowercase();
        let entry = by_locale.entry(key).or_insert_with(|| TranslationEntry {
            game_id: game_id.to_owned(),
            game_title: if pack.game_title.is_empty() { game_title.to_owned() } else { pack.game_title.clone() },
            locale: pack.locale.clone(),
            source: PackSource::Platform,
            platform: None,
            local: None,
            installed: None,
        });
        entry.platform = Some(pack.clone());
    }

    for local in local_packs.iter().filter(|l| l.game_id == game_id) {
        let key = local.locale.to_lowercase();
        let entry = by_locale.entry(key).or_insert_with(|| TranslationEntry {
            game_id: game_id.to_owned(),
            game_title: if local.game_title.is_empty() { game_title.to_owned() } else { local.game_title.clone() },
            locale: local.locale.clone(),
            source: PackSource::Local,
            platform: None,
            local: None,
            installed: None,
        });
        // Prefer the first scanned local pack (or keep matching installed if multiple exist).
        if entry.local.is_none() {
            entry.local = Some(local.clone());
        }
    }

    for inst in installed {
        let key = inst.locale.to_lowercase();
        let entry = by_locale.entry(key).or_insert_with(|| TranslationEntry {
            game_id: game_id.to_owned(),
            game_title: game_title.to_owned(),
            locale: inst.locale.clone(),
            source: PackSource::Local,
            platform: None,
            local: None,
            installed: None,
        });
        entry.installed = Some(inst.clone());
    }

    for entry in by_locale.values_mut() {
        entry.source = match (&entry.local, &entry.platform) {
            (Some(_), Some(_)) => PackSource::LocalAndPlatform,
            (None, Some(_)) => PackSource::Platform,
            (Some(_), None) | (None, None) => PackSource::Local,
        };
    }

    by_locale.into_values().collect()
}

/// Merge platform and local packs for games that were not auto-detected.
fn entries_for_undetected(
    detected_ids: &[String],
    platform_packs: &[PackSummary],
    local_packs: &[LocalPack],
) -> Vec<TranslationEntry> {
    let mut by_key: BTreeMap<(String, String), TranslationEntry> = BTreeMap::new();

    for pack in platform_packs.iter().filter(|p| !detected_ids.iter().any(|id| id == &p.game_id)) {
        let key = (pack.game_id.clone(), pack.locale.to_lowercase());
        let entry = by_key.entry(key).or_insert_with(|| TranslationEntry {
            game_id: pack.game_id.clone(),
            game_title: pack.game_title.clone(),
            locale: pack.locale.clone(),
            source: PackSource::Platform,
            platform: None,
            local: None,
            installed: None,
        });
        entry.platform = Some(pack.clone());
    }

    for local in local_packs.iter().filter(|l| !detected_ids.iter().any(|id| id == &l.game_id)) {
        let key = (local.game_id.clone(), local.locale.to_lowercase());
        let entry = by_key.entry(key).or_insert_with(|| TranslationEntry {
            game_id: local.game_id.clone(),
            game_title: local.game_title.clone(),
            locale: local.locale.clone(),
            source: PackSource::Local,
            platform: None,
            local: None,
            installed: None,
        });
        if entry.local.is_none() {
            entry.local = Some(local.clone());
        }
    }

    for entry in by_key.values_mut() {
        entry.source = match (&entry.local, &entry.platform) {
            (Some(_), Some(_)) => PackSource::LocalAndPlatform,
            (None, Some(_)) => PackSource::Platform,
            (Some(_), None) | (None, None) => PackSource::Local,
        };
    }

    let mut out: Vec<TranslationEntry> = by_key.into_values().collect();
    out.sort_by(|a, b| {
        a.game_title
            .to_lowercase()
            .cmp(&b.game_title.to_lowercase())
            .then_with(|| a.locale.cmp(&b.locale))
    });
    out
}

fn primary_local_packs_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("GameTranslationLab").join("packs")
}

fn local_pack_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![primary_local_packs_dir()];
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let beside = parent.join("packs");
        if !dirs.iter().any(|d| d == &beside) {
            dirs.push(beside);
        }
    }
    dirs
}

/// Safely inspect a `.zip` file using `pack-format::read_pack` without extracting
/// anything to disk. Unsafe, malformed, or tampered zips are rejected cleanly.
fn inspect_local_pack(path: &Path) -> Result<LocalPack, String> {
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_LOCAL_SCAN_BYTES {
        return Err("pack archive is too large".into());
    }
    let raw = fs::read(path).map_err(|e| e.to_string())?;
    let (manifest, _) = read_pack(&raw)?;
    let has_renpy_scripts = manifest
        .files
        .iter()
        .any(|f| f.path.to_ascii_lowercase().ends_with(".rpy"));
    let game_title = if manifest.game_title.trim().is_empty() {
        manifest.game_id.clone()
    } else {
        manifest.game_title.clone()
    };
    Ok(LocalPack {
        path: path.to_path_buf(),
        game_id: manifest.game_id,
        game_title,
        locale: manifest.locale,
        release: manifest.release,
        dialect: manifest.dialect,
        sha256: sha256_hex(&raw),
        archive_bytes: raw.len() as u64,
        has_renpy_scripts,
        file_count: manifest.files.len(),
        characters: manifest.characters,
    })
}

fn scan_local_packs_in(dirs: &[PathBuf]) -> LocalScan {
    let mut scan = LocalScan { packs: Vec::new(), rejected: Vec::new() };
    let mut seen: Vec<(String, String, String)> = Vec::new();

    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            })
            .collect();
        paths.sort();

        for path in paths {
            match inspect_local_pack(&path) {
                Ok(pack) => {
                    let dedup = (pack.game_id.clone(), pack.locale.to_lowercase(), pack.sha256.clone());
                    if !seen.contains(&dedup) {
                        seen.push(dedup);
                        scan.packs.push(pack);
                    }
                }
                Err(error) => {
                    scan.rejected.push((path, error));
                }
            }
        }
    }

    scan.packs.sort_by(|a, b| {
        a.game_title
            .to_lowercase()
            .cmp(&b.game_title.to_lowercase())
            .then_with(|| a.locale.cmp(&b.locale))
            .then_with(|| b.release.cmp(&a.release))
    });
    scan
}

fn import_zip_to_local_dir(source_zip: &Path, dest_dir: &Path) -> Result<LocalPack, String> {
    // Validate first with full pack-format anti-malware validation before copying.
    let mut pack = inspect_local_pack(source_zip)?;
    fs::create_dir_all(dest_dir).map_err(|e| format!("{}: {e}", dest_dir.display()))?;
    let safe_release: String = pack
        .release
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    let safe_locale: String = pack
        .locale
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' })
        .collect();
    let filename = format!("{}-{}-{}.zip", pack.game_id, safe_locale, safe_release);
    let dest = dest_dir.join(filename);
    if dest != source_zip {
        fs::copy(source_zip, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    pack.path = dest;
    Ok(pack)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreviewTarget {
    key: String,
    game_id: String,
    game_title: String,
    locale: String,
    platform_pack_id: Option<String>,
    local_characters: Vec<CharacterProfile>,
}

impl PreviewTarget {
    fn from_entry(entry: &TranslationEntry) -> Self {
        Self {
            key: format!("{}::{}", entry.game_id, entry.locale.to_lowercase()),
            game_id: entry.game_id.clone(),
            game_title: entry.game_title.clone(),
            locale: entry.locale.clone(),
            platform_pack_id: entry.platform.as_ref().map(|p| p.pack_id.clone()),
            local_characters: entry
                .local
                .as_ref()
                .map(|l| l.characters.clone())
                .unwrap_or_default(),
        }
    }
}

enum PackDetailState {
    Loading,
    Ready(Vec<CharacterProfile>),
    Error(String),
}

enum AvatarState {
    Loading,
    Loaded(egui::TextureHandle),
    Missing,
}

fn is_local_catalog(url: &str) -> bool {
    let host = url.strip_prefix("http://").unwrap_or_default();
    let host = host.split(['/', '?', '#']).next().unwrap_or_default();
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    host == "[::1]" || matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

fn is_allowed_catalog_base(url: &str) -> bool {
    url.starts_with("https://") || is_local_catalog(url)
}

fn url_encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn normalize_raster_mime(content_type: Option<&str>) -> Option<&'static str> {
    let raw = content_type?.split(';').next()?.trim().to_ascii_lowercase();
    match raw.as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/webp" => Some("image/webp"),
        "image/gif" => Some("image/gif"),
        _ => None,
    }
}

fn decode_avatar_image(bytes: &[u8]) -> Option<egui::ColorImage> {
    if bytes.is_empty() || bytes.len() > MAX_AVATAR_BYTES {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let thumb = img.resize_to_fill(88, 88, image::imageops::FilterType::Triangle);
    let rgba = thumb.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        rgba.as_raw(),
    ))
}

fn read_avatar_response(resp: reqwest::blocking::Response) -> Option<egui::ColorImage> {
    if !resp.status().is_success() {
        return None;
    }
    normalize_raster_mime(
        resp.headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
    )?;
    if let Some(len) = resp.content_length()
        && len > MAX_AVATAR_BYTES as u64
    {
        return None;
    }
    let mut bytes = Vec::new();
    resp.take((MAX_AVATAR_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    decode_avatar_image(&bytes)
}

fn fetch_platform_pack_characters(
    catalog_url: &str,
    pack_id: &str,
) -> Result<Vec<CharacterProfile>, String> {
    let base = catalog_url.trim().trim_end_matches('/');
    if !is_allowed_catalog_base(base) {
        return Err("a catalog on the network requires an https:// address".into());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(AVATAR_USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!("{base}/api/library/packs/{}", url_encode_component(pack_id));
    let resp = client
        .get(url)
        .send()
        .map_err(|e| format!("catalog is unreachable: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let reason: String = resp.text().unwrap_or_default().chars().take(200).collect();
        return Err(format!("catalog answered {status}: {reason}"));
    }
    let value: serde_json::Value = resp.json().map_err(|e| e.to_string())?;
    let raw_chars = value
        .get("manifest")
        .and_then(|m| m.get("characters"))
        .cloned()
        .unwrap_or_else(|| serde_json::Value::Array(Vec::new()));
    let mut characters: Vec<CharacterProfile> =
        serde_json::from_value(raw_chars).map_err(|e| e.to_string())?;
    for ch in &mut characters {
        ch.avatar_url = ch.avatar_url.as_deref().and_then(sanitize_wiki_avatar_url);
    }
    Ok(characters)
}

fn extract_mediawiki_thumbnail(resp: &serde_json::Value) -> Option<String> {
    let pages = resp.get("query")?.get("pages")?.as_object()?;
    let mut ordered: Vec<(i64, &serde_json::Value)> = pages
        .values()
        .map(|p| (p.get("index").and_then(|v| v.as_i64()).unwrap_or(i64::MAX), p))
        .collect();
    ordered.sort_by_key(|(idx, _)| *idx);
    for (_, page) in ordered {
        if page.get("missing").is_some() {
            continue;
        }
        let raw = page
            .get("thumbnail")
            .and_then(|t| t.get("source"))
            .and_then(|s| s.as_str())
            .or_else(|| {
                page.get("original")
                    .and_then(|o| o.get("source"))
                    .and_then(|s| s.as_str())
            });
        if let Some(valid) = raw.and_then(sanitize_wiki_avatar_url) {
            return Some(valid);
        }
    }
    None
}

fn lookup_wikipedia_avatar(game_title: &str, character_name: &str) -> Option<String> {
    let character = character_name.trim();
    if character.is_empty() || character.len() > 120 {
        return None;
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent(AVATAR_USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let base = "https://en.wikipedia.org/w/api.php";
    let direct_url = format!(
        "{base}?action=query&prop=pageimages&piprop=thumbnail&pithumbsize=320&redirects=1&format=json&titles={}",
        url_encode_component(character)
    );
    if let Ok(resp) = client.get(direct_url).send()
        && resp.status().is_success()
        && let Ok(json) = resp.json::<serde_json::Value>()
        && let Some(hit) = extract_mediawiki_thumbnail(&json)
    {
        return Some(hit);
    }
    let game = game_title.trim();
    let query = if game.is_empty() {
        character.to_owned()
    } else {
        format!("{character} {game}")
    };
    let search_url = format!(
        "{base}?action=query&generator=search&gsrsearch={}&gsrlimit=3&prop=pageimages&piprop=thumbnail&pithumbsize=320&format=json",
        url_encode_component(&query)
    );
    let resp = client.get(search_url).send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json = resp.json::<serde_json::Value>().ok()?;
    extract_mediawiki_thumbnail(&json)
}

fn download_validated_avatar(base: &str, catalog_ok: bool, safe_url: &str) -> Option<egui::ColorImage> {
    // 1. Try catalog image proxy first (caches thumbnails and avoids wiki hotlink blocks).
    if catalog_ok
        && let Ok(client) = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(8))
            .user_agent(AVATAR_USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
    {
        let proxy_url = format!("{base}/api/wiki/image?url={}", url_encode_component(safe_url));
        if let Ok(resp) = client
            .get(proxy_url)
            .header("Accept", "image/webp,image/png,image/jpeg,image/gif,*/*;q=0.5")
            .send()
            && let Some(img) = read_avatar_response(resp)
        {
            return Some(img);
        }
    }

    // 2. Fallback: fetch directly from the validated trusted wiki image host.
    let direct_client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent(AVATAR_USER_AGENT)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 3 {
                return attempt.error("too many redirects");
            }
            if sanitize_wiki_avatar_url(attempt.url().as_str()).is_some() {
                attempt.follow()
            } else {
                attempt.error("redirect to untrusted host")
            }
        }))
        .build()
        .ok()?;
    let resp = direct_client
        .get(safe_url)
        .header("Accept", "image/webp,image/png,image/jpeg,image/gif,*/*;q=0.5")
        .send()
        .ok()?;
    read_avatar_response(resp)
}

fn fetch_character_avatar(
    catalog_url: &str,
    game_title: &str,
    character_name: &str,
    avatar_url: Option<String>,
) -> Option<egui::ColorImage> {
    let base = catalog_url.trim().trim_end_matches('/');
    let catalog_ok = is_allowed_catalog_base(base);

    let mut validated_url = avatar_url.as_deref().and_then(sanitize_wiki_avatar_url);

    if validated_url.is_none() && catalog_ok {
        if let Ok(client) = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(6))
            .user_agent(AVATAR_USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            let url = format!(
                "{base}/api/wiki/avatar?game={}&character={}",
                url_encode_component(game_title),
                url_encode_component(character_name)
            );
            if let Ok(resp) = client.get(url).send()
                && resp.status().is_success()
                && let Ok(json) = resp.json::<serde_json::Value>()
            {
                validated_url = json["avatar_url"].as_str().and_then(sanitize_wiki_avatar_url);
            }
        }
    }

    if let Some(ref safe_url) = validated_url
        && let Some(img) = download_validated_avatar(base, catalog_ok, safe_url)
    {
        return Some(img);
    }

    // Fallback: if Fandom CDN returned HTTP 403 (Cloudflare) or no URL was available,
    // look up English Wikipedia (`thumb.wikimedia.org` / `upload.wikimedia.org`) directly.
    let wiki_url = lookup_wikipedia_avatar(game_title, character_name)?;
    if validated_url.as_deref() == Some(wiki_url.as_str()) {
        return None;
    }
    download_validated_avatar(base, catalog_ok, &wiki_url)
}

fn character_display_name(ch: &CharacterProfile) -> String {
    ch.source_names
        .first()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| ch.id.clone())
}

fn character_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [] => "?".into(),
        [single] => single.chars().take(2).collect::<String>().to_uppercase(),
        [first, second, ..] => {
            let mut out = String::new();
            if let Some(c) = first.chars().next() {
                out.extend(c.to_uppercase());
            }
            if let Some(c) = second.chars().next() {
                out.extend(c.to_uppercase());
            }
            out
        }
    }
}

fn avatar_badge_color(name: &str) -> egui::Color32 {
    const PALETTE: [(u8, u8, u8); 6] = [
        (58, 92, 138),
        (94, 72, 136),
        (52, 112, 108),
        (132, 86, 62),
        (78, 104, 74),
        (120, 74, 104),
    ];
    let hash = name.bytes().fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    let (r, g, b) = PALETTE[hash % PALETTE.len()];
    egui::Color32::from_rgb(r, g, b)
}

fn dialect_display_label(accent_id: &str, english: bool) -> String {
    let (en, ar) = match accent_id.trim() {
        "egyptian_arabic" => ("Egyptian Arabic", "مصري"),
        "gulf_arabic" => ("Gulf Arabic", "خليجي"),
        "najdi_arabic" => ("Najdi Arabic", "نجدي"),
        "hijazi_arabic" => ("Hijazi Arabic", "حجازي"),
        "levantine_arabic" => ("Levantine Arabic", "شامي"),
        "iraqi_arabic" => ("Iraqi Arabic", "عراقي"),
        "maghrebi_arabic" => ("Maghrebi Arabic", "مغاربي"),
        "refined_arabic" => ("Refined Literary Arabic", "فصحى أدبية"),
        "modern_standard" => ("Modern Standard Arabic", "فصحى معاصرة"),
        "direct_arabic" => ("Direct Arabic", "عربية مباشرة"),
        other => {
            let pretty = other.replace(['_', '-'], " ");
            return if english { pretty } else { arabic(&pretty) };
        }
    };
    if english { en.to_owned() } else { arabic(ar) }
}

fn gender_display_label(gender: &Gender, english: bool) -> Option<String> {
    let (en, ar) = match gender {
        Gender::Female => ("Female", "أنثى"),
        Gender::Male => ("Male", "ذكر"),
        Gender::NonBinary => ("Non-binary", "محايد"),
        Gender::Unknown => return None,
    };
    Some(if english { en.to_owned() } else { arabic(ar) })
}

fn paint_avatar(ui: &mut egui::Ui, state: Option<&AvatarState>, name: &str, size: f32) {
    let rounding = egui::CornerRadius::same((size * 0.5).round().min(255.0) as u8);
    let desired = egui::vec2(size, size);
    match state {
        Some(AvatarState::Loaded(tex)) => {
            let response = ui.add(
                egui::Image::from_texture((tex.id(), tex.size_vec2()))
                    .fit_to_exact_size(desired)
                    .corner_radius(rounding),
            );
            ui.painter().rect_stroke(
                response.rect,
                rounding,
                egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(45)),
                egui::StrokeKind::Inside,
            );
        }
        _ => {
            let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
            let bg = avatar_badge_color(name);
            ui.painter().rect_filled(rect, rounding, bg);
            ui.painter().rect_stroke(
                rect,
                rounding,
                egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(55)),
                egui::StrokeKind::Inside,
            );
            let initials = character_initials(name);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                initials,
                egui::FontId::proportional((size * 0.36).max(11.0)),
                egui::Color32::WHITE,
            );
        }
    }
}

enum Msg {
    Games(Vec<Game>),
    LocalPacks(LocalScan),
    Catalog(Result<Vec<PackSummary>, String>),
    PackCharacters(String, Result<Vec<CharacterProfile>, String>),
    Avatar(String, Option<egui::ColorImage>),
    Installed(Result<usize, String>),
    Restored(Result<Restored, String>),
}

enum Action {
    InstallPlatform(PathBuf, PackSummary),
    InstallPlatformIntoFolder(PackSummary),
    InstallLocal(PathBuf, LocalPack),
    InstallLocalIntoFolder(LocalPack),
    InstallZip(PathBuf, String),
    ImportLocalZip,
    Restore(PathBuf),
    RemoveFolder(PathBuf),
    ResetRecord(PathBuf),
    TogglePreview(PreviewTarget),
}

struct Status {
    /// Already translated and shaped for display.
    text: String,
    /// The technical message behind a problem, in English.
    detail: String,
    problem: bool,
    /// A game whose install record or backups can be set aside.
    reset: Option<PathBuf>,
}

/// What a technical error means for the user and what to do next.
fn advice(error: &str) -> (&'static str, &'static str) {
    const ADVICE: [(&[&str], &str, &str); 11] = [
        (&["different game version"], "This translation is for another version of the game. Update the game, or wait for a new translation.", "هذه الترجمة لإصدار آخر من اللعبة. حدّث اللعبة أو انتظر ترجمة جديدة."),
        (&["changed since install"], "The game changed after the install. Press Restore original files, then install again.", "تغيّرت ملفات اللعبة بعد التثبيت. اضغط «استعادة الملفات الأصلية» ثم ثبّت من جديد."),
        (&["original backup", "backup exists without journal", "already matches translation"], "The saved originals cannot be trusted. Verify the game files in its store, reset the install record, then install again.", "النسخ الأصلية المحفوظة غير موثوقة. تحقق من ملفات اللعبة من المتجر، ثم أعد ضبط سجل التثبيت وثبّت من جديد."),
        (&["requires an https://"], "Use a database address that starts with https://", "استخدم عنوان قاعدة بيانات يبدأ بـ https://"),
        (&["unreachable", "catalog answered"], "The database did not answer. Check the connection and the address, or install from a local ZIP pack.", "قاعدة البيانات لا ترد. تأكد من الاتصال والعنوان، أو ثبّت من حزمة ZIP محلية."),
        (&["executable", "unsafe pack path", "disallowed pack file", "malware", "magic", "forbidden", "symlink", "zip bomb", "compression ratio", "nested archive", "encrypted", "unmanifested", "unsafe ren'py", "blocked"], "This pack failed security verification and was refused. Do not use it.", "فشلت هذه الحزمة في فحص الأمان ورُفضت. لا تستخدمها."),
        (&["too large", "too many entries"], "This pack is too large for the installer.", "هذه الحزمة أكبر من الحد المسموح."),
        (&["checksum", "Zip", "zip", "manifest", "patch size", "pack file missing"], "The pack file is damaged. Download it again.", "ملف الحزمة تالف. حمّله مرة أخرى."),
        (&["game file is missing"], "A game file is missing. Check that this is the right game folder.", "ملف من ملفات اللعبة غير موجود. تأكد أن هذا هو مجلد اللعبة الصحيح."),
        (&["os error 5)", "os error 32)", "os error 33)"], "A file is locked. Close the game and its launcher; if it persists, run the installer as administrator.", "أحد الملفات مقفل. أغلق اللعبة ومتجرها، وإن تكرر الخطأ شغّل المثبّت كمسؤول."),
        (&["os error 112)"], "The disk is full. Free some space and try again.", "القرص ممتلئ. وفّر مساحة ثم أعد المحاولة."),
    ];
    ADVICE
        .iter()
        .find(|(needles, ..)| needles.iter().any(|n| error.to_lowercase().contains(&n.to_lowercase())))
        .map_or(("Close the game and try again.", "أغلق اللعبة ثم أعد المحاولة."), |&(_, en, ar)| (en, ar))
}

/// Shaped text is in display order, so it must be broken into lines before
/// shaping or egui would wrap it bottom to top.
fn arabic(text: &str) -> String {
    let mut wrapped = String::new();
    let mut width = 0;
    for word in text.split(' ') {
        let length = word.chars().count();
        if width > 0 && width + length > 80 {
            wrapped.push('\n');
            width = 0;
        } else if width > 0 {
            wrapped.push(' ');
            width += 1;
        }
        wrapped.push_str(word);
        width += length;
    }
    visual_text(&wrapped)
}

/// A wrapping row that starts from the right in Arabic.
fn row(ui: &mut egui::Ui, english: bool, add: impl FnOnce(&mut egui::Ui)) {
    let layout = if english {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::right_to_left(egui::Align::Center)
    };
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, layout.with_main_wrap(true), add);
}

/// A column aligned to the reading side.
fn column(ui: &mut egui::Ui, english: bool, add: impl FnOnce(&mut egui::Ui)) {
    let align = if english { egui::Align::Min } else { egui::Align::Max };
    ui.with_layout(egui::Layout::top_down(align), add);
}

struct InstallerApp {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    english: bool,
    busy: bool,
    /// The game being changed, for the advice shown if it fails.
    working: Option<PathBuf>,
    status: Option<Status>,
    games: Option<Vec<Game>>,
    local_scan: Option<LocalScan>,
    /// Folders added by hand, kept between runs.
    folders: Vec<PathBuf>,
    catalog_url: String,
    /// The address the shown listing came from.
    loaded_url: String,
    catalog: Option<Result<Vec<PackSummary>, String>>,
    search: String,
    filter_tab: FilterTab,
    preview: Option<PreviewTarget>,
    selected_character_id: Option<String>,
    platform_characters: HashMap<String, PackDetailState>,
    avatars: HashMap<String, AvatarState>,
}

fn settings_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("GameLanguageInstaller").join("settings.json")
}

fn find_games(folders: &[PathBuf]) -> Vec<Game> {
    let mut found = installed_games();
    for folder in folders.iter().filter(|f| f.is_dir()) {
        let path = resolve_game_root(folder);
        if !found.iter().any(|g| g.path == path) {
            found.push(InstalledGame { title: game_title(&path), store: "", path });
        }
    }
    found.into_iter().map(Game::new).collect()
}

impl InstallerApp {
    fn new() -> Self {
        let (tx, rx) = channel();
        let saved: serde_json::Value =
            fs::read(settings_path()).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        Self {
            tx,
            rx,
            english: saved["english"].as_bool().unwrap_or(false),
            busy: false,
            working: None,
            status: None,
            games: None,
            local_scan: None,
            folders: serde_json::from_value(saved["folders"].clone()).unwrap_or_default(),
            catalog_url: saved["catalog_url"].as_str().filter(|u| !u.is_empty()).unwrap_or(DEFAULT_CATALOG).into(),
            loaded_url: String::new(),
            catalog: None,
            search: String::new(),
            filter_tab: FilterTab::All,
            preview: None,
            selected_character_id: None,
            platform_characters: HashMap::new(),
            avatars: HashMap::new(),
        }
    }

    fn save_settings(&self) {
        let path = settings_path();
        let _ = path.parent().map(fs::create_dir_all);
        let value = serde_json::json!({"english": self.english, "folders": self.folders, "catalog_url": self.catalog_url});
        let _ = fs::write(path, serde_json::to_vec_pretty(&value).unwrap_or_default());
    }

    fn t(&self, en: &str, ar: &str) -> String {
        if self.english { en.to_owned() } else { arabic(ar) }
    }

    fn spawn(&self, ctx: &egui::Context, work: impl FnOnce() -> Msg + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.catalog = None;
        self.platform_characters.clear();
        self.loaded_url = self.catalog_url.clone();
        self.refresh_games(ctx);
        self.refresh_local_packs(ctx);
        let client = CatalogClient::new(&self.catalog_url);
        self.spawn(ctx, move || Msg::Catalog(client.list_packs(None)));
    }

    fn refresh_games(&self, ctx: &egui::Context) {
        let folders = self.folders.clone();
        self.spawn(ctx, move || Msg::Games(find_games(&folders)));
    }

    fn refresh_local_packs(&self, ctx: &egui::Context) {
        let dirs = local_pack_dirs();
        self.spawn(ctx, move || Msg::LocalPacks(scan_local_packs_in(&dirs)));
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Msg::Games(games) => self.games = Some(games),
                Msg::LocalPacks(scan) => self.local_scan = Some(scan),
                Msg::Catalog(result) => self.catalog = Some(result),
                Msg::PackCharacters(pack_id, result) => {
                    let state = match result {
                        Ok(chars) => PackDetailState::Ready(chars),
                        Err(err) => PackDetailState::Error(err),
                    };
                    self.platform_characters.insert(pack_id, state);
                }
                Msg::Avatar(key, img) => {
                    let state = match img {
                        Some(color_img) => {
                            let handle = ctx.load_texture(
                                format!("avatar:{key}"),
                                color_img,
                                egui::TextureOptions::LINEAR,
                            );
                            AvatarState::Loaded(handle)
                        }
                        None => AvatarState::Missing,
                    };
                    self.avatars.insert(key, state);
                }
                Msg::Installed(result) => {
                    let done = result.map(|files| {
                        let base = self.t("Translation installed", "تم تثبيت الترجمة");
                        let count = self.t(&format!("{files} file(s)"), &format!("{files} ملف"));
                        format!("{base} ({count})")
                    });
                    self.finished(ctx, done, "Install stopped", "توقف التثبيت");
                }
                Msg::Restored(result) => {
                    let done = result.map(|done| {
                        let text = self.t("Original files restored", "تمت استعادة الملفات الأصلية");
                        if done.skipped.is_empty() {
                            return text;
                        }
                        let kept = self.t("Files changed by a game update were left as they are", "ملفات غيّرها تحديث اللعبة تُركت كما هي");
                        format!("{text}\n{kept}: {}", done.skipped.join(", "))
                    });
                    self.finished(ctx, done, "Restore stopped", "توقفت الاستعادة");
                }
            }
        }
    }

    fn finished(&mut self, ctx: &egui::Context, result: Result<String, String>, en_error: &str, ar_error: &str) {
        self.busy = false;
        let game = self.working.take();
        match result {
            Ok(text) => self.status = Some(Status { text, detail: String::new(), problem: false, reset: None }),
            Err(error) => self.fail(en_error, ar_error, error, game),
        }
        self.refresh_games(ctx);
        self.refresh_local_packs(ctx);
    }

    fn fail(&mut self, en: &str, ar: &str, error: String, game: Option<PathBuf>) {
        let (hint_en, hint_ar) = advice(&error);
        let text = format!("{}\n{}", self.t(en, ar), self.t(hint_en, hint_ar));
        let reset = game.filter(|_| {
            ["original backup", "backup exists without journal", "already matches translation"]
                .iter()
                .any(|n| error.contains(n))
        });
        self.status = Some(Status { text, detail: error, problem: true, reset });
    }

    fn confirm_renpy_if_needed(&self, has_scripts: bool) -> bool {
        !has_scripts
            || self.confirm(
                "This pack contains Ren'Py scripts, which run code inside the game. Install it only if you trust who sent it. Continue?",
                "هذه الحزمة تحتوي على ملفات Ren'Py تشغّل أوامر داخل اللعبة. لا تثبتها إلا إذا كنت تثق بمصدرها. هل تريد المتابعة؟",
            )
    }

    fn perform(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::InstallPlatform(game, pack) => {
                self.working = Some(game.clone());
                let client = CatalogClient::new(&self.catalog_url);
                self.start("Downloading and installing…", "جارٍ التحميل والتثبيت…");
                self.spawn(ctx, move || {
                    Msg::Installed(client.download(&pack).and_then(|zip| install_pack(&zip, &game, &game.join(BACKUP_FOLDER))))
                });
            }
            Action::InstallPlatformIntoFolder(pack) => {
                let Some(folder) = rfd::FileDialog::new().pick_folder() else { return };
                let game = resolve_game_root(&folder);
                if game_id_from_title(&game_title(&game)) != pack.game_id && !self.confirm_other_game(&pack.game_title, &game) {
                    return;
                }
                if !self.folders.contains(&folder) {
                    self.folders.push(folder);
                    self.save_settings();
                }
                self.perform(Action::InstallPlatform(game, pack), ctx);
            }
            Action::InstallLocal(game, pack) => {
                if !self.confirm_renpy_if_needed(pack.has_renpy_scripts) {
                    return;
                }
                self.working = Some(game.clone());
                let zip_path = pack.path;
                self.start("Validating and installing local pack…", "جارٍ فحص وتثبيت الحزمة المحلية…");
                self.spawn(ctx, move || {
                    let zip = fs::read(&zip_path).map_err(|e| e.to_string());
                    Msg::Installed(zip.and_then(|zip| install_pack(&zip, &game, &game.join(BACKUP_FOLDER))))
                });
            }
            Action::InstallLocalIntoFolder(pack) => {
                let Some(folder) = rfd::FileDialog::new().pick_folder() else { return };
                let game = resolve_game_root(&folder);
                if game_id_from_title(&game_title(&game)) != pack.game_id && !self.confirm_other_game(&pack.game_title, &game) {
                    return;
                }
                if !self.folders.contains(&folder) {
                    self.folders.push(folder);
                    self.save_settings();
                }
                self.perform(Action::InstallLocal(game, pack), ctx);
            }
            Action::ImportLocalZip => {
                let Some(zip) = rfd::FileDialog::new().add_filter("ZIP", &["zip"]).pick_file() else { return };
                match import_zip_to_local_dir(&zip, &primary_local_packs_dir()) {
                    Ok(pack) => {
                        let text = format!(
                            "{}: {} ({} v{})",
                            self.t("Added to local packs", "أُضيفت إلى الحزم المحلية"),
                            visual_text(&pack.game_title),
                            pack.locale,
                            pack.release
                        );
                        self.status = Some(Status { text, detail: String::new(), problem: false, reset: None });
                        self.refresh_local_packs(ctx);
                    }
                    Err(error) => self.fail("Pack rejected", "الحزمة مرفوضة", error, None),
                }
            }
            Action::RemoveFolder(path) => {
                self.folders.retain(|f| resolve_game_root(f) != path && f != &path);
                self.save_settings();
                self.refresh_games(ctx);
            }
            Action::InstallZip(game, id) => {
                let Some(zip) = rfd::FileDialog::new().add_filter("ZIP", &["zip"]).pick_file() else { return };
                match read_archive_manifest(&zip) {
                    Err(error) => self.fail("Pack rejected", "الحزمة مرفوضة", error, None),
                    Ok(manifest) => {
                        let scripts = manifest.files.iter().any(|f| f.path.to_ascii_lowercase().ends_with(".rpy"));
                        if (manifest.game_id == id || self.confirm_other_game(&manifest.game_title, &game))
                            && self.confirm_renpy_if_needed(scripts)
                        {
                            // Keep a validated copy in the local packs library so it stays accessible.
                            let _ = import_zip_to_local_dir(&zip, &primary_local_packs_dir());
                            self.working = Some(game.clone());
                            self.start("Installing…", "جارٍ التثبيت…");
                            self.spawn(ctx, move || {
                                let zip = fs::read(&zip).map_err(|e| e.to_string());
                                Msg::Installed(zip.and_then(|zip| install_pack(&zip, &game, &game.join(BACKUP_FOLDER))))
                            });
                        }
                    }
                }
            }
            Action::Restore(game) => {
                self.working = Some(game.clone());
                self.start("Restoring…", "جارٍ الاستعادة…");
                self.spawn(ctx, move || Msg::Restored(restore_originals(&game, &game.join(BACKUP_FOLDER))));
            }
            Action::ResetRecord(game) => {
                if !self.confirm(
                    "First verify the game files in its store (Steam: Verify integrity of game files). The install record and saved originals are moved aside, not deleted. Continue?",
                    "تحقق أولاً من ملفات اللعبة من المتجر (في Steam: التحقق من سلامة ملفات اللعبة). سيُنقل سجل التثبيت والنسخ المحفوظة جانباً دون حذفها. هل تريد المتابعة؟",
                ) {
                    return;
                }
                match set_aside_backups(&game) {
                    Ok(aside) => {
                        let text = format!("{}\n{}", self.t("Install record reset. The old one is in:", "أُعيد ضبط سجل التثبيت. السجل القديم في:"), aside.display());
                        self.status = Some(Status { text, detail: String::new(), problem: false, reset: None });
                    }
                    Err(error) => self.fail("Reset failed", "تعذرت إعادة الضبط", error, None),
                }
                self.refresh_games(ctx);
            }
            Action::TogglePreview(target) => {
                if self.preview.as_ref().is_some_and(|p| p.key == target.key) {
                    self.preview = None;
                    self.selected_character_id = None;
                    return;
                }
                if let Some(pack_id) = target.platform_pack_id.clone()
                    && !self.platform_characters.contains_key(&pack_id)
                {
                    self.platform_characters.insert(pack_id.clone(), PackDetailState::Loading);
                    let catalog_url = self.catalog_url.clone();
                    self.spawn(ctx, move || {
                        let res = fetch_platform_pack_characters(&catalog_url, &pack_id);
                        Msg::PackCharacters(pack_id, res)
                    });
                }
                self.selected_character_id = None;
                self.preview = Some(target);
            }
        }
    }

    fn ensure_avatar_requested(
        &mut self,
        ctx: &egui::Context,
        game_id: &str,
        game_title: &str,
        ch: &CharacterProfile,
    ) -> String {
        let name = character_display_name(ch);
        let key = format!("{}::{}", game_id.to_lowercase(), name.to_lowercase());
        if !self.avatars.contains_key(&key) {
            self.avatars.insert(key.clone(), AvatarState::Loading);
            let catalog_url = self.catalog_url.clone();
            let game_title = game_title.to_owned();
            let avatar_url = ch.avatar_url.clone();
            let req_key = key.clone();
            self.spawn(ctx, move || {
                let img = fetch_character_avatar(&catalog_url, &game_title, &name, avatar_url);
                Msg::Avatar(req_key, img)
            });
        }
        key
    }

    fn preview_button_label(&self, entry: &TranslationEntry) -> String {
        let key = format!("{}::{}", entry.game_id, entry.locale.to_lowercase());
        let active = self.preview.as_ref().is_some_and(|p| p.key == key);
        let known_count = entry
            .platform
            .as_ref()
            .and_then(|p| match self.platform_characters.get(&p.pack_id) {
                Some(PackDetailState::Ready(list)) if !list.is_empty() => Some(list.len()),
                _ => None,
            })
            .or_else(|| entry.local.as_ref().map(|l| l.characters.len()).filter(|&n| n > 0));
        if active {
            self.t("Hide preview", "إخفاء المعاينة")
        } else if let Some(n) = known_count {
            self.t(&format!("Preview cast ({n})"), &format!("معاينة الشخصيات ({n})"))
        } else {
            self.t("Preview cast", "معاينة الشخصيات")
        }
    }

    fn render_preview_panel(&mut self, ctx: &egui::Context) {
        let Some(target) = self.preview.clone() else { return };
        let english = self.english;

        let (characters, loading, load_error): (Vec<CharacterProfile>, bool, Option<String>) =
            if let Some(ref pack_id) = target.platform_pack_id {
                match self.platform_characters.get(pack_id) {
                    Some(PackDetailState::Ready(chars)) if !chars.is_empty() => {
                        (chars.clone(), false, None)
                    }
                    Some(PackDetailState::Ready(_)) => (target.local_characters.clone(), false, None),
                    Some(PackDetailState::Loading) => {
                        if !target.local_characters.is_empty() {
                            (target.local_characters.clone(), false, None)
                        } else {
                            (Vec::new(), true, None)
                        }
                    }
                    Some(PackDetailState::Error(err)) => {
                        if !target.local_characters.is_empty() {
                            (target.local_characters.clone(), false, None)
                        } else {
                            (Vec::new(), false, Some(err.clone()))
                        }
                    }
                    None => (target.local_characters.clone(), false, None),
                }
            } else {
                (target.local_characters.clone(), false, None)
            };

        let mut avatar_keys = Vec::with_capacity(characters.len());
        for ch in &characters {
            let k = self.ensure_avatar_requested(ctx, &target.game_id, &target.game_title, ch);
            avatar_keys.push(k);
        }

        if !characters.is_empty() {
            let valid_sel = self
                .selected_character_id
                .as_deref()
                .is_some_and(|sel| characters.iter().any(|c| c.id == sel));
            if !valid_sel {
                self.selected_character_id = Some(characters[0].id.clone());
            }
        }

        let mut close_panel = false;
        let panel = if english {
            egui::SidePanel::right("character_preview_panel")
        } else {
            egui::SidePanel::left("character_preview_panel")
        };
        panel
            .resizable(true)
            .default_width(370.0)
            .min_width(300.0)
            .max_width(480.0)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                column(ui, english, |ui| {
                    row(ui, english, |ui| {
                        ui.label(
                            egui::RichText::new(self.t(
                                "Characters & Dialogue Preview",
                                "الشخصيات ومعاينة الحوارات",
                            ))
                            .size(16.0)
                            .strong(),
                        );
                        if ui.small_button("×").clicked() {
                            close_panel = true;
                        }
                    });
                    ui.colored_label(
                        MUTED,
                        format!("{} · {}", visual_text(&target.game_title), target.locale),
                    );
                });
                ui.separator();

                if loading {
                    ui.add_space(12.0);
                    row(ui, english, |ui| {
                        ui.spinner();
                        ui.colored_label(
                            MUTED,
                            self.t("Loading characters…", "جارٍ تحميل الشخصيات…"),
                        );
                    });
                    return;
                }

                if let Some(err) = load_error {
                    ui.add_space(8.0);
                    ui.colored_label(
                        WARN,
                        self.t(
                            "Could not load pack character details.",
                            "تعذر تحميل تفاصيل شخصيات الحزمة.",
                        ),
                    )
                    .on_hover_text(err);
                    return;
                }

                if characters.is_empty() {
                    ui.add_space(12.0);
                    ui.colored_label(
                        MUTED,
                        self.t(
                            "No character profiles or dialogue previews are included in this pack.",
                            "لا تتضمن هذه الحزمة ملفات شخصيات أو معاينات حوارات بعد.",
                        ),
                    );
                    return;
                }

                egui::ScrollArea::vertical()
                    .id_salt("preview_panel_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        column(ui, english, |ui| {
                            // Clickable cast cards
                            for (ch, avatar_key) in characters.iter().zip(avatar_keys.iter()) {
                                let is_selected =
                                    self.selected_character_id.as_deref() == Some(ch.id.as_str());
                                let name = character_display_name(ch);
                                let frame = egui::Frame::group(ui.style())
                                    .fill(if is_selected {
                                        ui.visuals().selection.bg_fill.linear_multiply(0.35)
                                    } else {
                                        ui.visuals().faint_bg_color
                                    })
                                    .stroke(if is_selected {
                                        egui::Stroke::new(1.5_f32, ACCENT_DIALECT)
                                    } else {
                                        ui.visuals().widgets.noninteractive.bg_stroke
                                    });
                                let resp = frame.show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    row(ui, english, |ui| {
                                        paint_avatar(ui, self.avatars.get(avatar_key), &name, 40.0);
                                        column(ui, english, |ui| {
                                            let title_str = match ch.localized_name.as_deref() {
                                                Some(ar) if !ar.trim().is_empty() => {
                                                    format!("{} ({})", visual_text(&name), visual_text(ar))
                                                }
                                                _ => visual_text(&name),
                                            };
                                            ui.label(egui::RichText::new(title_str).strong());
                                            row(ui, english, |ui| {
                                                if let Some(accent) = ch.accent_id.as_deref().filter(|s| !s.trim().is_empty()) {
                                                    ui.colored_label(
                                                        ACCENT_DIALECT,
                                                        egui::RichText::new(dialect_display_label(accent, english)).small(),
                                                    );
                                                }
                                                if !ch.dialogue_samples.is_empty() {
                                                    let n = ch.dialogue_samples.len();
                                                    ui.colored_label(
                                                        MUTED,
                                                        egui::RichText::new(self.t(
                                                            &format!("{n} sample(s)"),
                                                            &format!("{n} نموذج"),
                                                        ))
                                                        .small(),
                                                    );
                                                }
                                            });
                                        });
                                    });
                                });
                                if resp.response.interact(egui::Sense::click()).clicked() {
                                    self.selected_character_id = Some(ch.id.clone());
                                }
                            }

                            // Selected character dialogue preview
                            if let Some((ch, avatar_key)) = characters
                                .iter()
                                .zip(avatar_keys.iter())
                                .find(|(c, _)| self.selected_character_id.as_deref() == Some(c.id.as_str()))
                            {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(4.0);
                                let name = character_display_name(ch);
                                row(ui, english, |ui| {
                                    paint_avatar(ui, self.avatars.get(avatar_key), &name, 44.0);
                                    column(ui, english, |ui| {
                                        ui.label(
                                            egui::RichText::new(visual_text(&name)).size(16.0).strong(),
                                        );
                                        if let Some(ar_name) = ch.localized_name.as_deref().filter(|s| !s.trim().is_empty()) {
                                            ui.colored_label(MUTED, visual_text(ar_name));
                                        }
                                    });
                                });

                                row(ui, english, |ui| {
                                    if let Some(accent) = ch.accent_id.as_deref().filter(|s| !s.trim().is_empty()) {
                                        ui.colored_label(
                                            ACCENT_DIALECT,
                                            egui::RichText::new(format!(
                                                "{}: {}",
                                                self.t("Dialect", "اللهجة"),
                                                dialect_display_label(accent, english)
                                            ))
                                            .strong(),
                                        );
                                    }
                                    if let Some(g) = gender_display_label(&ch.gender, english) {
                                        ui.colored_label(MUTED, g);
                                    }
                                });

                                if let Some(role) = ch.register.as_deref().filter(|s| !s.trim().is_empty()) {
                                    ui.colored_label(MUTED, arabic(role));
                                }
                                if let Some(bio) = ch.personality.as_deref().filter(|s| !s.trim().is_empty()) {
                                    let short: String = bio.chars().take(180).collect();
                                    ui.colored_label(MUTED, arabic(&short));
                                }

                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(self.t("Sample dialogue", "نماذج الحوارات"))
                                        .strong(),
                                );
                                if ch.dialogue_samples.is_empty() {
                                    ui.colored_label(
                                        MUTED,
                                        self.t(
                                            "No dialogue samples exported for this character.",
                                            "لا توجد نماذج حوارات مرفقة لهذه الشخصية.",
                                        ),
                                    );
                                } else {
                                    for sample in &ch.dialogue_samples {
                                        ui.group(|ui| {
                                            ui.set_width(ui.available_width());
                                            column(ui, english, |ui| {
                                                if let Some(scene) = sample.scene.as_deref().filter(|s| !s.trim().is_empty()) {
                                                    ui.colored_label(
                                                        ACCENT_LOCAL,
                                                        egui::RichText::new(visual_text(scene)).small(),
                                                    );
                                                }
                                                if let Some(src) = sample.source.as_deref().filter(|s| !s.trim().is_empty()) {
                                                    ui.colored_label(
                                                        MUTED,
                                                        egui::RichText::new(src).small(),
                                                    );
                                                }
                                                ui.label(arabic(&sample.translated));
                                            });
                                        });
                                    }
                                }
                            }
                        });
                    });
            });

        if close_panel {
            self.preview = None;
            self.selected_character_id = None;
        }
    }

    fn start(&mut self, en: &str, ar: &str) {
        self.busy = true;
        self.status = Some(Status { text: self.t(en, ar), detail: String::new(), problem: false, reset: None });
    }

    fn confirm_other_game(&self, title: &str, game: &Path) -> bool {
        self.confirm(
            &format!("This pack is for \"{title}\". Install it into this folder anyway?\n{}", game.display()),
            &format!("هذه الحزمة للعبة «{title}». هل تريد تثبيتها في هذا المجلد؟\n{}", game.display()),
        )
    }

    fn confirm(&self, en: &str, ar: &str) -> bool {
        // The system dialog shapes Arabic itself, so it gets the plain text.
        rfd::MessageDialog::new().set_title("Game Language Installer").set_description(if self.english { en } else { ar })
            .set_level(rfd::MessageLevel::Warning).set_buttons(rfd::MessageButtons::YesNo).show() == rfd::MessageDialogResult::Yes
    }

    fn source_badge(&self, ui: &mut egui::Ui, source: PackSource) {
        let (en, ar, color) = match source {
            PackSource::Local => ("[Local]", "[محلي]", ACCENT_LOCAL),
            PackSource::Platform => ("[Platform]", "[على المنصة]", OK),
            PackSource::LocalAndPlatform => ("[Local & Platform]", "[محلي + منصة]", ACCENT_BOTH),
        };
        ui.colored_label(color, egui::RichText::new(self.t(en, ar)).strong());
    }

    fn status_badge(&self, ui: &mut egui::Ui, state: Availability) {
        let (en, ar, color) = match state {
            Availability::Install => ("Ready to install", "غير مثبّت", MUTED),
            Availability::Installed => ("Installed", "مثبّت", OK),
            Availability::Update => ("Update available", "تحديث متاح", WARN),
            Availability::Repair => ("Game changed: reinstall", "تغيّرت اللعبة: أعد التثبيت", WARN),
        };
        ui.colored_label(color, self.t(en, ar));
    }

    fn version_label(entry: &TranslationEntry) -> String {
        match (&entry.platform, &entry.local, &entry.installed) {
            (Some(p), Some(l), _) => format!("{} · platform v{} / local {}", entry.locale, p.latest_version, l.release),
            (Some(p), None, _) => format!("{} · v{}", entry.locale, p.latest_version),
            (None, Some(l), _) => format!("{} · {}", entry.locale, l.release),
            (None, None, Some(i)) => format!("{} · {}", i.locale, i.release),
            (None, None, None) => entry.locale.clone(),
        }
    }

    fn game_row(
        &self,
        ui: &mut egui::Ui,
        game: &Game,
        entries: &[TranslationEntry],
        action: &mut Option<Action>,
    ) {
        let path = &game.info.path;
        let english = self.english;
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            column(ui, english, |ui| {
                row(ui, english, |ui| {
                    ui.label(egui::RichText::new(visual_text(&game.info.title)).size(19.0).strong());
                    if !game.info.store.is_empty() {
                        ui.colored_label(MUTED, game.info.store);
                    }
                });
                ui.colored_label(MUTED, path.display().to_string());
                let installed = match &game.installed {
                    Ok(installed) => installed.as_slice(),
                    Err(error) => {
                        ui.colored_label(WARN, self.t("The install record cannot be read.", "تعذرت قراءة سجل التثبيت."));
                        ui.colored_label(MUTED, error);
                        let button = egui::Button::new(self.t("Reset the install record…", "إعادة ضبط سجل التثبيت…"));
                        if ui.add_enabled(!self.busy, button).clicked() {
                            *action = Some(Action::ResetRecord(path.clone()));
                        }
                        return;
                    }
                };
                let visible: Vec<&TranslationEntry> = entries
                    .iter()
                    .filter(|e| e.matches_tab(self.filter_tab))
                    .collect();
                ui.add_enabled_ui(!self.busy, |ui| {
                    for entry in &visible {
                        row(ui, english, |ui| {
                            let state = entry.status();
                            self.source_badge(ui, entry.source);
                            self.status_badge(ui, state);
                            ui.label(Self::version_label(entry));

                            if entry.local_differs_from_installed()
                                && let Some(local) = &entry.local
                            {
                                let btn_text = match state {
                                    Availability::Repair => self.t("Reinstall (Local)", "إعادة التثبيت (محلي)"),
                                    Availability::Update => self.t("Install Local", "تثبيت المحلي"),
                                    _ => self.t("Install (Local)", "تثبيت (محلي)"),
                                };
                                if ui.button(btn_text).clicked() {
                                    *action = Some(Action::InstallLocal(path.clone(), local.clone()));
                                }
                            }

                            if entry.platform_differs_from_installed()
                                && let Some(pack) = &entry.platform
                            {
                                let btn_text = match state {
                                    Availability::Install => self.t("Download & install", "تحميل وتثبيت"),
                                    Availability::Update => self.t("Update from platform", "تحديث من المنصة"),
                                    Availability::Repair => self.t("Reinstall (Platform)", "إعادة التثبيت (المنصة)"),
                                    Availability::Installed => self.t("Reinstall", "إعادة التثبيت"),
                                };
                                if ui.button(btn_text).clicked() {
                                    *action = Some(Action::InstallPlatform(path.clone(), pack.clone()));
                                }
                            }

                            if (entry.platform.is_some() || entry.local.is_some())
                                && ui.button(self.preview_button_label(entry)).clicked()
                            {
                                *action = Some(Action::TogglePreview(PreviewTarget::from_entry(entry)));
                            }
                        });
                    }
                    if visible.is_empty() && installed.is_empty() {
                        let text = match &self.catalog {
                            Some(Ok(_)) => self.t("Not translated yet", "غير مترجمة حتى الآن"),
                            Some(Err(_)) => self.t("Offline — you can install from a local ZIP file", "بدون اتصال — يمكنك التثبيت من ملف ZIP محلي"),
                            None => self.t("Checking…", "جارٍ الفحص…"),
                        };
                        ui.colored_label(MUTED, text);
                    }
                    row(ui, english, |ui| {
                        if !installed.is_empty()
                            && ui.button(self.t("Restore original files", "استعادة الملفات الأصلية")).clicked()
                        {
                            *action = Some(Action::Restore(path.clone()));
                        }
                        if ui.button(self.t("Install from a ZIP file…", "تثبيت من ملف ZIP…")).clicked() {
                            *action = Some(Action::InstallZip(path.clone(), game.id.clone()));
                        }
                        if game.info.store.is_empty()
                            && ui.button(self.t("Remove from list", "إزالة من القائمة")).clicked()
                        {
                            *action = Some(Action::RemoveFolder(path.clone()));
                        }
                    });
                });
            });
        });
    }

    fn undetected_row(&self, ui: &mut egui::Ui, entry: &TranslationEntry, action: &mut Option<Action>) {
        let english = self.english;
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            row(ui, english, |ui| {
                ui.label(egui::RichText::new(visual_text(&entry.game_title)).strong());
                self.source_badge(ui, entry.source);
                self.status_badge(ui, entry.status());
                ui.label(Self::version_label(entry));
                if let Some(local) = &entry.local {
                    let label = self.t("Choose folder & install (Local)…", "اختر المجلد وثبّت (محلي)…");
                    if ui.add_enabled(!self.busy, egui::Button::new(label)).clicked() {
                        *action = Some(Action::InstallLocalIntoFolder(local.clone()));
                    }
                }
                if let Some(pack) = &entry.platform {
                    let label = self.t("Choose folder & install (Platform)…", "اختر المجلد وثبّت (المنصة)…");
                    if ui.add_enabled(!self.busy, egui::Button::new(label)).clicked() {
                        *action = Some(Action::InstallPlatformIntoFolder(pack.clone()));
                    }
                }
                if (entry.platform.is_some() || entry.local.is_some())
                    && ui.button(self.preview_button_label(entry)).clicked()
                {
                    *action = Some(Action::TogglePreview(PreviewTarget::from_entry(entry)));
                }
            });
        });
    }
}

impl eframe::App for InstallerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive(ctx);
        // Closing now would leave the game half installed.
        if self.busy && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let english = self.english;
        let mut action = None;

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(8.0);
            row(ui, english, |ui| {
                ui.heading(self.t("Game Language Installer", "مثبّت لغات الألعاب"));
                let buttons = if english {
                    egui::Layout::right_to_left(egui::Align::Center)
                } else {
                    egui::Layout::left_to_right(egui::Align::Center)
                };
                ui.with_layout(buttons, |ui| {
                    let other = if self.english { visual_text("العربية") } else { "English".into() };
                    if ui.button(other).clicked() {
                        self.english = !self.english;
                        self.status = None;
                        self.save_settings();
                    }
                    if ui.add_enabled(!self.busy, egui::Button::new(self.t("Refresh", "تحديث القائمة"))).clicked() {
                        self.refresh(ctx);
                    }
                    if ui.add_enabled(!self.busy, egui::Button::new(self.t("Import local ZIP…", "استيراد حزمة ZIP…"))).clicked() {
                        action = Some(Action::ImportLocalZip);
                    }
                    if ui.add_enabled(!self.busy, egui::Button::new(self.t("Add a game folder…", "إضافة مجلد لعبة…"))).clicked() {
                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                            if !self.folders.contains(&folder) {
                                self.folders.push(folder);
                            }
                            self.save_settings();
                            self.refresh_games(ctx);
                        }
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
            column(ui, english, |ui| {
                if let Some(status) = &self.status {
                    row(ui, english, |ui| {
                        if self.busy {
                            ui.spinner();
                        }
                        ui.colored_label(if status.problem { WARN } else { OK }, &status.text);
                    });
                    if !status.detail.is_empty() {
                        ui.colored_label(MUTED, &status.detail);
                    }
                    if let Some(game) = &status.reset {
                        let button = egui::Button::new(self.t("Reset the install record…", "إعادة ضبط سجل التثبيت…"));
                        if ui.add_enabled(!self.busy, button).clicked() {
                            action = Some(Action::ResetRecord(game.clone()));
                        }
                    }
                }
                let mut changed = false;
                row(ui, english, |ui| {
                    ui.colored_label(MUTED, self.t("Platform", "المنصة"));
                    let field = egui::TextEdit::singleline(&mut self.catalog_url).desired_width(340.0);
                    changed = ui.add_enabled(!self.busy, field).lost_focus() && self.catalog_url != self.loaded_url;
                    if let Some(Err(error)) = &self.catalog {
                        ui.colored_label(WARN, self.t("Not connected", "غير متصل")).on_hover_text(error);
                        let (en, ar) = advice(error);
                        ui.colored_label(MUTED, self.t(en, ar));
                    }
                });
                row(ui, english, |ui| {
                    let local_count = self.local_scan.as_ref().map_or(0, |s| s.packs.len());
                    let rejected_count = self.local_scan.as_ref().map_or(0, |s| s.rejected.len());
                    let folder = primary_local_packs_dir();
                    ui.colored_label(
                        MUTED,
                        format!(
                            "{}: {} ({})",
                            self.t("Local packs folder", "مجلد الحزم المحلية"),
                            folder.display(),
                            self.t(&format!("{local_count} pack(s)"), &format!("{local_count} حزمة"))
                        ),
                    );
                    if rejected_count > 0 {
                        let detail = self
                            .local_scan
                            .as_ref()
                            .map(|s| {
                                s.rejected
                                    .iter()
                                    .map(|(p, e)| format!("{}: {e}", p.file_name().unwrap_or_default().to_string_lossy()))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default();
                        ui.colored_label(
                            WARN,
                            self.t(
                                &format!("{rejected_count} unsafe/invalid ZIP skipped"),
                                &format!("تخطّي {rejected_count} ملف ZIP غير آمن أو تالف"),
                            ),
                        )
                        .on_hover_text(detail);
                    }
                });
                if changed {
                    self.save_settings();
                    self.refresh(ctx);
                }
            });
        });

        self.render_preview_panel(ctx);

        egui::CentralPanel::default().show(ctx, |ui| {
            let platform_packs: &[PackSummary] = match &self.catalog {
                Some(Ok(packs)) => packs.as_slice(),
                _ => &[],
            };
            let local_packs: &[LocalPack] = match &self.local_scan {
                Some(scan) => scan.packs.as_slice(),
                None => &[],
            };

            let games_slice = self.games.as_deref().unwrap_or(&[]);
            let detected_ids: Vec<String> = games_slice.iter().map(|g| g.id.clone()).collect();
            let per_game_entries: Vec<Vec<TranslationEntry>> = games_slice
                .iter()
                .map(|g| {
                    let installed = g.installed.as_deref().unwrap_or(&[]);
                    entries_for_game(&g.id, &g.info.title, platform_packs, local_packs, installed)
                })
                .collect();
            let undetected_entries = entries_for_undetected(&detected_ids, platform_packs, local_packs);

            let count_tab = |tab: FilterTab| -> usize {
                per_game_entries
                    .iter()
                    .flat_map(|v| v.iter())
                    .chain(undetected_entries.iter())
                    .filter(|e| e.matches_tab(tab))
                    .count()
            };

            // Filter tabs row
            row(ui, english, |ui| {
                for (tab, en, ar) in [
                    (FilterTab::All, "All", "الكل"),
                    (FilterTab::Platform, "Platform", "على المنصة"),
                    (FilterTab::Local, "Local", "محلية"),
                    (FilterTab::Installed, "Installed", "مثبّتة"),
                ] {
                    let n = count_tab(tab);
                    let label = format!("{} ({n})", self.t(en, ar));
                    if ui.selectable_label(self.filter_tab == tab, label).clicked() {
                        self.filter_tab = tab;
                    }
                }
            });

            // Search bar row
            let hint = self.t("Search for a game", "ابحث عن لعبة");
            row(ui, english, |ui| {
                let align = if english { egui::Align::Min } else { egui::Align::Max };
                let field = egui::TextEdit::singleline(&mut self.search).hint_text(hint).horizontal_align(align);
                ui.add(field.desired_width(ui.available_width() * 0.6));
                // The field cannot join Arabic letters, so show what was typed.
                let shaped = visual_text(&self.search);
                if shaped != self.search {
                    ui.label(shaped);
                }
            });

            let query = game_id_from_title(&self.search);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                column(ui, english, |ui| {
                    let Some(games) = &self.games else {
                        ui.spinner();
                        return;
                    };

                    // Detected / added games
                    let shown_games: Vec<(&Game, &Vec<TranslationEntry>)> = games
                        .iter()
                        .zip(per_game_entries.iter())
                        .filter(|(g, entries)| {
                            let matches_query = query.is_empty()
                                || g.id.contains(&query)
                                || g.info.title.to_lowercase().contains(&self.search.trim().to_lowercase());
                            let matches_tab = match self.filter_tab {
                                FilterTab::All => true,
                                tab => entries.iter().any(|e| e.matches_tab(tab)),
                            };
                            matches_query && matches_tab
                        })
                        .collect();

                    ui.heading(self.t("Your games", "ألعابك"));
                    if shown_games.is_empty() {
                        let empty = if games.is_empty() {
                            self.t("No installed games were found. Add a game folder or choose a pack below.", "لم يتم العثور على ألعاب مثبتة. أضف مجلد لعبة أو اختر ترجمة من الأسفل.")
                        } else {
                            self.t("No detected games match this filter.", "لا توجد ألعاب مطابقة لهذه التصفية.")
                        };
                        ui.colored_label(MUTED, empty);
                    }
                    for (game, entries) in shown_games {
                        ui.push_id(&game.info.path, |ui| self.game_row(ui, game, entries, &mut action));
                    }

                    // Undetected games with platform or local packs
                    let shown_other: Vec<&TranslationEntry> = undetected_entries
                        .iter()
                        .filter(|e| {
                            let matches_query = query.is_empty()
                                || e.game_id.contains(&query)
                                || e.game_title.to_lowercase().contains(&self.search.trim().to_lowercase());
                            matches_query && e.matches_tab(self.filter_tab)
                        })
                        .collect();

                    if !shown_other.is_empty() {
                        ui.add_space(6.0);
                        ui.heading(self.t("Other available translations (Platform & Local)", "ترجمات أخرى متاحة (المنصة ومحلية)"));
                        for entry in shown_other {
                            ui.push_id((&entry.game_id, &entry.locale), |ui| {
                                self.undetected_row(ui, entry, &mut action);
                            });
                        }
                    }
                });
            });
        });

        if let Some(action) = action {
            self.perform(action, ctx);
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1040.0, 740.0]).with_min_inner_size([740.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Game Language Installer",
        options,
        Box::new(|cc| {
            game_translation_app_ui::setup(&cc.egui_ctx);
            let mut app = InstallerApp::new();
            app.refresh(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_translation_pack::{OutputFile, PackInfo, build_pack};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let id = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("gtl-installer-app-{label}-{id}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn default_catalog_points_to_live_vercel_url() {
        if option_env!("CATALOG_URL").filter(|u| !u.is_empty()).is_none() {
            assert_eq!(DEFAULT_CATALOG, "https://game-localization-studio.vercel.app");
        }
    }

    #[test]
    fn a_newer_catalog_archive_is_offered_as_an_update() {
        let pack = PackSummary {
            pack_id: "g--ar".into(), game_id: "g".into(), game_title: "G".into(), locale: "ar".into(),
            title: "G (ar)".into(), latest_version: 2, sha256: "bb".into(), archive_bytes: 1,
        };
        let installed = |sha: &str| InstalledPackStatus {
            locale: "ar".into(), release: "1".into(), pack_sha256: sha.into(), installed_files: 1, broken: false,
        };
        assert_eq!(availability(&[], &pack), Availability::Install);
        assert_eq!(availability(&[installed("aa")], &pack), Availability::Update);
        assert_eq!(availability(&[installed("BB")], &pack), Availability::Installed);
    }

    #[test]
    fn scans_local_packs_safely_and_rejects_invalid_zips() {
        let root = temp_dir("local-scan");
        let valid = build_pack(
            &PackInfo { game_title: "Hollow Knight".into(), locale: "ar".into(), release: "1.2.0".into(), ..Default::default() },
            &[OutputFile { path: "Localization/ar.json".into(), original: None, bytes: b"{}".to_vec() }],
        )
        .unwrap();
        fs::write(root.join("hollow-ar.zip"), &valid).unwrap();
        fs::write(root.join("corrupt.zip"), b"not a zip archive").unwrap();
        fs::write(root.join("notes.txt"), b"ignored").unwrap();

        let scan = scan_local_packs_in(&[root.clone()]);
        assert_eq!(scan.packs.len(), 1);
        assert_eq!(scan.packs[0].game_id, "hollowknight");
        assert_eq!(scan.packs[0].locale, "ar");
        assert_eq!(scan.packs[0].release, "1.2.0");
        assert_eq!(scan.rejected.len(), 1);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn merges_local_platform_and_installed_entries_with_source_labels_and_tabs() {
        let platform = vec![
            PackSummary {
                pack_id: "g--ar".into(), game_id: "g".into(), game_title: "Game G".into(), locale: "ar".into(),
                title: "Game G (ar)".into(), latest_version: 2, sha256: "plat_sha".into(), archive_bytes: 100,
            },
            PackSummary {
                pack_id: "other--ar".into(), game_id: "other".into(), game_title: "Other Game".into(), locale: "ar".into(),
                title: "Other Game (ar)".into(), latest_version: 1, sha256: "other_sha".into(), archive_bytes: 50,
            },
        ];
        let local = vec![
            LocalPack {
                path: PathBuf::from("g-ar.zip"), game_id: "g".into(), game_title: "Game G".into(),
                locale: "ar".into(), release: "1.0".into(), dialect: None, sha256: "local_sha".into(),
                archive_bytes: 90, has_renpy_scripts: false, file_count: 1, characters: Vec::new(),
            },
            LocalPack {
                path: PathBuf::from("localonly-ar.zip"), game_id: "localonly".into(), game_title: "Local Only".into(),
                locale: "ar".into(), release: "1.0".into(), dialect: None, sha256: "lo_sha".into(),
                archive_bytes: 80, has_renpy_scripts: false, file_count: 1, characters: Vec::new(),
            },
        ];
        let installed = vec![InstalledPackStatus {
            locale: "ar".into(), release: "1.0".into(), pack_sha256: "local_sha".into(), installed_files: 1, broken: false,
        }];

        let g_entries = entries_for_game("g", "Game G", &platform, &local, &installed);
        assert_eq!(g_entries.len(), 1);
        assert_eq!(g_entries[0].source, PackSource::LocalAndPlatform);
        assert_eq!(g_entries[0].status(), Availability::Update);
        assert!(g_entries[0].matches_tab(FilterTab::All));
        assert!(g_entries[0].matches_tab(FilterTab::Platform));
        assert!(g_entries[0].matches_tab(FilterTab::Local));
        assert!(g_entries[0].matches_tab(FilterTab::Installed));

        let undetected = entries_for_undetected(&["g".into()], &platform, &local);
        assert_eq!(undetected.len(), 2);
        let lo = undetected.iter().find(|e| e.game_id == "localonly").unwrap();
        assert_eq!(lo.source, PackSource::Local);
        assert!(lo.matches_tab(FilterTab::Local));
        assert!(!lo.matches_tab(FilterTab::Platform));
        assert!(!lo.matches_tab(FilterTab::Installed));
    }

    #[test]
    fn scans_local_pack_characters_and_validates_avatar_mime_and_decoding() {
        use game_translation_pack::DialogueSample;
        let root = temp_dir("local-chars");
        let ch = CharacterProfile {
            id: "hornet".into(),
            source_names: vec!["Hornet".into()],
            localized_name: Some("هورنت".into()),
            gender: Gender::Female,
            accent_id: Some("refined_arabic".into()),
            avatar_url: Some("https://static.wikia.nocookie.net/hollowknight/images/hornet.png".into()),
            dialogue_samples: vec![DialogueSample {
                source: Some("Stand aside.".into()),
                translated: "ابتعد عن طريقي.".into(),
                scene: Some("Pharloom".into()),
            }],
            ..Default::default()
        };
        let valid = build_pack(
            &PackInfo {
                game_title: "Silksong".into(),
                locale: "ar".into(),
                release: "1.0.0".into(),
                characters: vec![ch],
                ..Default::default()
            },
            &[OutputFile { path: "Localization/ar.json".into(), original: None, bytes: b"{}".to_vec() }],
        )
        .unwrap();
        let zip_path = root.join("silksong-ar.zip");
        fs::write(&zip_path, &valid).unwrap();

        let pack = inspect_local_pack(&zip_path).unwrap();
        assert_eq!(pack.characters.len(), 1);
        assert_eq!(character_display_name(&pack.characters[0]), "Hornet");
        assert_eq!(pack.characters[0].dialogue_samples.len(), 1);
        assert_eq!(character_initials("Hornet"), "HO");
        assert_eq!(character_initials("Old Tom"), "OT");

        assert_eq!(normalize_raster_mime(Some("image/png; charset=utf-8")), Some("image/png"));
        assert_eq!(normalize_raster_mime(Some("image/jpeg")), Some("image/jpeg"));
        assert_eq!(normalize_raster_mime(Some("image/webp")), Some("image/webp"));
        assert_eq!(normalize_raster_mime(Some("image/gif")), Some("image/gif"));
        assert_eq!(normalize_raster_mime(Some("image/svg+xml")), None);
        assert_eq!(normalize_raster_mime(Some("text/html")), None);

        // Encode a tiny 2x2 PNG in memory and verify decode_avatar_image produces an 88x88 ColorImage.
        let mut png_buf = Vec::new();
        let dyn_img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            2,
            image::Rgba([255, 0, 0, 255]),
        ));
        dyn_img
            .write_to(&mut std::io::Cursor::new(&mut png_buf), image::ImageFormat::Png)
            .unwrap();
        let decoded = decode_avatar_image(&png_buf).unwrap();
        assert_eq!(decoded.size, [88, 88]);
        assert!(decode_avatar_image(b"<svg></svg>").is_none());

        let _ = fs::remove_dir_all(root);
    }
}

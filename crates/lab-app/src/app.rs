//! The open project and the commands the web UI may call. Slow work runs on
//! worker threads; the lock is held only while state is read or replaced, and
//! disk persistence happens outside the mutex.
use crate::{
    EntryStatus, HarnessEntry, analyze_single_file, app_data, merge_single_file_translations,
    project::{self, PackSettings},
    supported_text_file, translated_output_path, validate_translation_row,
};
use game_translation_adapters::{
    GameScan, InstalledGame, game_title, installed_games, outputs_from_files, resolve_game_root,
    scan,
};
use base64::Engine as _;
use game_translation_agent::{
    CATEGORIES, Character, Classifier, Control, Event, Job, Knowledge, Line, Model, RunClients,
    Status, Worker,
    agent_pack::{self, AgentPackCasting, AgentPackOptions, ImportedLine},
    cloud_batch::{self, CloudBatchState},
    explain, resolve_character_avatar_url, resolve_wikipedia_avatar_url,
};
use game_translation_catalog_core::{CatalogClient, PackSummary};
use game_translation_installer_core::{
    BACKUP_FOLDER, install_pack, installed_status, restore_originals, set_aside_backups,
};
use game_translation_lab_core::{
    AccentAssignment, AccentProfile, bundled_accents, load_accent_json, sanitize_wiki_avatar_url,
};
use game_translation_model_provider::{
    Client, ConnectionTestResult, DEFAULT_MAX_TOKENS, ProviderKind, delete_api_key, is_chat_model,
    load_api_key, mask_key_last4, normalize_base_url, set_rate_limit, set_request_timeout,
    store_api_key, translation_only,
};
use game_translation_pack::{game_id_from_title, read_pack, sha256_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, atomic::Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{State, WebviewWindow, async_runtime::spawn_blocking};

const MAX_IMPORT_BYTES: u64 = 64 * 1024 * 1024;
const ROWS_PER_PAGE: usize = 50;
const AUTOSAVE: Duration = Duration::from_secs(15);
const MAX_STATUS_LOG: usize = 200;
const LOCAL_MODEL_URL: &str = "http://127.0.0.1:1234/v1";
const SETTINGS_SCHEMA_VERSION: u32 = 2;
/// Set `CATALOG_URL` when building a release that talks to a hosted catalog.
const DEFAULT_CATALOG: &str = match option_env!("CATALOG_URL") {
    Some(url) if !url.is_empty() => url,
    _ => "https://game-localization-studio.vercel.app",
};
/// Optional build-time default publish token (e.g. set via `CATALOG_PUBLISH_TOKEN`).
const DEFAULT_PUBLISH_TOKEN: Option<&str> = match option_env!("CATALOG_PUBLISH_TOKEN") {
    Some(tok) if !tok.is_empty() => Some(tok),
    _ => None,
};
const LEGACY_LOCAL_CATALOG: &str = "http://127.0.0.1:3000";

fn resolve_catalog_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(LEGACY_LOCAL_CATALOG) {
        DEFAULT_CATALOG.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub type Shared = Arc<Mutex<Lab>>;

// ---------- Settings v2 & Provider / Role Config ----------

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderKeyMeta {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub last4: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub keys: Vec<ProviderKeyMeta>,
    pub rate_limit_rpm: u32,
    pub timeout_secs: u64,
    pub default_workers: usize,
    pub max_tokens: u32,
    pub cached_models: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleTarget {
    pub provider_id: String,
    pub model: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelRoles {
    pub translator: RoleTarget,
    pub fixer: Option<RoleTarget>,
    pub director: Option<RoleTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    schema_version: u32,
    providers: Vec<ProviderConfig>,
    roles: ModelRoles,
    workers: usize,
    batch_lines: usize,
    batch_words: usize,
    theme: String,
    ui_lang: String,
    online_wiki: bool,
    catalog_url: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            providers: default_providers(),
            roles: ModelRoles {
                translator: RoleTarget {
                    provider_id: "lm-studio".into(),
                    model: String::new(),
                },
                fixer: None,
                director: None,
            },
            workers: 4,
            batch_lines: 60,
            batch_words: 0,
            theme: "dark".into(),
            ui_lang: "ar".into(),
            online_wiki: true,
            catalog_url: DEFAULT_CATALOG.into(),
        }
    }
}

impl Preferences {
    fn english(&self) -> bool {
        self.ui_lang.eq_ignore_ascii_case("en")
    }

    fn provider(&self, id: &str) -> Option<&ProviderConfig> {
        self.providers.iter().find(|p| p.id == id)
    }

    fn provider_mut(&mut self, id: &str) -> Option<&mut ProviderConfig> {
        self.providers.iter_mut().find(|p| p.id == id)
    }

    fn sanitize(&mut self) {
        self.schema_version = SETTINGS_SCHEMA_VERSION;
        if self.providers.is_empty() {
            self.providers = default_providers();
        }
        for p in &mut self.providers {
            p.base_url = normalize_base_url(&p.base_url);
            p.rate_limit_rpm = p.rate_limit_rpm.min(10_000);
            if p.timeout_secs > 0 {
                p.timeout_secs = p.timeout_secs.clamp(10, 1800);
            }
            p.default_workers = p.default_workers.clamp(1, 32);
            if p.max_tokens == 0 {
                p.max_tokens = DEFAULT_MAX_TOKENS;
            } else {
                p.max_tokens = p.max_tokens.clamp(512, 65_536);
            }
        }
        self.workers = if self.workers == 0 { 4 } else { self.workers.clamp(1, 32) };
        self.batch_lines = if self.batch_lines == 0 { 60 } else { self.batch_lines.clamp(1, 200) };
        self.batch_words = self.batch_words.min(8_000);
        if self.theme != "light" && self.theme != "dark" {
            self.theme = "dark".into();
        }
        if self.ui_lang != "en" && self.ui_lang != "ar" {
            self.ui_lang = "ar".into();
        }
        self.catalog_url = resolve_catalog_url(&self.catalog_url);
        if !self.providers.iter().any(|p| p.id == self.roles.translator.provider_id) {
            self.roles.translator.provider_id =
                self.providers.first().map(|p| p.id.clone()).unwrap_or_default();
        }
        if let Some(ref f) = self.roles.fixer
            && (f.provider_id.trim().is_empty() || f.model.trim().is_empty())
        {
            self.roles.fixer = None;
        }
        if let Some(ref d) = self.roles.director
            && (d.provider_id.trim().is_empty() || d.model.trim().is_empty())
        {
            self.roles.director = None;
        }
    }
}

fn default_providers() -> Vec<ProviderConfig> {
    vec![
        ProviderConfig {
            id: "lm-studio".into(),
            name: "LM Studio (Local)".into(),
            kind: ProviderKind::LmStudio,
            base_url: "http://127.0.0.1:1234/v1".into(),
            keys: Vec::new(),
            rate_limit_rpm: 0,
            timeout_secs: 600,
            default_workers: 2,
            max_tokens: DEFAULT_MAX_TOKENS,
            cached_models: Vec::new(),
        },
        ProviderConfig {
            id: "ollama".into(),
            name: "Ollama (Local)".into(),
            kind: ProviderKind::Ollama,
            base_url: "http://127.0.0.1:11434/v1".into(),
            keys: Vec::new(),
            rate_limit_rpm: 0,
            timeout_secs: 600,
            default_workers: 2,
            max_tokens: DEFAULT_MAX_TOKENS,
            cached_models: Vec::new(),
        },
        ProviderConfig {
            id: "gemini".into(),
            name: "Google Gemini".into(),
            kind: ProviderKind::Gemini,
            base_url: "https://generativelanguage.googleapis.com/v1beta/openai".into(),
            keys: Vec::new(),
            rate_limit_rpm: 0,
            timeout_secs: 120,
            default_workers: 6,
            max_tokens: DEFAULT_MAX_TOKENS,
            cached_models: vec!["gemini-2.5-flash".into(), "gemini-2.5-pro".into()],
        },
        ProviderConfig {
            id: "openrouter".into(),
            name: "OpenRouter".into(),
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://openrouter.ai/api/v1".into(),
            keys: Vec::new(),
            rate_limit_rpm: 0,
            timeout_secs: 120,
            default_workers: 6,
            max_tokens: DEFAULT_MAX_TOKENS,
            cached_models: vec![
                "google/gemini-2.5-flash".into(),
                "google/gemini-2.5-pro".into(),
                "anthropic/claude-sonnet-4".into(),
            ],
        },
        ProviderConfig {
            id: "nvidia".into(),
            name: "NVIDIA NIM".into(),
            kind: ProviderKind::Nvidia,
            base_url: "https://integrate.api.nvidia.com/v1".into(),
            keys: Vec::new(),
            rate_limit_rpm: 40,
            timeout_secs: 180,
            default_workers: 4,
            max_tokens: DEFAULT_MAX_TOKENS,
            cached_models: vec![
                "qwen/qwen3-235b-a22b".into(),
                "deepseek-ai/deepseek-v3.2".into(),
                "moonshotai/kimi-k2-instruct".into(),
                "nvidia/nemotron-3-ultra-550b-a55b".into(),
            ],
        },
        ProviderConfig {
            id: "openai".into(),
            name: "OpenAI".into(),
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://api.openai.com/v1".into(),
            keys: Vec::new(),
            rate_limit_rpm: 0,
            timeout_secs: 120,
            default_workers: 6,
            max_tokens: DEFAULT_MAX_TOKENS,
            cached_models: vec!["gpt-4.1-mini".into(), "gpt-4.1".into(), "gpt-4o-mini".into()],
        },
        ProviderConfig {
            id: "anthropic".into(),
            name: "Anthropic Claude".into(),
            kind: ProviderKind::Anthropic,
            base_url: "https://api.anthropic.com".into(),
            keys: Vec::new(),
            rate_limit_rpm: 0,
            timeout_secs: 120,
            default_workers: 4,
            max_tokens: DEFAULT_MAX_TOKENS,
            cached_models: vec![
                "claude-sonnet-4-20250514".into(),
                "claude-3-5-haiku-20241022".into(),
            ],
        },
    ]
}

fn provider_key_account(provider_id: &str, key_id: &str) -> String {
    format!("provider:{provider_id}:{key_id}")
}

fn slugify_id(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() { fallback.to_owned() } else { trimmed.to_owned() }
}

fn next_unique_id(base: &str, existing: impl Iterator<Item = String>) -> String {
    let used: HashSet<String> = existing.collect();
    if !used.contains(base) {
        return base.to_owned();
    }
    for n in 2..10_000 {
        let candidate = format!("{base}-{n}");
        if !used.contains(&candidate) {
            return candidate;
        }
    }
    format!(
        "{base}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    )
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TuningPatch {
    pub workers: Option<usize>,
    pub batch_lines: Option<usize>,
    pub batch_words: Option<usize>,
    pub rate_limit_rpm: Option<u32>,
    pub timeout_secs: Option<u64>,
    pub theme: Option<String>,
    pub ui_lang: Option<String>,
    pub online_wiki: Option<bool>,
    pub catalog_url: Option<String>,
    pub provider_id: Option<String>,
}

// ---------- Dialect Library Payload Types ----------

#[derive(Clone, Debug, Serialize)]
pub struct AccentItem {
    pub profile: AccentProfile,
    pub is_bundled: bool,
    pub is_custom: bool,
    pub is_modified: bool,
    pub validation_issues: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct BrokenAccentFile {
    pub path: String,
    pub file_name: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct AccentsPayload {
    pub accents: Vec<AccentItem>,
    pub broken_files: Vec<BrokenAccentFile>,
    pub accent_folder: String,
}

// ---------- Agent Pack & Cloud Batch IPC DTOs ----------

#[derive(Clone, Debug, Serialize)]
pub struct AgentPackCategoryCount {
    pub id: String,
    pub count: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct AgentPackExportSummary {
    pub out_dir: String,
    pub shard_count: usize,
    pub total_lines: usize,
    pub file_count: usize,
    pub dialects: Vec<String>,
    pub available_dialects: Vec<String>,
    pub categories: Vec<AgentPackCategoryCount>,
    pub files: Vec<String>,
    pub agent_prompt: String,
    pub needs_casting: bool,
    pub has_validator: bool,
    pub has_instructions: bool,
    pub instructions_path: String,
    pub validator_path: String,
    pub used_default_dir: bool,
    pub scope: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct AgentPackIssueLine {
    pub entry_index: usize,
    pub key: String,
    pub issues: Vec<String>,
    pub translation: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct AgentPackImportSummary {
    pub pack_path: String,
    pub imported: usize,
    pub passed: usize,
    pub needs_review: usize,
    pub skipped: usize,
    pub warnings: Vec<String>,
    pub characters_updated: usize,
    pub glossary_updated: bool,
    pub casting_updated: bool,
    pub issue_counts: BTreeMap<String, usize>,
    pub flagged_lines: Vec<AgentPackIssueLine>,
    pub flagged_total: usize,
    pub status: Value,
}

#[derive(Clone, Debug, Serialize)]
pub struct AgentPackStatus {
    pub default_dir: String,
    pub pack_dir: String,
    pub exists: bool,
    pub shard_count: usize,
    pub translated_lines: usize,
    pub total_lines: usize,
    pub total_export_files: usize,
    pub needs_casting: bool,
    pub game: Option<String>,
    pub player_character: Option<String>,
    pub player_gender: Option<String>,
    pub player_dialect: Option<String>,
    pub dialects: Vec<String>,
    pub available_dialects: Vec<String>,
    pub has_manifest: bool,
    pub has_instructions: bool,
    pub has_validator: bool,
    pub has_casting: bool,
    pub has_characters: bool,
    pub has_glossary: bool,
    pub agent_prompt: Option<String>,
    pub modified_epoch_secs: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CloudBatchView {
    pub provider_id: String,
    pub provider_kind: ProviderKind,
    pub batch_id: String,
    pub model: String,
    pub state: String,
    pub completed: usize,
    pub total: usize,
    pub total_lines: usize,
    pub batch_count: usize,
    pub created_at: String,
    pub is_succeeded: bool,
    pub is_failed: bool,
    pub is_done: bool,
    pub error: Option<String>,
}

impl From<&CloudBatchState> for CloudBatchView {
    fn from(s: &CloudBatchState) -> Self {
        Self {
            provider_id: s.provider_id.clone(),
            provider_kind: s.handle.provider_kind,
            batch_id: s.handle.batch_id.clone(),
            model: s.handle.model.clone(),
            state: s.handle.state.clone(),
            completed: s.handle.completed,
            total: s.handle.total,
            total_lines: s.total_lines,
            batch_count: s.batches.len(),
            created_at: s.created_at.clone(),
            is_succeeded: s.handle.is_succeeded(),
            is_failed: s.handle.is_failed(),
            is_done: s.handle.is_done(),
            error: s.handle.error.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CloudBatchCollectSummary {
    pub imported: usize,
    pub passed: usize,
    pub needs_review: usize,
    pub failed_batches: usize,
    pub errors: Vec<String>,
}

// ---------- Direct Game Install & Restore DTOs ----------

#[derive(Clone, Debug, Default, Serialize)]
pub struct InstalledPackInfo {
    pub locale: String,
    pub release: String,
    pub pack_sha256: String,
    pub installed_files: usize,
    pub broken: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct GameInstallStatus {
    pub game_root: String,
    pub has_game_folder: bool,
    pub installed: bool,
    pub broken: bool,
    pub backup_files: usize,
    pub packs: Vec<InstalledPackInfo>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DirectInstallResult {
    pub game_root: String,
    pub installed_files: usize,
    pub release: String,
    pub locale: String,
    pub pack_sha256: String,
    pub status: GameInstallStatus,
}

#[derive(Clone, Debug, Serialize)]
pub struct DirectRestoreResult {
    pub game_root: String,
    pub restored: usize,
    pub skipped: Vec<String>,
    pub status: GameInstallStatus,
}

/// The user's numbers for a run, which the agents read while they work.
fn tune(control: &Control, prefs: &Preferences) {
    control.workers.store(prefs.workers.clamp(1, 16), Ordering::Relaxed);
    control.batch_lines.store(prefs.batch_lines.clamp(1, 200), Ordering::Relaxed);
    control.batch_words.store(prefs.batch_words.min(8_000), Ordering::Relaxed);
}

#[derive(Clone, Debug, Serialize)]
struct AgentStep {
    id: String,
    title_ar: String,
    title_en: String,
    status: String,
    detail: String,
    detail_ar: String,
    detail_en: String,
}

/// One of the agents working on the current search, as last reported.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct AgentCard {
    id: String,
    /// waiting, running, done, failed or stopped.
    state: String,
    name_ar: String,
    name_en: String,
    activity_ar: String,
    activity_en: String,
    done: u32,
    /// 0 while unknown.
    total: u32,
}

/// What follows `AGENT|` in the agents' log: id|state|name|activity|done|total,
/// with names and activities as `arabic<TAB>english`.
fn parse_agent(line: &str) -> Option<AgentCard> {
    let fields: Vec<&str> = line.split('|').collect();
    let [id, state, name, activity, done, total] = fields[..] else { return None };
    let both = |text: &str| {
        let (ar, en) = text.split_once('\t').unwrap_or((text, text));
        (ar.to_owned(), en.to_owned())
    };
    let ((name_ar, name_en), (activity_ar, activity_en)) = (both(name), both(activity));
    Some(AgentCard {
        id: id.to_owned(),
        state: state.to_owned(),
        name_ar,
        name_en,
        activity_ar,
        activity_en,
        done: done.trim().parse().unwrap_or(0),
        total: total.trim().parse().unwrap_or(0),
    })
}

/// The same for a translating agent; they are kept in number order.
fn put_worker(workers: &mut Vec<Worker>, worker: Worker) {
    match workers.binary_search_by_key(&worker.id, |w| w.id) {
        Ok(at) => workers[at] = worker,
        Err(at) => workers.insert(at, worker),
    }
}

/// A later report of the same agent replaces its card in place.
fn put_agent(cards: &mut Vec<AgentCard>, card: AgentCard) {
    match cards.iter_mut().find(|c| c.id == card.id) {
        Some(old) => *old = card,
        None => cards.push(card),
    }
}

#[derive(Default)]
pub struct Lab {
    prefs: Preferences,
    /// Project-scoped dialect assignments (never saved in global `settings.json`).
    accent_assignments: AccentAssignment,
    /// Group/place keys explicitly set by the user in this project (protected during re-discovery).
    user_accent_groups: HashSet<String>,
    user_accent_places: HashSet<String>,
    accents: Vec<AccentProfile>,
    broken_accent_files: Vec<BrokenAccentFile>,
    games: Vec<InstalledGame>,
    game_dir: String,
    scan: Option<GameScan>,
    /// Names the project file; empty while no game is open.
    project_title: String,
    settings: PackSettings,
    entries: Vec<HarnessEntry>,
    knowledge: Knowledge,
    cloud_batch: Option<CloudBatchState>,
    dirty: bool,
    dirty_gen: u64,
    save_error: Option<String>,
    keyring_error: Option<String>,
    settings_warning: Option<String>,

    busy: bool,
    running: Option<Arc<Control>>,
    run_total: usize,
    /// The last online lookup found no wiki, so the user is asked for its link.
    wiki_missing: bool,
    /// Lines the active run still owns; all others stay editable.
    queued: HashSet<usize>,
    log: Vec<String>,
    /// The active "know the game" lookup, so it can be stopped.
    discovering: Option<Arc<Control>>,
    /// Game files the last extraction could not read.
    skipped: Vec<String>,
    agent_steps: Vec<AgentStep>,
    /// Short notes of the search, as `arabic<TAB>english`.
    agent_thoughts: Vec<String>,
    agents: Vec<AgentCard>,
    /// The translating agents of the current or last run.
    workers: Vec<Worker>,
    discovery_started: Option<Instant>,
    /// "stopped" or "failed" when the last search left the earlier results in place.
    discovery_outcome: Option<&'static str>,
    report: Option<Value>,

    source_file: Option<PathBuf>,
    /// Immutable original template for single-file mode (never overwritten on export).
    file_text: String,
    pack_files: Vec<PathBuf>,
    originals_dir: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RowFilter {
    All,
    Untranslated,
    Review,
    Done,
}

#[derive(Default, Deserialize)]
struct Edit {
    translation: Option<String>,
    answer: Option<String>,
    character: Option<String>,
    accent_override: Option<String>,
    selected: Option<bool>,
}

/// The agent's own texts come as `arabic<TAB>english`; a model's have one form.
fn said(text: &str, english: bool) -> String {
    text.split_once('\t').map_or(text, |(ar, en)| if english { en } else { ar }).to_owned()
}

fn split_groups(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned).collect()
}

/// Splits an identifier/path string into lowercase word tokens (camelCase + delimiter aware)
/// so place matching does not confuse `"bay"` with `"maybe_bay"`.
fn match_tokens(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut prev_lower = false;
    for c in text.chars() {
        if !c.is_alphanumeric() || (c.is_uppercase() && prev_lower) {
            out.push(String::new());
        }
        if c.is_alphanumeric() {
            out.last_mut().unwrap().extend(c.to_lowercase());
        }
        prev_lower = c.is_lowercase() || c.is_numeric();
    }
    out.retain(|w| !w.is_empty());
    out
}

fn place_matches_location(file: &str, key: &str, place: &str) -> bool {
    let needle_tokens = match_tokens(place);
    if needle_tokens.is_empty() {
        return false;
    }
    let hay = match_tokens(&format!("{file} {key}"));
    if needle_tokens.len() == 1 {
        let target = &needle_tokens[0];
        hay.iter().any(|t| t == target)
    } else {
        hay.windows(needle_tokens.len()).any(|w| w == needle_tokens.as_slice())
    }
}

/// A line's note in words: problem codes are explained, a question stays as it is.
fn note_text(note: &str, english: bool) -> String {
    if note == project::SOURCE_CHANGED {
        return if english {
            "the game's text changed; check the old translation"
        } else {
            "تغيّر النص الأصلي في اللعبة؛ راجع الترجمة القديمة"
        }
        .into();
    }
    if note.contains("ProtectedTokensChanged") {
        return explain("PLACEHOLDERS", english);
    }
    let words: Vec<String> = note.split_whitespace().map(|code| explain(code, english)).collect();
    let codes = note.split_whitespace().zip(&words).all(|(code, text)| code != text);
    if codes { words.join(if english { ", " } else { "، " }) } else { note.to_owned() }
}

/// A question the agent asked, not a problem code; it is asked in Arabic.
fn is_question(entry: &HarnessEntry) -> bool {
    entry.status == EntryStatus::NeedsReview
        && entry.note.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}

/// Work on a single imported file, kept so a crash loses nothing.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct FileWork {
    source_file: PathBuf,
    file_text: String,
    entries: Vec<HarnessEntry>,
    knowledge: Knowledge,
    accent_assignments: Option<AccentAssignment>,
    cloud_batch: Option<CloudBatchState>,
    dirty: bool,
}

impl Default for FileWork {
    fn default() -> Self {
        Self {
            source_file: PathBuf::new(),
            file_text: String::new(),
            entries: Vec::new(),
            knowledge: Knowledge::default(),
            accent_assignments: None,
            cloud_batch: None,
            dirty: false,
        }
    }
}

fn file_work_path() -> PathBuf {
    app_data().join("single-file.json")
}

/// Forget the single file being worked on, keeping a copy of its translations.
fn drop_file_work() -> Result<(), String> {
    project::keep_copy(&file_work_path(), "closed")?;
    let _ = fs::remove_file(file_work_path());
    Ok(())
}

/// Extracting or packing from a translated game would treat the translation as
/// the original. Hashes files, so call it from a worker thread.
fn refuse_installed(root: &Path) -> Result<(), String> {
    if installed_status(root, &root.join(BACKUP_FOLDER))?.is_empty() {
        Ok(())
    } else {
        Err("a translation is installed in this game; restore the original files first".into())
    }
}

fn count_backup_files(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += count_backup_files(&path);
        } else if path.is_file() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.eq_ignore_ascii_case("install-journal.json") && !name.ends_with(".gtl-staged") {
                total += 1;
            }
        }
    }
    total
}

fn inspect_game_install(root: &Path) -> GameInstallStatus {
    if root.as_os_str().is_empty() || !root.is_dir() {
        return GameInstallStatus {
            game_root: root.to_string_lossy().into_owned(),
            has_game_folder: false,
            ..Default::default()
        };
    }
    let backup_root = root.join(BACKUP_FOLDER);
    let backup_files = count_backup_files(&backup_root);
    match installed_status(root, &backup_root) {
        Ok(list) => {
            let installed = !list.is_empty();
            let broken = list.iter().any(|p| p.broken);
            let packs = list
                .into_iter()
                .map(|p| InstalledPackInfo {
                    locale: p.locale,
                    release: p.release,
                    pack_sha256: p.pack_sha256,
                    installed_files: p.installed_files,
                    broken: p.broken,
                })
                .collect();
            GameInstallStatus {
                game_root: root.to_string_lossy().into_owned(),
                has_game_folder: true,
                installed,
                broken,
                backup_files,
                packs,
                error: None,
            }
        }
        Err(error) => GameInstallStatus {
            game_root: root.to_string_lossy().into_owned(),
            has_game_folder: true,
            installed: false,
            broken: true,
            backup_files,
            packs: Vec::new(),
            error: Some(error),
        },
    }
}

/// Shared local packs folder also scanned by the standalone Installer app.
fn local_packs_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("GTL_DATA_DIR") {
        let path = PathBuf::from(dir);
        if !path.as_os_str().is_empty() {
            return path.join("packs");
        }
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("GameTranslationLab").join("packs")
}

fn mirror_pack_to_local_library(settings: &PackSettings, archive: &[u8]) {
    let dir = local_packs_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let safe = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
            .collect()
    };
    let name = format!(
        "{}-{}-{}.zip",
        game_id_from_title(&settings.title),
        safe(&settings.locale),
        safe(&settings.release)
    );
    let _ = project::write_atomic(&dir.join(name), archive);
}

/// The store's name for a game, as the installer shows it, else the folder's.
fn title_of(games: &[InstalledGame], root: &Path) -> String {
    games.iter().find(|g| g.path == root).map_or_else(|| game_title(root), |g| g.title.clone())
}

fn accent_folder() -> PathBuf {
    app_data().join("accents")
}

fn settings_path() -> PathBuf {
    app_data().join("settings.json")
}

fn lock(shared: &Shared) -> MutexGuard<'_, Lab> {
    shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Detached save payload taken under `Mutex<Lab>` and written to disk outside the lock.
enum SaveSnapshot {
    Project { title: String, saved: project::Saved, generation: u64 },
    File { work: FileWork, generation: u64 },
}

impl SaveSnapshot {
    fn generation(&self) -> u64 {
        match self {
            Self::Project { generation, .. } | Self::File { generation, .. } => *generation,
        }
    }

    fn write(self) -> Result<(), String> {
        match self {
            Self::Project { title, saved, .. } => project::save(&title, &saved),
            Self::File { work, .. } => serde_json::to_vec(&work)
                .map_err(|e| e.to_string())
                .and_then(|raw| project::write_atomic(&file_work_path(), &raw)),
        }
    }
}

/// Snapshots dirty state under the mutex, releases the mutex immediately, writes
/// atomically to disk, and reconciles dirty/error flags afterwards.
fn save_non_blocking(shared: &Shared) -> Result<(), String> {
    let snapshot = {
        let lab = lock(shared);
        lab.make_save_snapshot()
    };
    let Some(snapshot) = snapshot else {
        return Ok(());
    };
    let generation = snapshot.generation();
    let result = snapshot.write();
    let mut lab = lock(shared);
    match &result {
        Ok(()) => {
            if lab.dirty_gen == generation {
                lab.dirty = false;
            }
            lab.save_error = None;
        }
        Err(err) => {
            lab.save_error = Some(err.clone());
        }
    }
    result
}

impl Lab {
    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.dirty_gen = self.dirty_gen.wrapping_add(1);
    }

    fn make_save_snapshot(&self) -> Option<SaveSnapshot> {
        if !self.dirty {
            return None;
        }
        if self.file_mode() {
            let source_file = self.source_file.clone()?;
            return Some(SaveSnapshot::File {
                work: FileWork {
                    source_file,
                    file_text: self.file_text.clone(),
                    entries: self.entries.clone(),
                    knowledge: self.knowledge.clone(),
                    accent_assignments: Some(self.accent_assignments.clone()),
                    cloud_batch: self.cloud_batch.clone(),
                    dirty: self.dirty,
                },
                generation: self.dirty_gen,
            });
        }
        if self.project_title.is_empty() {
            return None;
        }
        Some(SaveSnapshot::Project {
            title: self.project_title.clone(),
            saved: project::Saved {
                settings: self.settings.clone(),
                entries: self.entries.clone(),
                knowledge: self.knowledge.clone(),
                accent_assignments: Some(self.accent_assignments.clone()),
                skipped: self.skipped.clone(),
                cloud_batch: self.cloud_batch.clone(),
            },
            generation: self.dirty_gen,
        })
    }

    /// Synchronous save used in tests or before closing/switching projects.
    fn save_project(&mut self) -> Result<(), String> {
        let Some(snapshot) = self.make_save_snapshot() else {
            return Ok(());
        };
        let generation = snapshot.generation();
        let result = snapshot.write();
        match &result {
            Ok(()) => {
                if self.dirty_gen == generation {
                    self.dirty = false;
                }
                self.save_error = None;
            }
            Err(err) => {
                self.save_error = Some(err.clone());
            }
        }
        result
    }

    fn load_settings(&mut self) {
        self.settings_warning = None;
        let path = settings_path();
        let raw = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.prefs = Preferences::default();
                return;
            }
            Err(e) => {
                self.settings_warning = Some(format!("could not read settings.json: {e}"));
                self.prefs = Preferences::default();
                return;
            }
        };
        let slice = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
        let value: Value = match serde_json::from_slice(slice) {
            Ok(v) => v,
            Err(err) => {
                let bak = path.with_extension("json.bak");
                let _ = fs::copy(&path, &bak);
                self.settings_warning = Some(format!(
                    "settings.json was corrupt ({err}); backed up to settings.json.bak and loaded defaults"
                ));
                self.prefs = Preferences::default();
                return;
            }
        };

        self.game_dir = value["game_dir"].as_str().unwrap_or_default().to_owned();

        if value["schema_version"].as_u64() == Some(SETTINGS_SCHEMA_VERSION as u64)
            && value["providers"].is_array()
        {
            match serde_json::from_value::<Preferences>(value) {
                Ok(mut prefs) => {
                    let loaded_catalog = prefs.catalog_url.clone();
                    prefs.sanitize();
                    let migrated_catalog = loaded_catalog != prefs.catalog_url;
                    self.prefs = prefs;
                    if migrated_catalog {
                        let _ = self.save_settings();
                    }
                }
                Err(err) => {
                    let bak = path.with_extension("json.bak");
                    let _ = fs::copy(&path, &bak);
                    self.settings_warning = Some(format!(
                        "settings.json v2 fields were invalid ({err}); backed up to settings.json.bak"
                    ));
                    self.prefs = Preferences::default();
                }
            }
            return;
        }

        // Seamless v1 -> v2 migration.
        let mut prefs = Preferences::default();
        let old_url_raw = value["model_url"].as_str().unwrap_or_default().trim().to_owned();
        let old_url_norm = normalize_base_url(if old_url_raw.is_empty() {
            LOCAL_MODEL_URL
        } else {
            &old_url_raw
        });
        let old_model = value["model"].as_str().unwrap_or_default().trim().to_owned();
        let old_agent_model = value["agent_model"].as_str().unwrap_or_default().trim().to_owned();
        let old_rate_limit = u32::try_from(value["rate_limit"].as_u64().unwrap_or(0)).unwrap_or(0);
        let old_timeout = value["timeout_secs"].as_u64().unwrap_or(0);
        let old_workers = value["workers"].as_u64().unwrap_or(0) as usize;
        let old_batch_lines = value["batch_lines"].as_u64().unwrap_or(0) as usize;
        let old_batch_words = value["batch_words"].as_u64().unwrap_or(0) as usize;

        if value["english"].as_bool().unwrap_or(false) {
            prefs.ui_lang = "en".into();
        }
        prefs.online_wiki = value["online"].as_bool().unwrap_or(true);
        if let Some(cat) = value["catalog_url"].as_str().filter(|s| !s.trim().is_empty()) {
            prefs.catalog_url = cat.trim().to_owned();
        }
        if old_workers > 0 {
            prefs.workers = old_workers;
        }
        if old_batch_lines > 0 {
            prefs.batch_lines = old_batch_lines;
        }
        prefs.batch_words = old_batch_words;

        // Match an existing built-in provider or add a custom one.
        let provider_id = if let Some(found) = prefs
            .providers
            .iter_mut()
            .find(|p| normalize_base_url(&p.base_url).eq_ignore_ascii_case(&old_url_norm))
        {
            if old_rate_limit > 0 {
                found.rate_limit_rpm = old_rate_limit;
            }
            if old_timeout > 0 {
                found.timeout_secs = old_timeout;
            }
            found.id.clone()
        } else {
            let id = next_unique_id(
                "custom",
                prefs.providers.iter().map(|p| p.id.clone()),
            );
            prefs.providers.push(ProviderConfig {
                id: id.clone(),
                name: "Custom Provider".into(),
                kind: ProviderKind::infer(&old_url_norm),
                base_url: old_url_norm.clone(),
                keys: Vec::new(),
                rate_limit_rpm: old_rate_limit,
                timeout_secs: if old_timeout > 0 { old_timeout } else { 120 },
                default_workers: if old_workers > 0 { old_workers } else { 4 },
                max_tokens: DEFAULT_MAX_TOKENS,
                cached_models: Vec::new(),
            });
            id
        };

        // Migrate any saved v1 keyring secret (`model <url>`) into `provider:<id>:key-1`.
        let legacy_account = format!(
            "model {}",
            if old_url_raw.is_empty() {
                LOCAL_MODEL_URL
            } else {
                old_url_raw.trim_end_matches('/')
            }
        );
        match load_api_key(&legacy_account) {
            Ok(Some(secret)) if !secret.trim().is_empty() => {
                let key_id = "key-1".to_owned();
                let new_account = provider_key_account(&provider_id, &key_id);
                if store_api_key(&new_account, &secret).is_ok()
                    && let Some(prov) = prefs.provider_mut(&provider_id)
                {
                    prov.keys.push(ProviderKeyMeta {
                        id: key_id,
                        label: "Migrated key".into(),
                        enabled: true,
                        last4: mask_key_last4(&secret),
                    });
                }
            }
            Ok(_) => {}
            Err(err) => {
                self.keyring_error = Some(err);
            }
        }

        prefs.roles.translator = RoleTarget {
            provider_id: provider_id.clone(),
            model: old_model,
        };
        if !old_agent_model.is_empty() {
            let role = RoleTarget { provider_id, model: old_agent_model };
            prefs.roles.fixer = Some(role.clone());
            prefs.roles.director = Some(role);
        }
        prefs.sanitize();
        self.prefs = prefs;
        let _ = self.save_settings();
    }

    fn save_settings(&self) -> Result<(), String> {
        let mut value = serde_json::to_value(&self.prefs).map_err(|e| e.to_string())?;
        value["game_dir"] = self.game_dir.clone().into();
        project::write_atomic(
            &settings_path(),
            &serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?,
        )
    }

    /// Reads user accent JSON files, explicitly recording broken files instead of dropping them.
    fn scan_user_accents() -> (Vec<(PathBuf, AccentProfile)>, Vec<BrokenAccentFile>) {
        let mut valid = Vec::new();
        let mut broken = Vec::new();
        let Ok(dir) = fs::read_dir(accent_folder()) else {
            return (valid, broken);
        };
        for item in dir.flatten() {
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            let is_json = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            if !is_json {
                continue;
            }
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("accent.json")
                .to_owned();
            match fs::read(&path).map_err(|e| e.to_string()).and_then(|raw| load_accent_json(&raw)) {
                Ok(accent) => valid.push((path, accent)),
                Err(error) => broken.push(BrokenAccentFile {
                    path: path.to_string_lossy().into_owned(),
                    file_name,
                    error,
                }),
            }
        }
        valid.sort_by(|a, b| a.1.id.cmp(&b.1.id));
        broken.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        (valid, broken)
    }

    /// Built-in presets plus the user's own; a user file with the same id wins.
    fn load_accents(&mut self) {
        self.accents = bundled_accents();
        let (user, broken) = Self::scan_user_accents();
        self.broken_accent_files = broken;
        for (_, accent) in user {
            self.accents.retain(|a| a.id != accent.id);
            self.accents.push(accent);
        }
        self.ensure_default_project_accent();
    }

    fn ensure_default_project_accent(&mut self) {
        let known = |id: &String| self.accents.iter().any(|a| &a.id == id);
        if !self.accent_assignments.default_accent_id.as_ref().is_some_and(known) {
            self.accent_assignments.default_accent_id = self.accents.first().map(|a| a.id.clone());
        }
    }

    fn accents_payload(&self) -> AccentsPayload {
        let bundled_ids: HashSet<String> = bundled_accents().into_iter().map(|a| a.id).collect();
        let (user, broken) = Self::scan_user_accents();
        let user_ids: HashSet<String> = user.into_iter().map(|(_, a)| a.id).collect();
        let accents = self
            .accents
            .iter()
            .map(|profile| {
                let is_bundled = bundled_ids.contains(&profile.id);
                let has_user_file = user_ids.contains(&profile.id);
                AccentItem {
                    validation_issues: profile.validate_detailed(),
                    profile: profile.clone(),
                    is_bundled,
                    is_custom: !is_bundled,
                    is_modified: is_bundled && has_user_file,
                }
            })
            .collect();
        AccentsPayload {
            accents,
            broken_files: broken,
            accent_folder: accent_folder().to_string_lossy().into_owned(),
        }
    }

    fn effective_catalog_url(&self) -> String {
        resolve_catalog_url(&self.prefs.catalog_url)
    }

    fn catalog_account(&self) -> String {
        format!("catalog {}", self.effective_catalog_url())
    }

    /// Builds a v2 [`Client`] for `provider_id`, loading all enabled keys from the
    /// OS keyring and applying RPM/timeout limits. Never swallows keyring errors.
    fn build_client(&mut self, provider_id: &str) -> Result<Client, String> {
        let provider = self
            .prefs
            .provider(provider_id)
            .cloned()
            .ok_or_else(|| format!("unknown provider '{provider_id}'"))?;
        let mut secrets = Vec::new();
        for key_meta in provider.keys.iter().filter(|k| k.enabled) {
            let account = provider_key_account(&provider.id, &key_meta.id);
            match load_api_key(&account) {
                Ok(Some(secret)) if !secret.trim().is_empty() => secrets.push(secret),
                Ok(_) => {}
                Err(err) => {
                    let msg = format!(
                        "could not read API key '{}' from OS keyring: {err}",
                        key_meta.label
                    );
                    self.keyring_error = Some(msg.clone());
                    return Err(msg);
                }
            }
        }
        self.keyring_error = None;
        let client = Client::new(provider.kind, &provider.base_url, secrets)
            .with_max_tokens(provider.max_tokens);
        client.set_rate_limit(provider.rate_limit_rpm);
        client.set_timeout(provider.timeout_secs);
        Ok(client)
    }

    fn resolve_translator(&mut self) -> Result<(Client, String), String> {
        let target = self.prefs.roles.translator.clone();
        if target.model.trim().is_empty() {
            return Err("choose a translation model first".into());
        }
        let client = self.build_client(&target.provider_id)?;
        Ok((client, target.model.trim().to_owned()))
    }

    fn resolve_fixer(&mut self) -> Result<Option<(Client, String)>, String> {
        let candidate = self
            .prefs
            .roles
            .fixer
            .clone()
            .or_else(|| self.prefs.roles.director.clone())
            .or_else(|| {
                let t = &self.prefs.roles.translator;
                (!t.model.trim().is_empty() && !translation_only(&t.model)).then(|| t.clone())
            });
        let Some(target) = candidate else {
            return Ok(None);
        };
        if target.model.trim().is_empty() || translation_only(&target.model) {
            return Ok(None);
        }
        let client = self.build_client(&target.provider_id)?;
        Ok(Some((client, target.model.trim().to_owned())))
    }

    fn resolve_director(&mut self) -> Result<(Client, String), String> {
        let target = self
            .prefs
            .roles
            .director
            .clone()
            .or_else(|| self.prefs.roles.fixer.clone())
            .unwrap_or_else(|| self.prefs.roles.translator.clone());
        if target.model.trim().is_empty() {
            return Err("choose a translation or director model first".into());
        }
        if translation_only(&target.model) {
            return Err("this model only translates; choose a director/agent model".into());
        }
        let client = self.build_client(&target.provider_id)?;
        Ok((client, target.model.trim().to_owned()))
    }

    fn idle(&self) -> Result<(), String> {
        if self.busy || self.running.is_some() {
            Err("another operation is still running".into())
        } else {
            Ok(())
        }
    }

    fn load_file_work(&mut self) {
        let work = fs::read(file_work_path())
            .ok()
            .and_then(|raw| serde_json::from_slice::<FileWork>(&raw).ok());
        if let Some(work) = work {
            self.source_file = Some(work.source_file);
            self.file_text = work.file_text;
            self.entries = work.entries;
            self.knowledge = work.knowledge;
            self.cloud_batch = work.cloud_batch;
            if let Some(assignments) = work.accent_assignments {
                self.accent_assignments = assignments;
            }
            self.ensure_default_project_accent();
            self.dirty = work.dirty;
        }
    }

    /// Lines from a single imported file live only in memory until exported.
    fn file_mode(&self) -> bool {
        self.project_title.is_empty() && self.source_file.is_some() && !self.entries.is_empty()
    }

    fn begin_open(&mut self, path: &Path) -> Result<(), String> {
        self.forget_search();
        self.save_project()?;
        // The user chose to leave the single file behind.
        if self.file_mode() {
            drop_file_work()?;
        }
        let prefs = std::mem::take(&mut self.prefs);
        *self = Self {
            prefs,
            accents: std::mem::take(&mut self.accents),
            broken_accent_files: std::mem::take(&mut self.broken_accent_files),
            games: std::mem::take(&mut self.games),
            game_dir: path.to_string_lossy().into_owned(),
            busy: self.busy,
            keyring_error: self.keyring_error.clone(),
            settings_warning: self.settings_warning.clone(),
            ..Default::default()
        };
        self.ensure_default_project_accent();
        self.save_settings()
    }

    fn finish_open(&mut self, path: &Path, result: Result<GameScan, String>) -> Result<(), String> {
        let root = resolve_game_root(path);
        let title = title_of(&self.games, &root);
        let folder_title = game_title(&root);
        // On error the title stays empty so autosave cannot overwrite the damaged file.
        let saved = match project::load(&title)? {
            Some(saved) => saved,
            // Projects used to be named after the folder.
            None => project::load(&folder_title)?.unwrap_or_default(),
        };
        self.entries = saved.entries;
        self.skipped = saved.skipped;
        self.settings = saved.settings;
        if self.settings.title == folder_title {
            self.settings.title = title.clone();
        }
        self.knowledge = saved.knowledge;
        self.cloud_batch = saved.cloud_batch;
        self.attribute();
        self.accent_assignments = saved.accent_assignments.unwrap_or_default();
        self.user_accent_groups.clear();
        self.user_accent_places.clear();
        self.ensure_default_project_accent();
        self.project_title = title.clone();
        let new_project = self.settings.title.is_empty();
        if new_project {
            self.settings = PackSettings {
                title,
                locale: "ar".into(),
                release: "1.0.0".into(),
                target_lang: "ar".into(),
                shape_width: 38,
                ..Default::default()
            };
        }
        let scan = result?;
        let ships = |code: &str| scan.languages.iter().any(|l| l.code == code);
        if new_project {
            self.settings.shape = scan.shape;
            self.settings.replace_font = scan.fonts;
        }
        if new_project || (!scan.new_language && !ships(&self.settings.target_lang)) {
            self.settings.target_lang = scan.target.clone();
        }
        self.settings.replace_font &= scan.fonts;
        if !ships(&self.settings.source_lang) {
            self.settings.source_lang =
                scan.languages.first().ok_or("no text was found")?.code.clone();
        }
        self.scan = Some(scan);
        Ok(())
    }

    fn count(&self, status: EntryStatus) -> usize {
        self.entries.iter().filter(|e| e.status == status).count()
    }

    fn counts_json(&self) -> Value {
        json!({
            "total": self.entries.len(),
            "passed": self.count(EntryStatus::Passed),
            "review": self.count(EntryStatus::NeedsReview),
            "failed": self.count(EntryStatus::Failed),
            "waiting": self.todo(false).len(),
            "redo": self.todo(true).len(),
            "selected": self.entries.iter().filter(|e| e.selected).count(),
        })
    }

    /// Selected lines for the next run. Drafts waiting for the user's answer are
    /// redone only when asked for, so a new run never discards them.
    fn todo(&self, review: bool) -> HashSet<usize> {
        let wanted = |e: &HarnessEntry| match e.status {
            _ if e.redo => !review,
            EntryStatus::Passed => false,
            EntryStatus::NeedsReview => review,
            EntryStatus::Pending | EntryStatus::Failed => !review,
        };
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.selected && wanted(e))
            .map(|(i, _)| i)
            .collect()
    }

    fn agent_lines(&self) -> Vec<Line> {
        // A line to redo is translated afresh, not influenced by its old text.
        let old = |e: &HarnessEntry, text: &str| if e.redo { String::new() } else { text.to_owned() };
        let line = |(id, e): (usize, &HarnessEntry)| Line {
            id,
            file: e.file.clone(),
            key: e.key.clone(),
            source: e.source.clone(),
            translation: old(e, &e.translation),
            note: old(e, &e.note),
            answer: old(e, &e.answer),
            character: if e.inferred { String::new() } else { e.character.clone() },
            accent: e.accent_override.clone(),
            groups: split_groups(&e.groups),
            place: e.place.clone(),
        };
        self.entries.iter().enumerate().map(line).collect()
    }

    /// The lines of a run. One the user asks to have translated again (`only`)
    /// is not first checked as it stands, which could just accept the old text.
    fn lines_for(&self, only: Option<usize>) -> Vec<Line> {
        let mut lines = self.agent_lines();
        if let Some(line) = only.and_then(|index| lines.get_mut(index))
            && line.answer.trim().is_empty()
        {
            line.note.clear();
        }
        lines
    }

    /// Builds a dummy-model [`Job`] suitable for offline Agent Pack export/import or Cloud Batch.
    fn offline_job(&self, todo: HashSet<usize>) -> Job {
        let dummy = Model {
            provider: game_translation_model_provider::OpenAiProvider::local_lm_studio(),
            name: self.prefs.roles.translator.model.clone(),
        };
        Job {
            model: dummy,
            fixer: None,
            game: self.settings.title.clone(),
            lines: self.agent_lines(),
            todo,
            knowledge: self.knowledge.clone(),
            accents: self.accents.clone(),
            assignments: self.accent_assignments.clone(),
            workers: self.prefs.workers,
        }
    }

    fn apply_agent_pack_metadata(
        &mut self,
        characters: &[Character],
        glossary: Option<&str>,
        casting: Option<&AgentPackCasting>,
    ) {
        let mut changed = false;
        if !characters.is_empty() {
            let canon = |s: &str| -> String {
                s.chars()
                    .filter(|c| c.is_alphanumeric())
                    .flat_map(char::to_lowercase)
                    .collect()
            };
            for inc in characters {
                if inc.name.trim().is_empty() {
                    continue;
                }
                let inc_canon = canon(&inc.name);
                if let Some(cur) = self
                    .knowledge
                    .characters
                    .iter_mut()
                    .find(|c| canon(&c.name) == inc_canon)
                {
                    let locked = cur.confirmed;
                    let fill_str = |dst: &mut String, src: &str, locked: bool, ch: &mut bool| {
                        let s = src.trim();
                        if !s.is_empty() && dst != s && (!locked || dst.trim().is_empty()) {
                            *dst = s.to_owned();
                            *ch = true;
                        }
                    };
                    fill_str(&mut cur.arabic_name, &inc.arabic_name, locked, &mut changed);
                    fill_str(&mut cur.role, &inc.role, locked, &mut changed);
                    fill_str(&mut cur.bio, &inc.bio, locked, &mut changed);
                    fill_str(&mut cur.place, &inc.place, locked, &mut changed);
                    fill_str(&mut cur.accent, &inc.accent, locked, &mut changed);
                    if inc.gender != game_translation_lab_core::Gender::Unknown
                        && cur.gender != inc.gender
                        && (!locked || cur.gender == game_translation_lab_core::Gender::Unknown)
                    {
                        cur.gender = inc.gender.clone();
                        changed = true;
                    }
                    if !inc.groups.is_empty()
                        && (!locked || cur.groups.is_empty())
                        && cur.groups != inc.groups
                    {
                        cur.groups = inc.groups.clone();
                        changed = true;
                    }
                    for alias in &inc.aliases {
                        let a = alias.trim();
                        if !a.is_empty() && !cur.aliases.iter().any(|x| x.eq_ignore_ascii_case(a)) {
                            cur.aliases.push(a.to_owned());
                            changed = true;
                        }
                    }
                } else {
                    let mut added = inc.clone();
                    if added.source.trim().is_empty() {
                        added.source = "agent".into();
                    }
                    self.knowledge.characters.push(added);
                    changed = true;
                }
            }
        }
        if let Some(gl) = glossary.filter(|s| !s.trim().is_empty()) {
            if self.knowledge.glossary != gl {
                self.knowledge.glossary = gl.to_owned();
                changed = true;
            }
        }
        if let Some(c) = casting {
            if let Some(def_id) = c
                .default_accent_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if self.accents.iter().any(|a| a.id == def_id) {
                    self.accent_assignments.default_accent_id = Some(def_id.to_owned());
                    changed = true;
                }
            }
            for (k, v) in &c.group_accents {
                let (k, v) = (k.trim(), v.trim());
                if !k.is_empty() && !v.is_empty() && self.accents.iter().any(|a| a.id == v) {
                    self.accent_assignments
                        .group_accent_ids
                        .insert(k.to_owned(), v.to_owned());
                    self.knowledge.group_accents.insert(k.to_owned(), v.to_owned());
                    changed = true;
                }
            }
            for (k, v) in &c.place_accents {
                let (k, v) = (k.trim(), v.trim());
                if !k.is_empty() && !v.is_empty() && self.accents.iter().any(|a| a.id == v) {
                    self.accent_assignments
                        .place_accent_ids
                        .insert(k.to_owned(), v.to_owned());
                    self.knowledge.place_accents.insert(k.to_owned(), v.to_owned());
                    changed = true;
                }
            }
            let valid_prio: Vec<String> = c
                .priority
                .iter()
                .filter(|s| matches!(s.as_str(), "character" | "group" | "place"))
                .cloned()
                .collect();
            if !valid_prio.is_empty() {
                self.accent_assignments.priority = valid_prio;
                changed = true;
            }
            if let Some(notes) = c.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if self.knowledge.notes.trim().is_empty() {
                    self.knowledge.notes = notes.to_owned();
                    changed = true;
                }
            }
        }
        if changed {
            self.mark_dirty();
        }
    }

    fn apply_imported_lines(&mut self, items: &[ImportedLine]) {
        for item in items {
            let Some(entry) = self.entries.get_mut(item.entry_index) else {
                continue;
            };
            entry.translation = item.translation.clone();
            entry.answer.clear();
            entry.redo = false;
            if item.passed {
                entry.status = EntryStatus::Passed;
                entry.note.clear();
            } else {
                entry.status = EntryStatus::NeedsReview;
                entry.note = item.issues.join(" ");
            }
        }
        if !items.is_empty() {
            self.mark_dirty();
        }
    }

    fn matching(&self, filter: RowFilter, search: &str, speaker: Option<&str>) -> Vec<usize> {
        let search = search.trim().to_lowercase();
        let state = |e: &HarnessEntry| match filter {
            RowFilter::All => true,
            RowFilter::Untranslated => matches!(e.status, EntryStatus::Pending | EntryStatus::Failed),
            RowFilter::Review => e.status == EntryStatus::NeedsReview,
            RowFilter::Done => e.status == EntryStatus::Passed,
        };
        let found = |e: &HarnessEntry| {
            search.is_empty()
                || [&e.key, &e.source, &e.translation, &e.character, &e.file]
                    .iter()
                    .any(|t| t.to_lowercase().contains(&search))
        };
        let said = |e: &HarnessEntry| speaker.is_none_or(|name| self.says(e, name));
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| state(e) && found(e) && said(e))
            .map(|(i, _)| i)
            .collect()
    }

    /// The name and aliases a character's lines may carry, lowercased.
    fn names_of(&self, name: &str) -> Vec<String> {
        let name = name.trim().to_lowercase();
        let known = self.knowledge.characters.iter().find(|c| {
            std::iter::once(&c.name).chain(&c.aliases).any(|n| n.to_lowercase() == name)
        });
        let others = known.into_iter().flat_map(|c| std::iter::once(&c.name).chain(&c.aliases));
        others.map(|n| n.to_lowercase()).chain([name]).collect()
    }

    /// Names each line's speaker as the agent reads it, so lines can be counted
    /// and shown by character before they are translated.
    fn attribute(&mut self) {
        for entry in self.entries.iter_mut().filter(|e| e.inferred || e.character.is_empty()) {
            let line = Line {
                file: entry.file.clone(),
                key: entry.key.clone(),
                source: entry.source.clone(),
                ..Default::default()
            };
            entry.character = self.knowledge.speaker_of(&line);
            entry.inferred = !entry.character.is_empty();
        }
    }

    /// Whether a character says anything in a line, named or not.
    fn says(&self, e: &HarnessEntry, name: &str) -> bool {
        let line = Line {
            file: e.file.clone(),
            key: e.key.clone(),
            source: e.source.clone(),
            character: e.character.clone(),
            ..Default::default()
        };
        self.knowledge.speaks_in(&line, name)
    }

    /// Case-insensitive speaker roster counts: merges `"Mira"` and `"mira"` under
    /// canonical casing (preferring `knowledge.characters` casing, else first seen).
    fn speaker_roster(&self) -> BTreeMap<String, usize> {
        let mut canonical_names: HashMap<String, String> = HashMap::new();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();

        for ch in &self.knowledge.characters {
            let key = ch.name.trim().to_lowercase();
            if !key.is_empty() {
                canonical_names.entry(key).or_insert_with(|| ch.name.clone());
                counts.entry(ch.name.clone()).or_insert(0);
            }
        }
        for entry in self.entries.iter().filter(|e| !e.character.trim().is_empty()) {
            let trimmed = entry.character.trim();
            let key = trimmed.to_lowercase();
            let display = canonical_names
                .entry(key)
                .or_insert_with(|| trimmed.to_owned())
                .clone();
            *counts.entry(display).or_default() += 1;
        }
        if let Some(player) = self.knowledge.player() {
            let player_lower = player.name.trim().to_lowercase();
            let replies = self
                .entries
                .iter()
                .filter(|e| {
                    e.source.contains("<hpage")
                        && e.character.trim().to_lowercase() != player_lower
                })
                .count();
            let display = canonical_names
                .get(&player_lower)
                .cloned()
                .unwrap_or_else(|| player.name.clone());
            *counts.entry(display).or_default() += replies;
        }
        counts
    }

    fn row_with_classifier(&self, index: usize, sorter: &Classifier) -> Value {
        let english = self.prefs.english();
        let problem = self.entries.get(index).map(|e| note_text(&e.note, english));
        let entry = self.entries.get(index);
        let kind = entry.map(|e| sorter.category(&e.file, &e.key, &e.source));
        let question = entry.is_some_and(is_question);
        let speaker = entry.map_or("", |e| e.character.as_str());
        json!({
            "index": index,
            "speaker": speaker,
            "locked": self.queued.contains(&index),
            "entry": entry,
            "problem": problem,
            "type": kind,
            "question": question,
        })
    }

    fn row(&self, index: usize) -> Value {
        let sorter = Classifier::new(&self.knowledge);
        self.row_with_classifier(index, &sorter)
    }

    /// `after` opens the page holding the first match past that line, so moving
    /// on still works when edited lines have left the filter.
    fn page(
        &self,
        filter: RowFilter,
        search: &str,
        speaker: Option<&str>,
        page: usize,
        after: Option<usize>,
    ) -> Value {
        let found = self.matching(filter, search, speaker);
        let pages = found.len().div_ceil(ROWS_PER_PAGE).max(1);
        let page = after
            .map_or(page, |after| found.partition_point(|&i| i <= after) / ROWS_PER_PAGE)
            .min(pages - 1);
        let sorter = Classifier::new(&self.knowledge);
        let rows: Vec<Value> = found
            .iter()
            .skip(page * ROWS_PER_PAGE)
            .take(ROWS_PER_PAGE)
            .map(|&i| self.row_with_classifier(i, &sorter))
            .collect();
        json!({"page": page, "pages": pages, "total": found.len(), "rows": rows})
    }

    fn edit(&mut self, index: usize, edit: Edit) -> Result<Vec<String>, String> {
        if self.busy || self.queued.contains(&index) {
            return Err("this line is being translated".into());
        }
        let entry = self.entries.get_mut(index).ok_or("this line no longer exists")?;
        let mut issues = Vec::new();
        if let Some(text) = edit.translation {
            (entry.status, entry.note) =
                match validate_translation_row(&entry.key, &entry.source, &entry.key, &text) {
                    _ if text.trim().is_empty() => (EntryStatus::Pending, String::new()),
                    Ok(()) => (EntryStatus::Passed, String::new()),
                    Err(error) => {
                        issues.push(error.clone());
                        (EntryStatus::NeedsReview, error)
                    }
                };
            entry.translation = text;
            entry.answer.clear();
            entry.redo = false;
        }
        if let Some(answer) = edit.answer {
            entry.answer = answer;
        }
        if let Some(character) = edit.character {
            entry.character = character.trim().to_owned();
            entry.inferred = false;
        }
        if let Some(accent) = edit.accent_override {
            entry.accent_override = accent;
        }
        if let Some(selected) = edit.selected {
            entry.selected = selected;
        }
        self.mark_dirty();
        Ok(issues)
    }

    /// Drops what the previous search, perhaps of another game, reported.
    fn forget_search(&mut self) {
        self.agent_steps.clear();
        self.agent_thoughts.clear();
        self.agents.clear();
        self.discovery_outcome = None;
    }

    /// The search did not finish: nothing may stay marked as working.
    fn end_search(&mut self, outcome: &'static str) {
        self.discovery_outcome = Some(outcome);
        for step in self.agent_steps.iter_mut().filter(|s| s.status == "running") {
            step.status = "failed".into();
        }
        for card in self
            .agents
            .iter_mut()
            .filter(|c| matches!(c.state.as_str(), "waiting" | "running"))
        {
            card.state = outcome.into();
        }
    }

    /// Saves a sheet on the user's word. Only the fields they changed are
    /// marked as theirs; the rest keep saying where they came from.
    fn confirm_edit(&mut self, mut character: Character) {
        let old = self
            .knowledge
            .characters
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(&character.name))
            .cloned()
            .unwrap_or_default();
        for (field, changed) in [
            ("arabic_name", character.arabic_name != old.arabic_name),
            ("gender", character.gender != old.gender),
            ("role", character.role != old.role),
            ("bio", character.bio != old.bio),
            ("groups", character.groups != old.groups),
        ] {
            if changed {
                character.origin.insert(field.into(), "user".into());
            }
        }
        if character.avatar_url.is_empty() && !old.avatar_url.is_empty() {
            character.avatar_url = old.avatar_url;
        }
        self.knowledge.confirm(character);
    }

    /// After a dialect change: a speaker's translated lines are done again,
    /// except the ones the user left out.
    fn mark_redo(&mut self, name: &str) {
        let done: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.selected && !e.translation.trim().is_empty() && self.says(e, name))
            .map(|(i, _)| i)
            .collect();
        for &i in &done {
            self.entries[i].redo = true;
        }
        if !done.is_empty() {
            self.mark_dirty();
        }
    }

    /// Sends damaged translations to review, so they stay out of the pack.
    fn flag_damaged(&mut self, found: Vec<(usize, String)>) -> (usize, usize) {
        let (mut count, mut repairable) = (0, 0);
        for (index, problem) in found {
            let Some(entry) = self
                .entries
                .get_mut(index)
                .filter(|e| !e.translation.trim().is_empty())
            else {
                continue;
            };
            entry.status = EntryStatus::NeedsReview;
            entry.note = problem;
            entry.answer.clear();
            count += 1;
            repairable += usize::from(entry.selected);
        }
        if count > 0 {
            self.mark_dirty();
        }
        (count, repairable)
    }

    /// Lines a run for one speaker would translate: those translated before, and new ones.
    fn speaker_work(&self, name: &str) -> (usize, usize) {
        let translated = |e: &HarnessEntry| !e.translation.trim().is_empty();
        let again = self
            .entries
            .iter()
            .filter(|e| e.selected && translated(e) && self.says(e, name))
            .count();
        let new = self
            .todo(false)
            .into_iter()
            .map(|i| &self.entries[i])
            .filter(|e| !translated(e) && self.says(e, name))
            .count();
        (again, new)
    }

    fn status(&self) -> Value {
        let english = self.prefs.english();
        let tail_start = self.log.len().saturating_sub(MAX_STATUS_LOG);
        let log_tail = &self.log[tail_start..];
        let cloud_batch = self.cloud_batch.as_ref().map(CloudBatchView::from);
        let agent_steps: Vec<AgentStep> = self
            .agent_steps
            .iter()
            .map(|s| AgentStep {
                detail: if english { s.detail_en.clone() } else { s.detail_ar.clone() },
                ..s.clone()
            })
            .collect();
        json!({
            "total": self.entries.len(),
            "passed": self.count(EntryStatus::Passed),
            "review": self.count(EntryStatus::NeedsReview),
            "failed": self.count(EntryStatus::Failed),
            "waiting": self.todo(false).len(),
            "redo": self.todo(true).len(),
            "queued": self.queued.len(),
            "run_total": self.run_total,
            "running": self.running.is_some(),
            "stopping": self.running.as_ref().is_some_and(|c| c.stop.load(Ordering::Relaxed)),
            "paused": self.running.as_ref().is_some_and(|c| c.pause.load(Ordering::Relaxed)),
            "log": log_tail,
            "log_total": self.log.len(),
            "discovering": self.discovering.is_some(),
            "discovery_stopping": self.discovering.as_ref().is_some_and(|c| c.stop.load(Ordering::Relaxed)),
            "agent_steps": agent_steps,
            "agent_thoughts": self.agent_thoughts.iter().map(|text| said(text, english)).collect::<Vec<_>>(),
            "agents": self.agents,
            "workers": self.workers,
            "selected": self.entries.iter().filter(|e| e.selected).count(),
            "discovery_seconds": self.discovery_started.map(|at| at.elapsed().as_secs()),
            "discovery_outcome": self.discovery_outcome,
            "busy": self.busy,
            "dirty": self.dirty,
            "save_error": self.save_error,
            "keyring_error": self.keyring_error,
            "settings_warning": self.settings_warning,
            "cloud_batch": cloud_batch,
        })
    }

    fn view(&self) -> Value {
        let english = self.prefs.english();
        let characters = self.speaker_roster();
        let sorter = Classifier::new(&self.knowledge);
        let mut types: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for entry in &self.entries {
            let count = types
                .entry(sorter.category(&entry.file, &entry.key, &entry.source))
                .or_default();
            count.0 += 1;
            count.1 += usize::from(entry.selected);
        }
        let types: Vec<Value> = CATEGORIES
            .iter()
            .filter_map(|(id, _)| {
                types
                    .get(id)
                    .map(|(total, selected)| json!({"id": id, "total": total, "selected": selected}))
            })
            .collect();
        let catalog_token_saved = matches!(
            load_api_key(&self.catalog_account()),
            Ok(Some(ref tok)) if !tok.trim().is_empty()
        ) || DEFAULT_PUBLISH_TOKEN.is_some();
        let accents_payload = self.accents_payload();
        json!({
            "prefs": self.prefs,
            "accent_assignments": self.accent_assignments,
            "accents": self.accents,
            "accents_library": accents_payload,
            "accent_folder": accent_folder(),
            "game_dir": self.game_dir,
            "title": self.project_title,
            "settings": self.settings,
            "scan": self.scan.as_ref().map(|s| json!({
                "root": s.root,
                "engine": s.engine.name(),
                "detail": s.detail,
                "languages": s.languages.iter().map(|l| json!({"code": l.code, "files": l.files})).collect::<Vec<_>>(),
                "target": s.target,
                "new_language": s.new_language,
                "fonts": s.fonts,
            })),
            "characters": characters,
            "types": types,
            "knowledge": self.knowledge,
            "warning": if self.knowledge.warning.is_empty() { String::new() } else { explain(&self.knowledge.warning, english) },
            "skipped": self.skipped,
            "unclear": self.knowledge.unclear().iter().map(|c| &c.name).collect::<Vec<_>>(),
            "wiki_missing": self.wiki_missing,
            "report": self.report,
            "source_file": self.source_file,
            "file_mode": self.file_mode(),
            "pack_files": self.pack_files,
            "originals_dir": self.originals_dir,
            "catalog_token_saved": catalog_token_saved,
            "agent_pack_dir": self.default_agent_pack_dir(),
            "cloud_batch": self.cloud_batch.as_ref().map(CloudBatchView::from),
            "status": self.status(),
        })
    }

    fn default_agent_pack_dir(&self) -> PathBuf {
        project::work_dir(&self.project_title).join("agent_pack")
    }

    /// Rejects output directories (even not-yet-created subfolders) located inside any game folder.
    fn check_output_dir(&self, dir: &Path) -> Result<(), String> {
        let Some(ancestor) = dir.ancestors().find(|p| p.exists()) else {
            return Ok(());
        };
        let canon = ancestor
            .canonicalize()
            .map_err(|e| format!("invalid output folder: {e}"))?;
        let open = Path::new(&self.game_dir);
        let games = self
            .games
            .iter()
            .map(|g| g.path.as_path())
            .chain((!self.game_dir.is_empty()).then_some(open));
        if games
            .filter_map(|g| g.canonicalize().ok())
            .any(|game| canon.starts_with(game))
        {
            return Err("this folder is inside a game folder".into());
        }
        Ok(())
    }

    fn active_game_root(&self) -> Option<PathBuf> {
        if let Some(scan) = &self.scan {
            return Some(scan.root.clone());
        }
        if self.game_dir.trim().is_empty() {
            return None;
        }
        let path = resolve_game_root(Path::new(&self.game_dir));
        path.is_dir().then_some(path)
    }

    fn build_pack_characters(&self) -> Vec<game_translation_lab_core::CharacterProfile> {
        project::build_pack_characters(&self.knowledge, &self.entries, &self.accent_assignments)
    }

    /// Nothing may be written into a game folder, even when picked in a dialog.
    fn check_output(&self, path: &Path) -> Result<(), String> {
        let folder = path
            .parent()
            .and_then(|p| p.canonicalize().ok())
            .ok_or("the folder does not exist")?;
        let open = Path::new(&self.game_dir);
        let games = self
            .games
            .iter()
            .map(|g| g.path.as_path())
            .chain((!self.game_dir.is_empty()).then_some(open));
        if games
            .filter_map(|g| g.canonicalize().ok())
            .any(|game| folder.starts_with(game))
        {
            return Err("this folder is inside a game folder".into());
        }
        Ok(())
    }
}

pub fn open() -> Shared {
    let mut lab = Lab::default();
    lab.load_settings();
    lab.load_accents();
    lab.load_file_work();
    Arc::new(Mutex::new(lab))
}

/// Non-blocking autosave thread: snapshots dirty state under the mutex, releases
/// the lock immediately, and performs JSON serialization + fsync + rename outside the lock.
pub fn start_autosave(shared: Shared) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(AUTOSAVE);
            let _ = save_non_blocking(&shared);
        }
    });
}

/// Saves on exit. Asks first when closing would lose work.
pub fn may_close(shared: &Shared) -> bool {
    let save_res = save_non_blocking(shared);
    let lab = lock(shared);
    let (en, ar) = match save_res {
        Err(error) => (
            format!("The project could not be saved:\n{error}"),
            format!("تعذر حفظ المشروع:\n{error}"),
        ),
        Ok(()) if lab.running.is_some() => (
            "A translation is still running. Lines not finished yet will not be translated.".into(),
            "الترجمة ما زالت تعمل. السطور التي لم تنته بعد لن تُترجم.".into(),
        ),
        Ok(()) if lab.discovering.is_some() => (
            "The app is still getting to know the game; its result will be lost.".into(),
            "البرنامج ما زال يتعرّف على اللعبة، وستضيع نتيجة البحث.".into(),
        ),
        Ok(()) if lab.file_mode() && lab.dirty => (
            "The translated file has not been saved. Your work will be here next time.".into(),
            "لم تحفظ الملف المترجم بعد. سيبقى عملك محفوظاً داخل البرنامج للمرة القادمة.".into(),
        ),
        Ok(()) => return true,
    };
    let (text, question) = if lab.prefs.english() {
        (en, "Close anyway?")
    } else {
        (ar, "هل تريد الإغلاق رغم ذلك؟")
    };
    drop(lab);
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Game Translation Lab")
        .set_description(format!("{text}\n\n{question}"))
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    spawn_blocking(work).await.map_err(|e| e.to_string())?
}

/// Marks the app busy while `run` works on what `start` took from the state.
async fn work<A: Send + 'static, B: Send + 'static>(
    shared: &Shared,
    start: impl FnOnce(&mut Lab) -> Result<A, String>,
    run: impl FnOnce(A) -> Result<B, String> + Send + 'static,
) -> Result<B, String> {
    let input = {
        let mut lab = lock(shared);
        lab.idle()?;
        let input = start(&mut lab)?;
        lab.busy = true;
        input
    };
    let result = off_thread(move || run(input)).await;
    lock(shared).busy = false;
    result
}

fn dialog(window: &WebviewWindow) -> rfd::FileDialog {
    rfd::FileDialog::new().set_parent(window)
}

fn read_text(path: &Path) -> Result<String, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_IMPORT_BYTES {
        return Err("the file is too large".into());
    }
    fs::read_to_string(path).map_err(|e| e.to_string())
}

// ---------- Core State & Project Commands ----------

#[tauri::command]
fn state(lab: State<Shared>) -> Value {
    lock(&lab).view()
}

#[tauri::command]
fn status(lab: State<Shared>) -> Value {
    lock(&lab).status()
}

#[tauri::command]
async fn list_games(lab: State<'_, Shared>) -> Result<Vec<Value>, String> {
    let games = off_thread(|| Ok(installed_games())).await?;
    let list = games
        .iter()
        .map(|g| json!({"title": g.title, "store": g.store, "path": g.path}))
        .collect();
    lock(&lab).games = games;
    Ok(list)
}

#[tauri::command]
async fn choose_folder(window: WebviewWindow) -> Result<Option<PathBuf>, String> {
    off_thread(move || Ok(dialog(&window).pick_folder())).await
}

#[tauri::command]
async fn pick_folder(window: WebviewWindow, title: Option<String>) -> Result<Option<String>, String> {
    off_thread(move || {
        let mut d = dialog(&window);
        if let Some(t) = title.filter(|s| !s.trim().is_empty()) {
            d = d.set_title(&t);
        }
        Ok(d.pick_folder().map(|p| p.to_string_lossy().into_owned()))
    })
    .await
}

#[tauri::command]
async fn pick_file(
    window: WebviewWindow,
    title: Option<String>,
    extensions: Option<Vec<String>>,
) -> Result<Option<String>, String> {
    off_thread(move || {
        let mut d = dialog(&window);
        if let Some(t) = title.filter(|s| !s.trim().is_empty()) {
            d = d.set_title(&t);
        }
        if let Some(exts) = extensions.filter(|v| !v.is_empty()) {
            let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            d = d.add_filter("Files", &refs);
        }
        Ok(d.pick_file().map(|p| p.to_string_lossy().into_owned()))
    })
    .await
}

#[tauri::command]
async fn open_game(lab: State<'_, Shared>, path: PathBuf) -> Result<Value, String> {
    let folder = path.clone();
    save_non_blocking(&lab)?;
    let (result, games) = work(
        &lab,
        |lab| Ok(lab.games.is_empty()),
        move |unlisted| Ok((scan(&folder), unlisted.then(installed_games))),
    )
    .await?;
    let mut lab = lock(&lab);
    if let Some(games) = games {
        lab.games = games;
    }
    if let Err(error) = &result {
        let title = title_of(&lab.games, &resolve_game_root(&path));
        if !matches!(project::load(&title), Ok(Some(_))) {
            return Err(error.clone());
        }
    }
    lab.idle()?;
    lab.begin_open(&path)?;
    lab.finish_open(&path, result)?;
    Ok(lab.view())
}

#[tauri::command]
async fn extract_text(lab: State<'_, Shared>, language: String) -> Result<Value, String> {
    let code = language.clone();
    let (entries, skipped) = work(
        &lab,
        |lab| {
            Ok((
                lab.scan.clone().ok_or("choose a game first")?,
                lab.entries.clone(),
                lab.knowledge.clone(),
            ))
        },
        move |(scan, previous, knowledge)| {
            refuse_installed(&scan.root)?;
            project::extract_entries(&scan, &code, &previous, &knowledge)
        },
    )
    .await?;
    {
        let mut lab = lock(&lab);
        if project::drops_work(&lab.entries, &entries) {
            lab.save_project()?;
            project::keep_project_copy(&lab.project_title)?;
        }
        lab.settings.source_lang = language;
        lab.entries = entries;
        lab.attribute();
        lab.skipped = skipped;
        lab.mark_dirty();
    }
    save_non_blocking(&lab)?;
    Ok(lock(&lab).view())
}

/// Lines that passed and lines that need review, or nothing when cancelled.
#[tauri::command]
async fn import_translations(
    window: WebviewWindow,
    lab: State<'_, Shared>,
    overwrite: bool,
) -> Result<Option<(usize, usize)>, String> {
    let files = work(
        &lab,
        |_| Ok(()),
        move |()| {
            let Some(paths) = dialog(&window).add_filter("JSON", &["json"]).pick_files() else {
                return Ok(None);
            };
            let name =
                |path: &Path| path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            paths
                .iter()
                .map(|path| Ok((name(path), read_text(path)?)))
                .collect::<Result<Vec<_>, String>>()
                .map(Some)
        },
    )
    .await?;
    let Some(files) = files else { return Ok(None) };
    let counts = {
        let mut lab = lock(&lab);
        lab.idle()?;
        let counts = project::import_translations(&files, &mut lab.entries, overwrite)?;
        lab.mark_dirty();
        counts
    };
    save_non_blocking(&lab)?;
    Ok(Some(counts))
}

// ---------- Rows & Lightweight Editing ----------

#[tauri::command]
fn rows(
    lab: State<Shared>,
    filter: RowFilter,
    search: String,
    speaker: Option<String>,
    page: usize,
    after: Option<usize>,
) -> Value {
    lock(&lab).page(filter, &search, speaker.as_deref(), page, after)
}

#[tauri::command]
fn rows_at(lab: State<Shared>, indices: Vec<usize>) -> Vec<Value> {
    let lab = lock(&lab);
    let sorter = Classifier::new(&lab.knowledge);
    indices
        .into_iter()
        .filter(|&i| i < lab.entries.len())
        .map(|i| lab.row_with_classifier(i, &sorter))
        .collect()
}

/// Fast lightweight row edit: returns `{ index, row, status, issues, counts }`
/// without serializing the full log/workers/agents status payload.
#[tauri::command]
fn edit_row(lab: State<Shared>, index: usize, edit: Edit) -> Result<Value, String> {
    let mut lab = lock(&lab);
    let issues = lab.edit(index, edit)?;
    let entry_status = lab.entries.get(index).map(|e| e.status);
    Ok(json!({
        "index": index,
        "row": lab.row(index),
        "status": entry_status,
        "issues": issues,
        "counts": lab.counts_json(),
    }))
}

#[tauri::command]
fn select_type(lab: State<Shared>, id: String, selected: bool) -> Result<Value, String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    let sorter = Classifier::new(&lab.knowledge);
    for entry in &mut lab.entries {
        if sorter.category(&entry.file, &entry.key, &entry.source) == id {
            entry.selected = selected;
        }
    }
    lab.mark_dirty();
    Ok(lab.view())
}

#[tauri::command]
fn select_rows(
    lab: State<Shared>,
    filter: RowFilter,
    search: String,
    speaker: Option<String>,
    selected: bool,
) -> Result<(), String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    for index in lab.matching(filter, &search, speaker.as_deref()) {
        lab.entries[index].selected = selected;
    }
    lab.mark_dirty();
    Ok(())
}

// ---------- Option A: Turbo Native Translation Pipeline ----------

async fn ensure_models_loaded(
    translator: (Client, String),
    fixer: Option<(Client, String)>,
) -> Result<Option<String>, String> {
    off_thread(move || {
        translator.0.ensure_loaded(&translator.1)?;
        let unusable = fixer
            .filter(|(c, m)| !(c.base_url == translator.0.base_url && m == &translator.1))
            .and_then(|(c, m)| c.ensure_loaded(&m).err());
        Ok(unusable.map(|error| {
            format!("translating without the fixer: the fixer model cannot be used: {error}")
        }))
    })
    .await
}

#[tauri::command]
async fn start_translation(
    lab: State<'_, Shared>,
    review: bool,
    only: Option<usize>,
    speaker: Option<String>,
) -> Result<(), String> {
    let shared = lab.inner().clone();
    let (translator_pair, fixer_pair) = {
        let mut lab = lock(&shared);
        lab.idle()?;
        let t = lab.resolve_translator()?;
        let f = lab.resolve_fixer()?;
        (t, f)
    };
    let without_fixer = ensure_models_loaded(translator_pair.clone(), fixer_pair.clone()).await?;
    let mut lab = lock(&shared);
    lab.idle()?;
    lab.load_accents();
    let todo = match only {
        Some(index) if index < lab.entries.len() => HashSet::from([index]),
        Some(_) => return Err("this line no longer exists".into()),
        None => lab.todo(review),
    };
    let todo: HashSet<usize> = match speaker {
        Some(speaker) => todo.into_iter().filter(|&i| lab.says(&lab.entries[i], &speaker)).collect(),
        None => todo,
    };
    if todo.is_empty() {
        return Err("no selected line is waiting for translation".into());
    }
    let control = Arc::new(Control::default());
    tune(&control, &lab.prefs);
    lab.log.clear();
    lab.log.extend(without_fixer.clone());
    lab.report = None;
    lab.workers.clear();
    lab.run_total = todo.len();
    lab.queued = todo.clone();
    lab.running = Some(control.clone());

    let (t_client, t_model_name) = translator_pair;
    let active_fixer = fixer_pair.filter(|_| without_fixer.is_none());
    let run_clients = RunClients {
        translator: Some(t_client.clone()),
        fixer: active_fixer.as_ref().map(|(c, _)| c.clone()),
        director: None,
    };
    let job = Job {
        model: Model::from_client(t_client, t_model_name),
        fixer: active_fixer.map(|(c, m)| Model::from_client(c, m)),
        game: lab.settings.title.clone(),
        lines: lab.lines_for(only),
        todo,
        knowledge: lab.knowledge.clone(),
        accents: lab.accents.clone(),
        assignments: lab.accent_assignments.clone(),
        workers: lab.prefs.workers,
    };
    let worker = shared.clone();
    std::thread::spawn(move || {
        let shared = worker;
        let emit = |event| {
            let mut lab = lock(&shared);
            match event {
                Event::Log(line) => lab.log.push(line),
                Event::Worker(worker) => put_worker(&mut lab.workers, worker),
                Event::Line(update) => {
                    if !lab.queued.remove(&update.id) {
                        return;
                    }
                    lab.mark_dirty();
                    let Some(entry) = lab.entries.get_mut(update.id) else { return };
                    if update.status == Status::Failed
                        && (entry.redo || !entry.answer.trim().is_empty())
                    {
                        return;
                    }
                    entry.redo = false;
                    entry.answer.clear();
                    entry.status = match update.status {
                        Status::Passed => EntryStatus::Passed,
                        Status::NeedsReview => EntryStatus::NeedsReview,
                        Status::Failed => EntryStatus::Failed,
                    };
                    if !update.translation.is_empty() || update.status != Status::Failed {
                        entry.translation = update.translation;
                    }
                    entry.note = update.note;
                    entry.attempts = update.attempts.min(u8::MAX.into()) as u8;
                    if entry.character.is_empty() {
                        entry.inferred = !update.character.is_empty();
                        entry.character = update.character;
                    }
                }
            }
        };
        let report = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            game_translation_agent::translate_with_clients(&job, &run_clients, &control, &emit)
        }));
        {
            let mut lab = lock(&shared);
            let report = report.unwrap_or_else(|_| {
                lab.log
                    .push("the translation stopped because of an internal error".into());
                Default::default()
            });
            let left = if control.stop.load(Ordering::Relaxed) { lab.queued.len() } else { 0 };
            lab.running = None;
            lab.run_total = 0;
            lab.queued.clear();
            lab.report = serde_json::to_value(&report).ok();
            let english = lab.prefs.english();
            if let Some(shown) = &mut lab.report {
                shown["issues"] = report
                    .issues
                    .iter()
                    .map(|(code, n)| (explain(code, english), Value::from(*n)))
                    .collect();
                shown["left"] = left.into();
            }
        }
        let _ = save_non_blocking(&shared);
    });
    Ok(())
}

#[tauri::command]
fn pause_translation(lab: State<Shared>, paused: bool) {
    if let Some(control) = &lock(&lab).running {
        control.pause.store(paused, Ordering::Relaxed);
    }
}

#[tauri::command]
fn stop_translation(lab: State<Shared>) {
    if let Some(control) = &lock(&lab).running {
        control.stop.store(true, Ordering::Relaxed);
        control.pause.store(false, Ordering::Relaxed);
    }
}

#[tauri::command]
fn speaker_work(lab: State<Shared>, name: String) -> (usize, usize) {
    lock(&lab).speaker_work(&name)
}

#[tauri::command]
fn retranslate_speaker(lab: State<Shared>, name: String) -> Result<usize, String> {
    let count = {
        let mut lab = lock(&lab);
        lab.idle()?;
        lab.mark_redo(&name);
        lab.todo(false)
            .into_iter()
            .filter(|&i| lab.says(&lab.entries[i], &name))
            .count()
    };
    save_non_blocking(&lab)?;
    Ok(count)
}

#[tauri::command]
async fn check_translations(lab: State<'_, Shared>) -> Result<(usize, usize), String> {
    let found = work(
        &lab,
        |lab| Ok(lab.agent_lines()),
        |lines| Ok(game_translation_agent::defects(&lines)),
    )
    .await?;
    Ok(lock(&lab).flag_damaged(found))
}

// ---------- Option B: External AI Agent Pack Bridge ----------

const MAX_IMPORT_FLAGGED_LINES: usize = 50;

fn file_modified_epoch_secs(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

fn strip_windows_verbatim(path: &Path) -> String {
    let raw = path.to_string_lossy();
    raw.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or_else(|| raw.into_owned())
}

fn open_path_in_explorer(raw_path: &str) -> Result<(), String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("path is empty".into());
    }
    let path = PathBuf::from(trimmed);
    if !path.exists() {
        return Err(format!("path does not exist: {trimmed}"));
    }
    let target = path.canonicalize().unwrap_or(path.clone());
    let display = strip_windows_verbatim(&target);
    let mut cmd = std::process::Command::new("explorer");
    if path.is_file() {
        cmd.arg(format!("/select,{display}"));
    } else {
        cmd.arg(display);
    }
    cmd.spawn().map(drop).map_err(|e| e.to_string())
}

fn scan_agent_pack_dir(default_dir: &Path, pack_dir: &Path) -> AgentPackStatus {
    let manifest_path = pack_dir.join("manifest.json");
    let instructions_path = pack_dir.join("INSTRUCTIONS.md");
    let validator_path = pack_dir.join("validate_pack.py");
    let casting_path = pack_dir.join("casting.json");
    let characters_path = pack_dir.join("characters.json");
    let glossary_path = pack_dir.join("glossary.json");
    let prompt_path = pack_dir.join("AGENT_PROMPT.txt");

    let has_manifest = manifest_path.is_file();
    let has_instructions = instructions_path.is_file();
    let has_validator = validator_path.is_file();
    let has_casting = casting_path.is_file();
    let has_characters = characters_path.is_file();
    let has_glossary = glossary_path.is_file();

    let mut modified_epoch_secs = file_modified_epoch_secs(&manifest_path);
    let mut bump_mtime = |p: &Path| {
        if let Some(secs) = file_modified_epoch_secs(p) {
            modified_epoch_secs = Some(modified_epoch_secs.map_or(secs, |cur| cur.max(secs)));
        }
    };

    let mut game = None;
    let mut player_character = None;
    let mut player_gender = None;
    let mut player_dialect = None;
    let mut needs_casting = false;
    let mut dialects = Vec::new();
    let mut available_dialects = Vec::new();

    if has_manifest {
        if let Ok(raw) = fs::read_to_string(&manifest_path) {
            let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                game = val.get("game").and_then(Value::as_str).map(str::to_owned);
                player_character = val
                    .get("player_character")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                player_gender = val
                    .get("player_gender")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                player_dialect = val
                    .get("player_dialect")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                needs_casting = val
                    .get("needs_casting")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if let Some(arr) = val.get("dialects").and_then(Value::as_array) {
                    dialects = arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
                if let Some(arr) = val.get("available_dialects").and_then(Value::as_array) {
                    available_dialects = arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
            }
        }
    }

    let shards_dir = pack_dir.join("shards");
    let search_dir = if shards_dir.is_dir() {
        shards_dir
    } else {
        pack_dir.to_path_buf()
    };
    let mut shard_count = 0usize;
    let mut total_lines = 0usize;
    let mut translated_lines = 0usize;
    if let Ok(entries) = fs::read_dir(&search_dir) {
        let mut tsv_paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
            })
            .collect();
        tsv_paths.sort();
        shard_count = tsv_paths.len();
        for p in tsv_paths {
            bump_mtime(&p);
            if let Ok(raw) = fs::read_to_string(&p) {
                let text = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
                for (idx, line) in text.lines().enumerate() {
                    let row = line.trim_end_matches('\r');
                    if row.trim().is_empty() {
                        continue;
                    }
                    if idx == 0 && row.starts_with("id\t") {
                        continue;
                    }
                    total_lines += 1;
                    let cols: Vec<&str> = row.split('\t').collect();
                    if cols.len() >= 7 && !cols[6..].join("\t").trim().is_empty() {
                        translated_lines += 1;
                    }
                }
            }
        }
    }

    let mut total_export_files = 0usize;
    for flag in [
        has_manifest,
        has_instructions,
        has_validator,
        has_casting,
        has_characters,
        has_glossary,
        prompt_path.is_file(),
    ] {
        if flag {
            total_export_files += 1;
        }
    }
    total_export_files += shard_count;
    if let Ok(dialects_rd) = fs::read_dir(pack_dir.join("dialects")) {
        total_export_files += dialects_rd
            .filter_map(Result::ok)
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case("json"))
            })
            .count();
    }

    let agent_prompt = prompt_path
        .is_file()
        .then(|| fs::read_to_string(&prompt_path).ok())
        .flatten()
        .map(|s| s.strip_prefix('\u{feff}').unwrap_or(&s).to_owned());

    let exists = pack_dir.is_dir() && (has_manifest || shard_count > 0);
    AgentPackStatus {
        default_dir: default_dir.to_string_lossy().into_owned(),
        pack_dir: pack_dir.to_string_lossy().into_owned(),
        exists,
        shard_count,
        translated_lines,
        total_lines,
        total_export_files,
        needs_casting,
        game,
        player_character,
        player_gender,
        player_dialect,
        dialects,
        available_dialects,
        has_manifest,
        has_instructions,
        has_validator,
        has_casting,
        has_characters,
        has_glossary,
        agent_prompt,
        modified_epoch_secs,
    }
}

#[tauri::command]
async fn agent_pack_status(
    lab: State<'_, Shared>,
    out_dir: Option<String>,
) -> Result<AgentPackStatus, String> {
    let (default_dir, target_dir) = {
        let lab = lock(&lab);
        let default_dir = lab.default_agent_pack_dir();
        let target_dir = out_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| default_dir.clone());
        (default_dir, target_dir)
    };
    off_thread(move || Ok(scan_agent_pack_dir(&default_dir, &target_dir))).await
}

#[tauri::command]
fn open_folder(path: String) -> Result<(), String> {
    open_path_in_explorer(&path)
}

#[tauri::command]
async fn export_agent_pack(
    lab: State<'_, Shared>,
    out_dir: Option<String>,
    shard_lines: Option<usize>,
    scope: Option<String>,
    include_all_dialects: Option<bool>,
) -> Result<AgentPackExportSummary, String> {
    let normalized_scope = match scope.as_deref().unwrap_or("untranslated") {
        "review" => "review".to_owned(),
        "all" => "all".to_owned(),
        _ => "untranslated".to_owned(),
    };
    let (job, target_dir, opts, used_default_dir) = {
        let mut lab = lock(&lab);
        lab.idle()?;
        lab.load_accents();
        let todo = match normalized_scope.as_str() {
            "review" => lab.todo(true),
            "all" => lab
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.selected)
                .map(|(i, _)| i)
                .collect(),
            _ => lab.todo(false),
        };
        if todo.is_empty() {
            return Err("no selected lines match the chosen export scope".into());
        }
        let custom_dir = out_dir
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let used_default_dir = custom_dir.is_none();
        let dir = custom_dir
            .map(PathBuf::from)
            .unwrap_or_else(|| lab.default_agent_pack_dir());
        lab.check_output_dir(&dir)?;
        let opts = AgentPackOptions {
            shard_lines: shard_lines.unwrap_or(200),
            include_all_dialects: include_all_dialects.unwrap_or(true),
        };
        (lab.offline_job(todo), dir, opts, used_default_dir)
    };
    let scope_for_res = normalized_scope;
    off_thread(move || {
        let sorter = Classifier::new(&job.knowledge);
        let mut cat_counts: BTreeMap<&str, usize> = BTreeMap::new();
        for line in &job.lines {
            if job.todo.contains(&line.id) {
                *cat_counts
                    .entry(sorter.category(&line.file, &line.key, &line.source))
                    .or_default() += 1;
            }
        }
        let categories: Vec<AgentPackCategoryCount> = CATEGORIES
            .iter()
            .filter_map(|(id, _)| {
                cat_counts.get(id).map(|&count| AgentPackCategoryCount {
                    id: (*id).to_owned(),
                    count,
                })
            })
            .collect();

        let exported = agent_pack::export_agent_pack_with_options(&job, &target_dir, &opts)?;
        let out_path = PathBuf::from(&exported.out_dir);
        let has_validator = exported.files.iter().any(|f| f == "validate_pack.py");
        let has_instructions = exported.files.iter().any(|f| f == "INSTRUCTIONS.md");
        let available_dialects: Vec<String> = exported
            .files
            .iter()
            .filter_map(|f| f.strip_prefix("dialects/")?.strip_suffix(".json"))
            .map(str::to_owned)
            .collect();
        let file_count = exported.files.len();
        Ok(AgentPackExportSummary {
            out_dir: exported.out_dir,
            shard_count: exported.shard_count,
            total_lines: exported.total_lines,
            file_count,
            dialects: exported.dialects,
            available_dialects,
            categories,
            files: exported.files,
            agent_prompt: exported.agent_prompt,
            needs_casting: exported.needs_casting,
            has_validator,
            has_instructions,
            instructions_path: out_path
                .join("INSTRUCTIONS.md")
                .to_string_lossy()
                .into_owned(),
            validator_path: out_path
                .join("validate_pack.py")
                .to_string_lossy()
                .into_owned(),
            used_default_dir,
            scope: scope_for_res,
        })
    })
    .await
}

#[tauri::command]
async fn import_agent_pack(
    lab: State<'_, Shared>,
    pack_path: String,
) -> Result<AgentPackImportSummary, String> {
    let trimmed = pack_path.trim().to_owned();
    if trimmed.is_empty() {
        return Err("choose an agent pack folder or TSV file".into());
    }
    let path = PathBuf::from(&trimmed);
    let job = {
        let mut lab = lock(&lab);
        lab.idle()?;
        lab.load_accents();
        let all_ids: HashSet<usize> = (0..lab.entries.len()).collect();
        lab.offline_job(all_ids)
    };
    let imported = off_thread(move || agent_pack::import_agent_pack(&job, &path)).await?;
    let status = {
        let mut lab = lock(&lab);
        lab.idle()?;
        lab.apply_agent_pack_metadata(
            &imported.characters,
            imported.glossary.as_deref(),
            imported.casting.as_ref(),
        );
        if imported.characters_updated > 0 {
            lab.attribute();
        }
        lab.apply_imported_lines(&imported.entries);
        lab.status()
    };
    save_non_blocking(&lab)?;
    let mut issue_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut flagged_lines = Vec::new();
    let mut flagged_total = 0usize;
    for row in &imported.entries {
        if !row.passed {
            flagged_total += 1;
            for code in &row.issues {
                *issue_counts.entry(code.clone()).or_default() += 1;
            }
            if flagged_lines.len() < MAX_IMPORT_FLAGGED_LINES {
                flagged_lines.push(AgentPackIssueLine {
                    entry_index: row.entry_index,
                    key: row.key.clone(),
                    issues: row.issues.clone(),
                    translation: row.translation.clone(),
                });
            }
        }
    }
    Ok(AgentPackImportSummary {
        pack_path: trimmed,
        imported: imported.imported,
        passed: imported.passed,
        needs_review: imported.needs_review,
        skipped: imported.skipped,
        warnings: imported.warnings,
        characters_updated: imported.characters_updated,
        glossary_updated: imported.glossary_updated,
        casting_updated: imported.casting_updated,
        issue_counts,
        flagged_lines,
        flagged_total,
        status,
    })
}

// ---------- Option C: Native Async Cloud Batch API ----------

#[tauri::command]
async fn submit_cloud_batch(
    lab: State<'_, Shared>,
    batch_lines: Option<usize>,
) -> Result<CloudBatchView, String> {
    let (client, provider_id, model, job, lines_per_req) = {
        let mut lab = lock(&lab);
        lab.idle()?;
        lab.load_accents();
        let todo = lab.todo(false);
        if todo.is_empty() {
            return Err("no untranslated selected lines are waiting for cloud batch".into());
        }
        let target = lab.prefs.roles.translator.clone();
        if target.model.trim().is_empty() {
            return Err("choose a translation model first".into());
        }
        let client = lab.build_client(&target.provider_id)?;
        let lines = batch_lines.unwrap_or(100);
        (client, target.provider_id, target.model, lab.offline_job(todo), lines)
    };
    let state = off_thread(move || {
        cloud_batch::submit_cloud_batch(&client, &provider_id, &model, &job, lines_per_req)
    })
    .await?;
    let view = CloudBatchView::from(&state);
    {
        let mut lab = lock(&lab);
        lab.cloud_batch = Some(state);
        lab.mark_dirty();
    }
    save_non_blocking(&lab)?;
    Ok(view)
}

#[tauri::command]
async fn poll_cloud_batch(lab: State<'_, Shared>) -> Result<CloudBatchView, String> {
    let (client, current_state) = {
        let mut lab = lock(&lab);
        let state = lab
            .cloud_batch
            .clone()
            .ok_or("no active cloud batch job for this project")?;
        let client = lab.build_client(&state.provider_id)?;
        (client, state)
    };
    let updated = off_thread(move || cloud_batch::poll_cloud_batch(&client, &current_state)).await?;
    let view = CloudBatchView::from(&updated);
    {
        let mut lab = lock(&lab);
        lab.cloud_batch = Some(updated);
        lab.mark_dirty();
    }
    save_non_blocking(&lab)?;
    Ok(view)
}

#[tauri::command]
async fn collect_cloud_batch(lab: State<'_, Shared>) -> Result<CloudBatchCollectSummary, String> {
    let (client, current_state, job) = {
        let mut lab = lock(&lab);
        lab.idle()?;
        lab.load_accents();
        let state = lab
            .cloud_batch
            .clone()
            .ok_or("no cloud batch job to collect")?;
        let client = lab.build_client(&state.provider_id)?;
        let all_ids: HashSet<usize> = (0..lab.entries.len()).collect();
        (client, state, lab.offline_job(all_ids))
    };
    let collected =
        off_thread(move || cloud_batch::collect_cloud_batch(&client, &current_state, &job)).await?;
    {
        let mut lab = lock(&lab);
        lab.idle()?;
        lab.apply_imported_lines(&collected.entries);
        // Clear active batch handle once results are collected.
        lab.cloud_batch = None;
        lab.mark_dirty();
    }
    save_non_blocking(&lab)?;
    Ok(CloudBatchCollectSummary {
        imported: collected.imported,
        passed: collected.passed,
        needs_review: collected.needs_review,
        failed_batches: collected.failed_batches,
        errors: collected.errors,
    })
}

#[tauri::command]
async fn cancel_cloud_batch(lab: State<'_, Shared>) -> Result<CloudBatchView, String> {
    let (client, current_state) = {
        let mut lab = lock(&lab);
        let state = lab
            .cloud_batch
            .clone()
            .ok_or("no active cloud batch job to cancel")?;
        let client = lab.build_client(&state.provider_id)?;
        (client, state)
    };
    let updated =
        off_thread(move || cloud_batch::cancel_cloud_batch(&client, &current_state)).await?;
    let view = CloudBatchView::from(&updated);
    {
        let mut lab = lock(&lab);
        lab.cloud_batch = Some(updated);
        lab.mark_dirty();
    }
    save_non_blocking(&lab)?;
    Ok(view)
}

#[tauri::command]
fn clear_cloud_batch(lab: State<Shared>) -> Result<(), String> {
    {
        let mut lab = lock(&lab);
        lab.cloud_batch = None;
        lab.mark_dirty();
    }
    save_non_blocking(&lab)
}

// ---------- Discovery & Character Knowledge ----------

#[tauri::command]
async fn discover_game(lab: State<'_, Shared>) -> Result<Value, String> {
    let shared = lab.inner().clone();
    lock(&lab).idle()?;
    let found = work(
        &lab,
        |lab| {
            let (client, model_name) = lab.resolve_director()?;
            lab.load_accents();
            let control = Arc::new(Control::default());
            lab.discovering = Some(control.clone());
            lab.log.clear();
            lab.forget_search();
            lab.discovery_started = Some(Instant::now());
            let online = lab.prefs.online_wiki && !lab.settings.title.trim().is_empty();
            lab.wiki_missing = false;
            let workers = lab.prefs.workers;
            Ok((
                client,
                model_name,
                lab.settings.title.clone(),
                lab.agent_lines(),
                lab.knowledge.clone(),
                lab.accents.clone(),
                online,
                workers,
                control,
            ))
        },
        move |(client, model_name, title, lines, known, accents, online, workers, control)| {
            client.ensure_loaded(&model_name)?;
            let log = |line: String| {
                let mut guard = lock(&shared);
                let english = guard.prefs.english();
                if let Some(rest) = line.strip_prefix("STEP|") {
                    let mut parts = rest.splitn(5, '|');
                    let id = parts.next().unwrap_or("");
                    let status = parts.next().unwrap_or("");
                    let title_ar = parts.next().unwrap_or("");
                    let title_en = parts.next().unwrap_or("");
                    let detail_raw = parts.next().unwrap_or("");
                    let (detail_ar, detail_en) = detail_raw
                        .split_once('\t')
                        .map_or((detail_raw.to_owned(), detail_raw.to_owned()), |(ar, en)| {
                            (ar.to_owned(), en.to_owned())
                        });
                    let detail = if english { detail_en.clone() } else { detail_ar.clone() };
                    if let Some(step) = guard.agent_steps.iter_mut().find(|s| s.id == id) {
                        step.status = status.to_owned();
                        if !title_ar.is_empty() {
                            step.title_ar = title_ar.to_owned();
                        }
                        if !title_en.is_empty() {
                            step.title_en = title_en.to_owned();
                        }
                        step.detail = detail;
                        step.detail_ar = detail_ar;
                        step.detail_en = detail_en;
                    } else {
                        guard.agent_steps.push(AgentStep {
                            id: id.to_owned(),
                            title_ar: title_ar.to_owned(),
                            title_en: title_en.to_owned(),
                            status: status.to_owned(),
                            detail,
                            detail_ar,
                            detail_en,
                        });
                    }
                } else if let Some(thought) = line.strip_prefix("THINK|") {
                    guard.agent_thoughts.push(thought.to_owned());
                } else if let Some(card) = line.strip_prefix("AGENT|").and_then(parse_agent) {
                    put_agent(&mut guard.agents, card);
                } else {
                    guard.log.push(line);
                }
            };
            let found = game_translation_agent::discover_with_client(
                &client, &model_name, &title, &lines, &known, &accents, online, workers, &control,
                &log,
            )?;
            Ok((online && found.needs_wiki(), found))
        },
    )
    .await;
    let mut lab = lock(&lab);
    let stopped = lab.discovering.take().is_some_and(|c| c.stop.load(Ordering::Relaxed));
    lab.discovery_started = None;
    if found.is_err() {
        lab.end_search(if stopped { "stopped" } else { "failed" });
    }
    let (wiki_missing, knowledge) = found?;

    // Refresh non-user-confirmed group & place dialect suggestions cleanly (no stale or_insert_with).
    let valid_ids: HashSet<String> = lab.accents.iter().map(|a| a.id.clone()).collect();
    let user_groups = lab.user_accent_groups.clone();
    let user_places = lab.user_accent_places.clone();
    lab.accent_assignments
        .group_accent_ids
        .retain(|g, _| user_groups.contains(&g.to_lowercase()));
    for (group, accent_id) in &knowledge.group_accents {
        let key = group.trim().to_lowercase();
        if valid_ids.contains(accent_id) && !user_groups.contains(&key) {
            lab.accent_assignments
                .group_accent_ids
                .insert(key, accent_id.clone());
        }
    }
    lab.accent_assignments
        .place_accent_ids
        .retain(|p, _| user_places.contains(&p.to_lowercase()));
    for (place, accent_id) in &knowledge.place_accents {
        let key = place.trim().to_lowercase();
        if valid_ids.contains(accent_id) && !user_places.contains(&key) {
            lab.accent_assignments
                .place_accent_ids
                .insert(key, accent_id.clone());
        }
    }

    lab.knowledge = knowledge;
    lab.attribute();
    lab.wiki_missing = wiki_missing;

    let sorter = Classifier::new(&lab.knowledge);
    let known_places: Vec<String> = lab
        .knowledge
        .places
        .iter()
        .map(|p| p.name.trim().to_lowercase())
        .filter(|p| p.len() >= 3)
        .collect();
    let lab_ref = &mut *lab;
    for entry in lab_ref.entries.iter_mut().filter(|e| e.status == EntryStatus::Pending) {
        if matches!(sorter.category(&entry.file, &entry.key, &entry.source), "names" | "places") {
            entry.selected = false;
        } else {
            // Token/segment matching (not raw substring `contains`) so `"bay"` doesn't match `"maybe_bay"`.
            if entry.place.trim().is_empty() && !known_places.is_empty() {
                if let Some(found_place) = known_places
                    .iter()
                    .find(|needle| place_matches_location(&entry.file, &entry.key, needle))
                {
                    entry.place = found_place.clone();
                }
            }
            if entry.groups.trim().is_empty() && !lab_ref.knowledge.group_accents.is_empty() {
                let probe = Line {
                    file: entry.file.clone(),
                    key: entry.key.clone(),
                    ..Default::default()
                };
                let inferred = lab_ref.knowledge.infer_groups(&probe);
                if !inferred.is_empty() {
                    entry.groups = inferred.join(", ");
                }
            }
        }
    }
    lab.mark_dirty();
    Ok(lab.view())
}

#[tauri::command]
fn stop_discovery(lab: State<Shared>) {
    if let Some(control) = &lock(&lab).discovering {
        control.stop.store(true, Ordering::Relaxed);
    }
}

fn change_knowledge(lab: &State<Shared>, change: impl FnOnce(&mut Lab)) -> Result<Value, String> {
    let mut lab = lock(lab);
    if lab.busy {
        return Err("another operation is still running".into());
    }
    change(&mut lab);
    lab.discovery_outcome = None;
    lab.attribute();
    lab.mark_dirty();
    Ok(lab.view())
}

#[tauri::command]
fn confirm_character(lab: State<Shared>, character: Character) -> Result<Value, String> {
    if character.name.trim().is_empty() {
        return Err("a character needs a name".into());
    }
    change_knowledge(&lab, |lab| lab.confirm_edit(character))
}

#[tauri::command]
fn dismiss_character(lab: State<Shared>, name: String) -> Result<Value, String> {
    change_knowledge(&lab, |lab| {
        let names = lab.names_of(&name);
        lab.knowledge.dismiss(&name);
        for entry in &mut lab.entries {
            if names.contains(&entry.character.to_lowercase()) {
                entry.character.clear();
            }
        }
    })
}

#[tauri::command]
fn save_notes(
    lab: State<Shared>,
    notes: String,
    glossary: String,
    wiki_address: String,
) -> Result<Value, String> {
    change_knowledge(&lab, |lab| {
        lab.knowledge.notes = notes;
        lab.knowledge.glossary = glossary;
        lab.knowledge.wiki_address = wiki_address.trim().to_owned();
    })
}

#[tauri::command]
fn set_voice(
    lab: State<Shared>,
    name: String,
    accent: String,
    groups: String,
    place: Option<String>,
) -> Result<Value, String> {
    let groups = split_groups(&groups);
    let place_val = place.map(|p| p.trim().to_lowercase());
    change_knowledge(&lab, |lab| {
        match lab
            .knowledge
            .characters
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(&name))
        {
            Some(character) => {
                character.confirmed = true;
                character.accent = accent;
                if character.groups != groups {
                    character.origin.insert("groups".into(), "user".into());
                }
                character.groups = groups;
                if let Some(p) = place_val {
                    character.place = p;
                }
            }
            None => lab.confirm_edit(Character {
                name,
                accent,
                groups,
                place: place_val.unwrap_or_default(),
                source: "user".into(),
                ..Default::default()
            }),
        }
    })
}

#[tauri::command]
fn open_wiki(lab: State<Shared>) -> Result<(), String> {
    let url = lock(&lab)
        .knowledge
        .wiki
        .as_ref()
        .map(|w| w.url.clone())
        .filter(|u| u.starts_with("https://"));
    open_url(&url.ok_or("there is no wiki page to open")?)
}

fn open_url(url: &str) -> Result<(), String> {
    std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_character_wiki(lab: State<Shared>, name: String) -> Result<(), String> {
    let url = lock(&lab)
        .knowledge
        .characters
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(&name))
        .map(|c| c.wiki_url.clone());
    open_url(
        &url.filter(|u| u.starts_with("https://"))
            .ok_or("there is no wiki page for this character")?,
    )
}

const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;
const AVATAR_USER_AGENT: &str = "GameTranslationLab/1.0";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvatarPreview {
    pub avatar_url: Option<String>,
    pub data_url: Option<String>,
}

fn url_encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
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

fn matches_raster_magic(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/png" => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

fn encode_avatar_data_url(mime: &str, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_AVATAR_BYTES {
        return None;
    }
    let safe_mime = normalize_raster_mime(Some(mime))?;
    if !matches_raster_magic(safe_mime, bytes) {
        return None;
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{safe_mime};base64,{encoded}"))
}

fn fetch_avatar_bytes(client: &reqwest::blocking::Client, url: &str) -> Option<String> {
    let resp = client
        .get(url)
        .header("Accept", "image/webp,image/png,image/jpeg,image/gif,*/*;q=0.5")
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let mime = normalize_raster_mime(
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
    encode_avatar_data_url(mime, &bytes)
}

fn fetch_avatar_data_url(validated_url: &str, catalog_url: Option<&str>) -> Option<String> {
    let safe_url = sanitize_wiki_avatar_url(validated_url)?;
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
        .ok();
    if let Some(client) = direct_client
        && let Some(data_url) = fetch_avatar_bytes(&client, &safe_url)
    {
        return Some(data_url);
    }
    let base = catalog_url?.trim().trim_end_matches('/');
    if !base.starts_with("https://") {
        return None;
    }
    let proxy_url = format!("{base}/api/wiki/image?url={}", url_encode_component(&safe_url));
    let proxy_client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent(AVATAR_USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    fetch_avatar_bytes(&proxy_client, &proxy_url)
}

fn lookup_catalog_avatar(catalog_url: &str, game_title: &str, character_name: &str) -> Option<String> {
    let base = catalog_url.trim().trim_end_matches('/');
    if !base.starts_with("https://") {
        return None;
    }
    let url = format!(
        "{base}/api/wiki/avatar?game={}&character={}",
        url_encode_component(game_title),
        url_encode_component(character_name)
    );
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent(AVATAR_USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let resp = client.get(url).send().ok()?.error_for_status().ok()?;
    let body: Value = resp.json().ok()?;
    sanitize_wiki_avatar_url(body["avatar_url"].as_str()?)
}

#[tauri::command]
async fn resolve_character_avatar(
    lab: State<'_, Shared>,
    game_title: String,
    character_name: String,
    avatar_url: Option<String>,
) -> Result<AvatarPreview, String> {
    let trimmed_name = character_name.trim().to_owned();
    if trimmed_name.is_empty() {
        return Ok(AvatarPreview::default());
    }
    let (effective_game, preferred_wiki, existing_avatar, catalog_url, online_wiki) = {
        let guard = lock(&lab);
        let game = if game_title.trim().is_empty() {
            guard.settings.title.clone()
        } else {
            game_title.trim().to_owned()
        };
        let wiki_url = guard
            .knowledge
            .wiki
            .as_ref()
            .map(|w| w.url.clone())
            .filter(|u| !u.trim().is_empty())
            .or_else(|| {
                let addr = guard.knowledge.wiki_address.trim();
                (!addr.is_empty()).then(|| addr.to_owned())
            });
        let stored_avatar = guard
            .knowledge
            .characters
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(&trimmed_name))
            .and_then(|c| sanitize_wiki_avatar_url(&c.avatar_url));
        (
            game,
            wiki_url,
            stored_avatar,
            guard.prefs.catalog_url.clone(),
            guard.prefs.online_wiki,
        )
    };

    let provided_valid = avatar_url
        .as_deref()
        .and_then(sanitize_wiki_avatar_url)
        .or(existing_avatar);

    let lookup_name = trimmed_name.clone();
    let preview = off_thread(move || {
        let mut resolved_url = provided_valid.clone();
        let mut data_url = resolved_url
            .as_deref()
            .and_then(|u| fetch_avatar_data_url(u, Some(&catalog_url)));

        // If no URL was provided (or fetching the stored URL failed, e.g. Fandom 403), look up fresh portrait.
        if data_url.is_none() && (online_wiki || provided_valid.is_none()) {
            let fresh = if resolved_url.is_none() {
                resolve_character_avatar_url(
                    &effective_game,
                    &lookup_name,
                    preferred_wiki.as_deref(),
                )
                .or_else(|| lookup_catalog_avatar(&catalog_url, &effective_game, &lookup_name))
            } else {
                None
            };

            if let Some(fresh_url) = fresh {
                let fetched = fetch_avatar_data_url(&fresh_url, Some(&catalog_url));
                resolved_url = Some(fresh_url);
                data_url = fetched;
            }

            // If direct download of a Fandom/Wikia URL failed (e.g. Cloudflare 403),
            // try English Wikipedia (`thumb.wikimedia.org` / `upload.wikimedia.org`) for a downloadable portrait.
            // If Wikipedia has no page for this character, keep the resolved Fandom URL so WebView2 can load it directly.
            if data_url.is_none()
                && let Some(wiki_url) = resolve_wikipedia_avatar_url(&effective_game, &lookup_name)
                && resolved_url.as_deref() != Some(wiki_url.as_str())
                && let Some(fetched) = fetch_avatar_data_url(&wiki_url, Some(&catalog_url))
            {
                resolved_url = Some(wiki_url);
                data_url = Some(fetched);
            }
        }
        Ok(AvatarPreview {
            avatar_url: resolved_url,
            data_url,
        })
    })
    .await?;

    if let Some(ref resolved) = preview.avatar_url {
        let mut guard = lock(&lab);
        let has_open_project = !guard.project_title.is_empty() || guard.file_mode();
        if has_open_project
            && let Some(ch) = guard
                .knowledge
                .characters
                .iter_mut()
                .find(|c| c.name.eq_ignore_ascii_case(&trimmed_name))
            && ch.avatar_url != *resolved
        {
            ch.avatar_url = resolved.clone();
            guard.mark_dirty();
        }
    }

    Ok(preview)
}

// ---------- Global Dialect Library CRUD (Works With No Game Open) ----------

fn remove_user_accent(id: &str, keep: Option<&Path>) -> Result<(), String> {
    let (user, _) = Lab::scan_user_accents();
    for (path, accent) in user {
        if accent.id == id && Some(path.as_path()) != keep {
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
fn list_accents(lab: State<Shared>) -> AccentsPayload {
    let mut lab = lock(&lab);
    lab.load_accents();
    lab.accents_payload()
}

#[tauri::command]
fn reload_accents(lab: State<Shared>) -> AccentsPayload {
    let mut lab = lock(&lab);
    lab.load_accents();
    lab.accents_payload()
}

#[tauri::command]
fn validate_accent(accent: AccentProfile) -> Vec<String> {
    accent.validate_detailed()
}

#[tauri::command]
fn create_accent(lab: State<Shared>, accent: AccentProfile) -> Result<AccentsPayload, String> {
    accent.validate()?;
    let mut lab = lock(&lab);
    lab.load_accents();
    if lab.accents.iter().any(|a| a.id == accent.id) {
        return Err(format!("a dialect with id '{}' already exists", accent.id));
    }
    let path = accent_folder().join(format!("{}.json", accent.id));
    project::write_atomic(&path, &serde_json::to_vec_pretty(&accent).map_err(|e| e.to_string())?)?;
    lab.load_accents();
    Ok(lab.accents_payload())
}

#[tauri::command]
fn save_accent(lab: State<Shared>, accent: AccentProfile) -> Result<AccentsPayload, String> {
    accent.validate()?;
    let mut lab = lock(&lab);
    let path = accent_folder().join(format!("{}.json", accent.id));
    project::write_atomic(&path, &serde_json::to_vec_pretty(&accent).map_err(|e| e.to_string())?)?;
    remove_user_accent(&accent.id, Some(&path))?;
    lab.load_accents();
    Ok(lab.accents_payload())
}

#[tauri::command]
fn duplicate_accent(
    lab: State<Shared>,
    source_id: String,
    new_id: String,
    new_name: String,
) -> Result<AccentsPayload, String> {
    let mut lab = lock(&lab);
    lab.load_accents();
    let mut copy = lab
        .accents
        .iter()
        .find(|a| a.id == source_id)
        .cloned()
        .ok_or_else(|| format!("dialect '{source_id}' not found"))?;
    copy.id = new_id.trim().to_owned();
    copy.name = new_name.trim().to_owned();
    copy.validate()?;
    if lab.accents.iter().any(|a| a.id == copy.id) {
        return Err(format!("a dialect with id '{}' already exists", copy.id));
    }
    let path = accent_folder().join(format!("{}.json", copy.id));
    project::write_atomic(&path, &serde_json::to_vec_pretty(&copy).map_err(|e| e.to_string())?)?;
    lab.load_accents();
    Ok(lab.accents_payload())
}

#[tauri::command]
fn delete_accent(lab: State<Shared>, id: String) -> Result<AccentsPayload, String> {
    let mut lab = lock(&lab);
    let is_bundled = bundled_accents().iter().any(|a| a.id == id);
    let (user, _) = Lab::scan_user_accents();
    let has_user = user.iter().any(|(_, a)| a.id == id);
    if is_bundled && !has_user {
        return Err("built-in dialects cannot be deleted; edit or duplicate them instead".into());
    }
    remove_user_accent(&id, None)?;
    lab.load_accents();
    Ok(lab.accents_payload())
}

#[tauri::command]
fn reset_accent(lab: State<Shared>, id: String) -> Result<AccentsPayload, String> {
    let mut lab = lock(&lab);
    remove_user_accent(&id, None)?;
    lab.load_accents();
    Ok(lab.accents_payload())
}

// ---------- Per-Project Casting Commands (Project / FileWork Scoped Only) ----------

#[tauri::command]
fn set_project_default_accent(lab: State<Shared>, accent_id: String) -> Result<Value, String> {
    let mut lab = lock(&lab);
    if !lab.accents.iter().any(|a| a.id == accent_id) {
        return Err(format!("unknown dialect '{accent_id}'"));
    }
    lab.accent_assignments.default_accent_id = Some(accent_id);
    lab.mark_dirty();
    Ok(lab.view())
}

#[tauri::command]
fn set_dialect_priority(lab: State<Shared>, priority: Vec<String>) -> Result<Value, String> {
    let mut lab = lock(&lab);
    let cleaned: Vec<String> = priority
        .into_iter()
        .filter(|s| matches!(s.as_str(), "character" | "group" | "place"))
        .collect();
    lab.accent_assignments.priority = cleaned;
    lab.mark_dirty();
    Ok(lab.view())
}

#[tauri::command]
fn set_group_accent(
    lab: State<Shared>,
    group: String,
    accent_id: Option<String>,
) -> Result<Value, String> {
    let key = group.trim().to_lowercase();
    if key.is_empty() {
        return Err("group name is required".into());
    }
    let mut lab = lock(&lab);
    match accent_id.filter(|s| !s.trim().is_empty()) {
        Some(id) => {
            if !lab.accents.iter().any(|a| a.id == id) {
                return Err(format!("unknown dialect '{id}'"));
            }
            lab.accent_assignments.group_accent_ids.insert(key.clone(), id);
            lab.user_accent_groups.insert(key);
        }
        None => {
            lab.accent_assignments.group_accent_ids.remove(&key);
            lab.user_accent_groups.remove(&key);
        }
    }
    lab.mark_dirty();
    Ok(lab.view())
}

#[tauri::command]
fn set_place_accent(
    lab: State<Shared>,
    place: String,
    accent_id: Option<String>,
) -> Result<Value, String> {
    let key = place.trim().to_lowercase();
    if key.is_empty() {
        return Err("place name is required".into());
    }
    let mut lab = lock(&lab);
    match accent_id.filter(|s| !s.trim().is_empty()) {
        Some(id) => {
            if !lab.accents.iter().any(|a| a.id == id) {
                return Err(format!("unknown dialect '{id}'"));
            }
            lab.accent_assignments.place_accent_ids.insert(key.clone(), id);
            lab.user_accent_places.insert(key);
        }
        None => {
            lab.accent_assignments.place_accent_ids.remove(&key);
            lab.user_accent_places.remove(&key);
        }
    }
    lab.mark_dirty();
    Ok(lab.view())
}

#[tauri::command]
fn set_character_accent(
    lab: State<Shared>,
    name: String,
    accent_id: Option<String>,
) -> Result<Value, String> {
    let trimmed = name.trim().to_owned();
    if trimmed.is_empty() {
        return Err("character name is required".into());
    }
    let accent = accent_id.unwrap_or_default().trim().to_owned();
    let mut lab = lock(&lab);
    if !accent.is_empty() && !lab.accents.iter().any(|a| a.id == accent) {
        return Err(format!("unknown dialect '{accent}'"));
    }
    match lab
        .knowledge
        .characters
        .iter_mut()
        .find(|c| c.name.eq_ignore_ascii_case(&trimmed))
    {
        Some(ch) => {
            ch.confirmed = true;
            ch.accent = accent;
        }
        None => lab.confirm_edit(Character {
            name: trimmed,
            accent,
            source: "user".into(),
            ..Default::default()
        }),
    }
    lab.mark_dirty();
    Ok(lab.view())
}

// ---------- Providers, Multi-Keys, Model Roles & Tuning (Partial-Patch v2) ----------

#[tauri::command]
fn add_provider(
    lab: State<Shared>,
    name: String,
    kind: ProviderKind,
    base_url: String,
) -> Result<Value, String> {
    let name = name.trim().to_owned();
    let base_url = normalize_base_url(&base_url);
    if name.is_empty() || base_url.is_empty() {
        return Err("provider name and base URL are required".into());
    }
    let mut lab = lock(&lab);
    let id = next_unique_id(
        &slugify_id(&name, "provider"),
        lab.prefs.providers.iter().map(|p| p.id.clone()),
    );
    let is_local = game_translation_model_provider::is_local_url(&base_url);
    lab.prefs.providers.push(ProviderConfig {
        id,
        name,
        kind,
        base_url,
        keys: Vec::new(),
        rate_limit_rpm: 0,
        timeout_secs: if is_local { 600 } else { 120 },
        default_workers: if is_local { 2 } else { 6 },
        max_tokens: DEFAULT_MAX_TOKENS,
        cached_models: Vec::new(),
    });
    lab.prefs.sanitize();
    lab.save_settings()?;
    Ok(lab.view())
}

#[tauri::command]
fn save_provider(lab: State<Shared>, mut provider: ProviderConfig) -> Result<Value, String> {
    provider.id = provider.id.trim().to_owned();
    provider.name = provider.name.trim().to_owned();
    provider.base_url = normalize_base_url(&provider.base_url);
    if provider.id.is_empty() || provider.name.is_empty() || provider.base_url.is_empty() {
        return Err("provider id, name, and base URL are required".into());
    }
    let mut lab = lock(&lab);
    if let Some(existing) = lab.prefs.provider_mut(&provider.id) {
        // Preserve authoritative key metadata & cached_models if client sent empty lists unintentionally,
        // while updating editable fields safely.
        let keys = if provider.keys.is_empty() && !existing.keys.is_empty() {
            existing.keys.clone()
        } else {
            provider.keys
        };
        let cached_models = if provider.cached_models.is_empty() && !existing.cached_models.is_empty() {
            existing.cached_models.clone()
        } else {
            provider.cached_models
        };
        *existing = ProviderConfig { keys, cached_models, ..provider };
    } else {
        lab.prefs.providers.push(provider);
    }
    lab.prefs.sanitize();
    // Apply updated limits immediately to live rate limiter & timeouts.
    for p in &lab.prefs.providers {
        set_rate_limit(&p.base_url, p.rate_limit_rpm);
        set_request_timeout(&p.base_url, p.timeout_secs);
    }
    lab.save_settings()?;
    Ok(lab.view())
}

#[tauri::command]
fn delete_provider(lab: State<Shared>, provider_id: String) -> Result<Value, String> {
    let mut lab = lock(&lab);
    if lab.prefs.providers.len() <= 1 {
        return Err("at least one provider must remain configured".into());
    }
    let removed = lab
        .prefs
        .providers
        .iter()
        .position(|p| p.id == provider_id)
        .map(|idx| lab.prefs.providers.remove(idx))
        .ok_or_else(|| format!("provider '{provider_id}' not found"))?;
    for key in &removed.keys {
        let _ = delete_api_key(&provider_key_account(&removed.id, &key.id));
    }
    if lab.prefs.roles.translator.provider_id == provider_id {
        lab.prefs.roles.translator.provider_id =
            lab.prefs.providers[0].id.clone();
        lab.prefs.roles.translator.model.clear();
    }
    if lab.prefs.roles.fixer.as_ref().is_some_and(|r| r.provider_id == provider_id) {
        lab.prefs.roles.fixer = None;
    }
    if lab.prefs.roles.director.as_ref().is_some_and(|r| r.provider_id == provider_id) {
        lab.prefs.roles.director = None;
    }
    lab.prefs.sanitize();
    lab.save_settings()?;
    Ok(lab.view())
}

#[tauri::command]
fn add_provider_key(
    lab: State<Shared>,
    provider_id: String,
    label: String,
    secret: String,
) -> Result<Value, String> {
    let clean = game_translation_model_provider::clean_api_key_str(&secret)
        .ok_or("API key cannot be empty")?;
    let mut lab = lock(&lab);
    let prov = lab
        .prefs
        .provider_mut(&provider_id)
        .ok_or_else(|| format!("provider '{provider_id}' not found"))?;
    let key_id = next_unique_id("key", prov.keys.iter().map(|k| k.id.clone()));
    let account = provider_key_account(&provider_id, &key_id);
    if let Err(err) = store_api_key(&account, &clean) {
        lab.keyring_error = Some(err.clone());
        return Err(format!("could not save API key to OS keyring: {err}"));
    }
    let label = if label.trim().is_empty() {
        format!("Key {}", prov.keys.len() + 1)
    } else {
        label.trim().to_owned()
    };
    prov.keys.push(ProviderKeyMeta {
        id: key_id,
        label,
        enabled: true,
        last4: mask_key_last4(&clean),
    });
    lab.keyring_error = None;
    lab.save_settings()?;
    Ok(lab.view())
}

#[tauri::command]
fn toggle_provider_key(
    lab: State<Shared>,
    provider_id: String,
    key_id: String,
    enabled: bool,
) -> Result<Value, String> {
    let mut lab = lock(&lab);
    let prov = lab
        .prefs
        .provider_mut(&provider_id)
        .ok_or_else(|| format!("provider '{provider_id}' not found"))?;
    let key = prov
        .keys
        .iter_mut()
        .find(|k| k.id == key_id)
        .ok_or_else(|| format!("key '{key_id}' not found"))?;
    key.enabled = enabled;
    lab.save_settings()?;
    Ok(lab.view())
}

#[tauri::command]
fn delete_provider_key(
    lab: State<Shared>,
    provider_id: String,
    key_id: String,
) -> Result<Value, String> {
    let mut lab = lock(&lab);
    let prov = lab
        .prefs
        .provider_mut(&provider_id)
        .ok_or_else(|| format!("provider '{provider_id}' not found"))?;
    let before = prov.keys.len();
    prov.keys.retain(|k| k.id != key_id);
    if prov.keys.len() == before {
        return Err(format!("key '{key_id}' not found"));
    }
    let account = provider_key_account(&provider_id, &key_id);
    if let Err(err) = delete_api_key(&account) {
        lab.keyring_error = Some(err.clone());
        return Err(format!("could not delete API key from OS keyring: {err}"));
    }
    lab.keyring_error = None;
    lab.save_settings()?;
    Ok(lab.view())
}

#[tauri::command]
async fn fetch_provider_models(
    lab: State<'_, Shared>,
    provider_id: String,
) -> Result<Vec<String>, String> {
    let client = lock(&lab).build_client(&provider_id)?;
    let models = off_thread(move || {
        let raw = client.list_models()?;
        let filtered: Vec<String> = raw.into_iter().filter(|m| is_chat_model(m)).collect();
        Ok(filtered)
    })
    .await?;
    let mut lab = lock(&lab);
    if let Some(prov) = lab.prefs.provider_mut(&provider_id) {
        prov.cached_models = models.clone();
        let _ = lab.save_settings();
    }
    Ok(models)
}

#[tauri::command]
async fn test_provider_connection(
    lab: State<'_, Shared>,
    provider_id: String,
    model: Option<String>,
) -> Result<ConnectionTestResult, String> {
    let client = lock(&lab).build_client(&provider_id)?;
    off_thread(move || Ok(client.test_connection(model.as_deref()))).await
}

#[tauri::command]
fn set_model_roles(lab: State<Shared>, roles: ModelRoles) -> Result<Value, String> {
    let mut lab = lock(&lab);
    if !lab.prefs.providers.iter().any(|p| p.id == roles.translator.provider_id) {
        return Err(format!("unknown translator provider '{}'", roles.translator.provider_id));
    }
    if let Some(ref f) = roles.fixer
        && !f.provider_id.is_empty()
        && !lab.prefs.providers.iter().any(|p| p.id == f.provider_id)
    {
        return Err(format!("unknown fixer provider '{}'", f.provider_id));
    }
    if let Some(ref d) = roles.director
        && !d.provider_id.is_empty()
        && !lab.prefs.providers.iter().any(|p| p.id == d.provider_id)
    {
        return Err(format!("unknown director provider '{}'", d.provider_id));
    }
    lab.prefs.roles = roles;
    lab.prefs.sanitize();
    lab.save_settings()?;
    Ok(lab.view())
}

#[tauri::command]
fn set_tuning(lab: State<Shared>, patch: TuningPatch) -> Result<Value, String> {
    let mut lab = lock(&lab);
    if let Some(w) = patch.workers {
        lab.prefs.workers = w.clamp(1, 32);
    }
    if let Some(bl) = patch.batch_lines {
        lab.prefs.batch_lines = bl.clamp(1, 200);
    }
    if let Some(bw) = patch.batch_words {
        lab.prefs.batch_words = bw.min(8_000);
    }
    if let Some(theme) = patch.theme
        && matches!(theme.as_str(), "dark" | "light")
    {
        lab.prefs.theme = theme;
    }
    if let Some(lang) = patch.ui_lang
        && matches!(lang.as_str(), "ar" | "en")
    {
        lab.prefs.ui_lang = lang;
    }
    if let Some(online) = patch.online_wiki {
        lab.prefs.online_wiki = online;
    }
    if let Some(cat) = patch.catalog_url {
        lab.prefs.catalog_url = resolve_catalog_url(&cat);
    }
    let target_provider_id = patch
        .provider_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| lab.prefs.roles.translator.provider_id.clone());
    if let Some(prov) = lab.prefs.provider_mut(&target_provider_id) {
        if let Some(rpm) = patch.rate_limit_rpm {
            prov.rate_limit_rpm = rpm.min(10_000);
            set_rate_limit(&prov.base_url, prov.rate_limit_rpm);
        }
        if let Some(secs) = patch.timeout_secs {
            prov.timeout_secs = secs.clamp(10, 1800);
            set_request_timeout(&prov.base_url, prov.timeout_secs);
        }
    }
    lab.prefs.sanitize();
    if let Some(control) = &lab.running {
        tune(control, &lab.prefs);
    }
    lab.save_settings()?;
    Ok(lab.view())
}

// ---------- Pack Building & Catalog Upload ----------

#[tauri::command]
fn save_pack_settings(lab: State<Shared>, settings: PackSettings) -> Result<Value, String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    let source_lang = lab.settings.source_lang.clone();
    let settings = PackSettings {
        source_lang,
        shape_width: settings.shape_width.clamp(10, 200),
        ..settings
    };
    if settings != lab.settings {
        lab.settings = settings;
        lab.mark_dirty();
    }
    Ok(lab.view())
}

#[tauri::command]
async fn choose_pack_files(window: WebviewWindow, lab: State<'_, Shared>) -> Result<Value, String> {
    let picked = off_thread(move || Ok(dialog(&window).pick_files())).await?;
    let mut lab = lock(&lab);
    if let Some(files) = picked {
        lab.pack_files = files;
    }
    Ok(lab.view())
}

#[tauri::command]
async fn choose_originals(window: WebviewWindow, lab: State<'_, Shared>) -> Result<Value, String> {
    let picked = off_thread(move || Ok(dialog(&window).pick_folder())).await?;
    let mut lab = lock(&lab);
    lab.originals_dir = picked;
    Ok(lab.view())
}

async fn build_archive(shared: &Shared, from_files: bool) -> Result<Vec<u8>, String> {
    if from_files {
        let start = |lab: &mut Lab| {
            Ok((
                PathBuf::from(&lab.game_dir),
                lab.originals_dir.clone(),
                lab.pack_files.clone(),
                lab.settings.clone(),
                lab.build_pack_characters(),
            ))
        };
        return work(shared, start, |(game, originals, files, settings, characters)| {
            refuse_installed(&resolve_game_root(&game))?;
            let files = outputs_from_files(&game, originals.as_deref(), &files)?;
            project::pack(&settings, &files, None, characters)
        })
        .await;
    }
    let start = |lab: &mut Lab| {
        let scan = lab.scan.clone().ok_or("choose a game first")?;
        Ok((
            scan,
            lab.entries.clone(),
            lab.settings.clone(),
            lab.accent_assignments.default_accent_id.clone(),
            lab.build_pack_characters(),
        ))
    };
    work(shared, start, |(scan, entries, settings, dialect, characters)| {
        refuse_installed(&scan.root)?;
        project::pack(
            &settings,
            &project::build_outputs(&scan, &settings, &entries)?,
            dialect,
            characters,
        )
    })
    .await
}

#[tauri::command]
async fn game_install_status(lab: State<'_, Shared>) -> Result<GameInstallStatus, String> {
    let root = lock(&lab).active_game_root();
    let Some(root) = root else {
        return Ok(GameInstallStatus::default());
    };
    off_thread(move || Ok(inspect_game_install(&root))).await
}

#[tauri::command]
async fn install_to_game(
    lab: State<'_, Shared>,
    from_files: bool,
) -> Result<DirectInstallResult, String> {
    let start = |lab: &mut Lab| {
        let root = lab
            .active_game_root()
            .ok_or("choose a game folder first before installing")?;
        if from_files {
            if lab.pack_files.is_empty() {
                return Err("choose translated files first".into());
            }
        } else if !lab
            .entries
            .iter()
            .any(|e| e.status == EntryStatus::Passed && !e.file.is_empty())
        {
            return Err("no line has passed validation yet".into());
        }
        Ok((
            root,
            lab.scan.clone(),
            lab.originals_dir.clone(),
            lab.pack_files.clone(),
            lab.entries.clone(),
            lab.settings.clone(),
            lab.accent_assignments.default_accent_id.clone(),
            lab.build_pack_characters(),
        ))
    };

    work(
        &lab,
        start,
        move |(root, scan, originals, pack_files, entries, settings, dialect, characters)| {
            let backup_root = root.join(BACKUP_FOLDER);
            // If already installed, restore verified originals first so build_outputs
            // diffs against clean original game files rather than translated bytes.
            if !installed_status(&root, &backup_root)?.is_empty() {
                let restored = restore_originals(&root, &backup_root)?;
                if !restored.skipped.is_empty() {
                    return Err(format!(
                        "current file changed since install; restore or verify game files first: {}",
                        restored.skipped.join(", ")
                    ));
                }
            }

            let archive = if from_files {
                let files = outputs_from_files(&root, originals.as_deref(), &pack_files)?;
                project::pack(&settings, &files, None, characters)?
            } else {
                let scan = scan.ok_or("choose a game first")?;
                let outputs = project::build_outputs(&scan, &settings, &entries)?;
                project::pack(&settings, &outputs, dialect, characters)?
            };

            // Explicit hardened anti-malware & integrity verification before touching game files.
            let (manifest, _) = read_pack(&archive)?;
            let installed_files = install_pack(&archive, &root, &backup_root)?;
            let pack_sha256 = sha256_hex(&archive);
            mirror_pack_to_local_library(&settings, &archive);
            let status = inspect_game_install(&root);

            Ok(DirectInstallResult {
                game_root: root.to_string_lossy().into_owned(),
                installed_files,
                release: manifest.release,
                locale: manifest.locale,
                pack_sha256,
                status,
            })
        },
    )
    .await
}

#[tauri::command]
async fn restore_game_originals(lab: State<'_, Shared>) -> Result<DirectRestoreResult, String> {
    work(
        &lab,
        |lab| {
            lab.active_game_root()
                .ok_or_else(|| "choose a game folder first".into())
        },
        |root| {
            let backup_root = root.join(BACKUP_FOLDER);
            let done = restore_originals(&root, &backup_root)?;
            let status = inspect_game_install(&root);
            Ok(DirectRestoreResult {
                game_root: root.to_string_lossy().into_owned(),
                restored: done.restored,
                skipped: done.skipped,
                status,
            })
        },
    )
    .await
}

#[tauri::command]
async fn reset_game_install_record(
    lab: State<'_, Shared>,
) -> Result<(PathBuf, GameInstallStatus), String> {
    work(
        &lab,
        |lab| {
            lab.active_game_root()
                .ok_or_else(|| "choose a game folder first".into())
        },
        |root| {
            let aside = set_aside_backups(&root)?;
            let status = inspect_game_install(&root);
            Ok((aside, status))
        },
    )
    .await
}

#[tauri::command]
async fn save_pack(
    window: WebviewWindow,
    lab: State<'_, Shared>,
    from_files: bool,
) -> Result<Option<PathBuf>, String> {
    let archive = build_archive(&lab, from_files).await?;
    let shared = lab.inner().clone();
    off_thread(move || {
        let name = {
            let settings = &lock(&shared).settings;
            format!(
                "{}-{}-{}.zip",
                game_id_from_title(&settings.title),
                settings.locale,
                settings.release
            )
        };
        let Some(path) = dialog(&window)
            .set_file_name(name)
            .add_filter("ZIP", &["zip"])
            .save_file()
        else {
            return Ok(None);
        };
        lock(&shared).check_output(&path)?;
        fs::write(&path, archive).map_err(|e| e.to_string())?;
        Ok(Some(path))
    })
    .await
}

#[tauri::command]
async fn upload_pack(
    lab: State<'_, Shared>,
    from_files: bool,
    token: String,
) -> Result<PackSummary, String> {
    let (client, account, persist_token) = {
        let lab = lock(&lab);
        let catalog_url = lab.effective_catalog_url();
        let account = format!("catalog {catalog_url}");
        let explicit = token.trim();
        let (resolved_token, should_persist) = if !explicit.is_empty() {
            (Some(explicit.to_owned()), true)
        } else {
            match load_api_key(&account) {
                Ok(Some(tok)) if !tok.trim().is_empty() => (Some(tok), false),
                Ok(_) => (DEFAULT_PUBLISH_TOKEN.map(str::to_owned), false),
                Err(err) => {
                    if let Some(default_tok) = DEFAULT_PUBLISH_TOKEN {
                        (Some(default_tok.to_owned()), false)
                    } else {
                        return Err(err);
                    }
                }
            }
        };
        (
            CatalogClient {
                bearer_token: resolved_token,
                ..CatalogClient::new(&catalog_url)
            },
            account,
            should_persist,
        )
    };
    let archive = build_archive(&lab, from_files).await?;
    work(
        &lab,
        |_| Ok(()),
        move |()| {
            let pack = client.publish(archive)?;
            if persist_token
                && let Some(tok) = client.bearer_token.as_deref().filter(|t| !t.trim().is_empty())
            {
                store_api_key(&account, tok)?;
            }
            Ok(pack)
        },
    )
    .await
}

// ---------- Single-File Mode ----------

#[tauri::command]
async fn open_file(window: WebviewWindow, lab: State<'_, Shared>) -> Result<Option<String>, String> {
    let picked = work(
        &lab,
        |_| Ok(()),
        move |()| {
            let Some(path) = dialog(&window)
                .add_filter("Localization files", &["json", "csv", "po", "xml", "ini", "lang"])
                .pick_file()
            else {
                return Ok(None);
            };
            if !supported_text_file(&path) {
                return Err("choose a JSON, CSV, PO, XML, INI, or LANG file".into());
            }
            Ok(Some((read_text(&path)?, path)))
        },
    )
    .await?;
    let mut lab = lock(&lab);
    Ok(picked.map(|(text, path)| {
        if lab.file_mode() {
            let _ = lab.save_project();
            let _ = drop_file_work();
            lab.entries.clear();
            lab.dirty = false;
        }
        lab.source_file = Some(path);
        lab.file_text = text.clone();
        text
    }))
}

#[tauri::command]
fn file_text(lab: State<Shared>) -> String {
    lock(&lab).file_text.clone()
}

#[tauri::command]
fn analyze_file(lab: State<Shared>, text: String) -> Result<Value, String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    let (entries, names) = analyze_single_file(lab.source_file.as_deref(), &text)?;
    lab.save_project()?;
    drop_file_work()?;
    lab.skipped.clear();
    lab.project_title.clear();
    lab.settings = PackSettings::default();
    lab.scan = None;
    lab.cloud_batch = None;
    lab.file_text = text;
    lab.entries = entries;
    let character = |name| Character { name, source: "text".into(), ..Default::default() };
    lab.knowledge = Knowledge {
        characters: names.into_iter().map(character).collect(),
        ..Default::default()
    };
    lab.attribute();
    lab.wiki_missing = false;
    lab.report = None;
    lab.forget_search();
    lab.workers.clear();
    lab.accent_assignments = AccentAssignment::default();
    lab.user_accent_groups.clear();
    lab.user_accent_places.clear();
    lab.ensure_default_project_accent();
    lab.mark_dirty();
    lab.save_project()?;
    Ok(lab.view())
}

/// Merges passed lines into the immutable original `lab.file_text` template and
/// writes the copy to disk without overwriting `lab.file_text` (so reverting a
/// line to Pending restores original English text on future exports).
#[tauri::command]
async fn export_file(
    window: WebviewWindow,
    lab: State<'_, Shared>,
    text: String,
) -> Result<Option<(PathBuf, String)>, String> {
    let shared = lab.inner().clone();
    off_thread(move || {
        let (merged, name, folder) = {
            let lab = lock(&shared);
            lab.idle()?;
            let source = lab.source_file.as_ref().ok_or("import a file first")?;
            let template = if lab.file_text.is_empty() { text.as_str() } else { lab.file_text.as_str() };
            let merged = if lab.file_mode() {
                merge_single_file_translations(Some(source), template, &lab.entries)?
            } else {
                text
            };
            let name = translated_output_path(source)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            (merged, name, source.parent().unwrap_or(Path::new("")).to_path_buf())
        };
        let Some(path) = dialog(&window).set_directory(folder).set_file_name(name).save_file() else {
            return Ok(None);
        };
        {
            let mut lab = lock(&shared);
            lab.check_output(&path)?;
            let original = lab.source_file.as_ref().and_then(|p| p.canonicalize().ok());
            if original.is_some() && path.canonicalize().ok() == original {
                return Err("this is the original file; save the copy under a different name".into());
            }
            fs::write(&path, &merged).map_err(|e| e.to_string())?;
            // Keep `lab.file_text` intact (original source template); only clear dirty flag!
            if lab.file_mode() {
                lab.dirty = false;
            }
        }
        let _ = save_non_blocking(&shared);
        Ok(Some((path, merged)))
    })
    .await
}

pub fn commands() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        // Core state & projects
        state,
        status,
        list_games,
        choose_folder,
        pick_folder,
        pick_file,
        open_game,
        extract_text,
        import_translations,
        // Rows & editing
        rows,
        rows_at,
        edit_row,
        select_rows,
        select_type,
        // Option A: Turbo Native Translation
        start_translation,
        pause_translation,
        stop_translation,
        check_translations,
        retranslate_speaker,
        speaker_work,
        // Option B: External AI Agent Pack Bridge
        agent_pack_status,
        export_agent_pack,
        import_agent_pack,
        open_folder,
        // Option C: Native Async Cloud Batch API
        submit_cloud_batch,
        poll_cloud_batch,
        collect_cloud_batch,
        cancel_cloud_batch,
        clear_cloud_batch,
        // Discovery & characters
        discover_game,
        stop_discovery,
        confirm_character,
        dismiss_character,
        save_notes,
        set_voice,
        open_wiki,
        open_character_wiki,
        resolve_character_avatar,
        // Global Dialect Library CRUD
        list_accents,
        reload_accents,
        validate_accent,
        create_accent,
        save_accent,
        duplicate_accent,
        delete_accent,
        reset_accent,
        // Per-Project Casting
        set_project_default_accent,
        set_dialect_priority,
        set_group_accent,
        set_place_accent,
        set_character_accent,
        // Providers, Multi-Keys, Roles & Tuning (v2)
        add_provider,
        save_provider,
        delete_provider,
        add_provider_key,
        toggle_provider_key,
        delete_provider_key,
        fetch_provider_models,
        test_provider_connection,
        set_model_roles,
        set_tuning,
        // Pack, catalog & direct game install/restore
        save_pack_settings,
        choose_pack_files,
        choose_originals,
        save_pack,
        upload_pack,
        game_install_status,
        install_to_game,
        restore_game_originals,
        reset_game_install_record,
        // Single-file mode
        open_file,
        file_text,
        analyze_file,
        export_file,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(count: usize) -> Lab {
        let entries = (0..count).map(|i| HarnessEntry::new("f", &format!("k{i}"), "Hi {name}")).collect();
        let mut lab = Lab { entries, ..Default::default() };
        lab.load_accents();
        lab
    }

    fn indices(page: &Value) -> Vec<u64> {
        page["rows"].as_array().unwrap().iter().map(|r| r["index"].as_u64().unwrap()).collect()
    }

    static TEST_DATA_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_temp_data_dir<T>(name: &str, f: impl FnOnce(&Path) -> T) -> T {
        let _guard = TEST_DATA_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let data = std::env::temp_dir().join(format!("gtl-data-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&data);
        fs::create_dir_all(&data).unwrap();
        // SAFETY: serialized by TEST_DATA_LOCK across all tests in this module.
        unsafe { std::env::set_var("GTL_DATA_DIR", &data) };
        let out = f(&data);
        unsafe { std::env::remove_var("GTL_DATA_DIR") };
        let _ = fs::remove_dir_all(&data);
        out
    }

    #[test]
    fn an_agent_model_that_is_not_loaded_does_not_block_translating() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0; 2048]);
                let body = r#"{"data":[{"id":"small","state":"loaded","type":"llm"}]}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let client = Client::new(ProviderKind::LmStudio, &url, vec![]);
        let warning = tauri::async_runtime::block_on(ensure_models_loaded(
            (client.clone(), "small".into()),
            Some((client.clone(), "big".into())),
        ))
        .unwrap()
        .unwrap();
        assert!(warning.contains("without the fixer") && warning.contains("not loaded"), "{warning}");
        assert!(
            tauri::async_runtime::block_on(ensure_models_loaded((client, "big".into()), None)).is_err()
        );
    }

    #[test]
    fn settings_v1_migrates_to_v2_and_corrupt_settings_backs_up() {
        with_temp_data_dir("v1-migration", |_| {
            // 1. Corrupt settings.json creates settings.json.bak and records a warning.
            fs::write(settings_path(), "{broken json").unwrap();
            let mut bad = Lab::default();
            bad.load_settings();
            assert!(bad.settings_warning.is_some());
            assert!(settings_path().with_extension("json.bak").exists());

            // 2. v1 settings.json migrates smoothly to v2 with built-in providers and no global accent_assignments.
            fs::write(
                settings_path(),
                r#"{
                    "english": true,
                    "online": false,
                    "model_url": "https://integrate.api.nvidia.com/v1",
                    "model": "qwen/qwen3-235b-a22b",
                    "agent_model": "deepseek-ai/deepseek-v3.2",
                    "rate_limit": 35,
                    "workers": 6,
                    "batch_lines": 80,
                    "batch_words": 1200,
                    "timeout_secs": 90,
                    "game_dir": "C:/Games/Sample"
                }"#,
            )
            .unwrap();
            let mut migrated = Lab::default();
            migrated.load_settings();
            assert!(migrated.settings_warning.is_none());
            assert_eq!(migrated.prefs.schema_version, 2);
            assert_eq!(migrated.prefs.ui_lang, "en");
            assert!(!migrated.prefs.online_wiki);
            assert_eq!(migrated.prefs.roles.translator.provider_id, "nvidia");
            assert_eq!(migrated.prefs.roles.translator.model, "qwen/qwen3-235b-a22b");
            assert_eq!(
                migrated.prefs.roles.fixer.as_ref().map(|r| r.model.as_str()),
                Some("deepseek-ai/deepseek-v3.2")
            );
            let nvidia = migrated.prefs.provider("nvidia").unwrap();
            assert_eq!(nvidia.rate_limit_rpm, 35);
            assert_eq!(nvidia.timeout_secs, 90);
            // Verify nvidia default cached models use chat models, NOT riva-translate.
            assert!(!nvidia.cached_models.iter().any(|m| m.contains("riva-translate")));
            assert_eq!((migrated.prefs.workers, migrated.prefs.batch_lines, migrated.prefs.batch_words), (6, 80, 1200));

            // Reloading the persisted v2 settings preserves everything cleanly.
            let raw_v2 = fs::read_to_string(settings_path()).unwrap();
            assert!(!raw_v2.contains("accent_assignments"));
            let mut again = Lab::default();
            again.load_settings();
            assert_eq!(again.prefs, migrated.prefs);
            assert_eq!(again.game_dir, "C:/Games/Sample");
        });
    }

    #[test]
    fn non_blocking_autosave_writes_project_without_dropping_entries() {
        with_temp_data_dir("nonblocking-save", |_| {
            let mut l = lab(3);
            l.project_title = "Save Test Game".into();
            l.settings.title = "Save Test Game".into();
            l.entries[0].translation = "أهلا {name}".into();
            l.entries[0].status = EntryStatus::Passed;
            l.mark_dirty();
            let shared = Arc::new(Mutex::new(l));
            save_non_blocking(&shared).unwrap();
            {
                let guard = lock(&shared);
                assert!(!guard.dirty);
                assert_eq!(guard.entries.len(), 3);
                assert!(guard.save_error.is_none());
            }
            let loaded = project::load("Save Test Game").unwrap().unwrap();
            assert_eq!(loaded.entries.len(), 3);
            assert_eq!(loaded.entries[0].translation, "أهلا {name}");
        });
    }

    #[test]
    fn export_file_preserves_original_template_for_reverts() {
        let original = r#"{"a":"Hello","b":"World"}"#;
        let (mut entries, _) = analyze_single_file(Some(Path::new("ui.json")), original).unwrap();
        entries[0].translation = "أهلا".into();
        entries[0].status = EntryStatus::Passed;
        let first = merge_single_file_translations(Some(Path::new("ui.json")), original, &entries).unwrap();
        assert!(first.contains("أهلا") && first.contains("World"));
        // Reverting entry 0 back to Pending and merging against unchanged `original` restores "Hello"!
        entries[0].translation.clear();
        entries[0].status = EntryStatus::Pending;
        let reverted = merge_single_file_translations(Some(Path::new("ui.json")), original, &entries).unwrap();
        assert!(reverted.contains("Hello") && !reverted.contains("أهلا"));
    }

    #[test]
    fn speaker_roster_merges_case_variants() {
        let mut l = lab(3);
        l.knowledge.confirm(Character { name: "Mira".into(), ..Default::default() });
        l.entries[0].character = "Mira".into();
        l.entries[1].character = "mira".into();
        l.entries[2].character = "MIRA".into();
        let roster = l.speaker_roster();
        assert_eq!(roster.len(), 1);
        assert_eq!(roster.get("Mira"), Some(&3));
    }

    #[test]
    fn place_token_matching_rejects_partial_substrings() {
        assert!(place_matches_location("EN_Bay", "BAY_01", "bay"));
        assert!(place_matches_location("EN_RedHarbor", "RED_HARBOR_01", "red harbor"));
        assert!(!place_matches_location("EN_Maybe", "MAYBE_LATER", "bay"));
        assert!(!place_matches_location("EN_Playback", "PLAYBACK_01", "bay"));
    }

    #[test]
    fn global_dialect_library_crud_works_without_open_game() {
        with_temp_data_dir("dialect-crud", |_| {
            let mut l = Lab::default();
            l.load_accents();
            let initial = l.accents_payload();
            assert_eq!(initial.accents.len(), 12);
            assert!(initial.broken_files.is_empty());

            // Write a broken JSON file and confirm it is reported, not silently dropped.
            fs::create_dir_all(accent_folder()).unwrap();
            fs::write(accent_folder().join("broken.json"), "{not valid").unwrap();
            l.load_accents();
            let with_broken = l.accents_payload();
            assert_eq!(with_broken.broken_files.len(), 1);
            assert_eq!(with_broken.broken_files[0].file_name, "broken.json");

            // Create a custom dialect and delete it cleanly.
            let mut custom = bundled_accents().remove(0);
            custom.id = "custom_pirate".into();
            custom.name = "قرصان مخصص".into();
            let path = accent_folder().join("custom_pirate.json");
            project::write_atomic(&path, &serde_json::to_vec_pretty(&custom).unwrap()).unwrap();
            l.load_accents();
            let payload = l.accents_payload();
            let item = payload.accents.iter().find(|a| a.profile.id == "custom_pirate").unwrap();
            assert!(item.is_custom && !item.is_bundled && !item.is_modified);
            remove_user_accent("custom_pirate", None).unwrap();
            l.load_accents();
            assert!(!l.accents.iter().any(|a| a.id == "custom_pirate"));
        });
    }

    #[test]
    fn a_line_asked_for_again_is_not_just_rechecked() {
        let mut lab = lab(2);
        for entry in &mut lab.entries {
            entry.status = EntryStatus::NeedsReview;
            entry.note = "GENDER".into();
        }
        let lines = lab.lines_for(Some(1));
        assert_eq!((lines[0].note.as_str(), lines[1].note.as_str()), ("GENDER", ""));
    }

    #[test]
    fn moving_on_finds_the_next_line_after_edited_ones_left_the_filter() {
        let mut lab = lab(120);
        for index in 0..50 {
            lab.edit(index, Edit { translation: Some("أهلاً {name}".into()), ..Default::default() })
                .unwrap();
        }
        let next = lab.page(RowFilter::Untranslated, "", None, 0, Some(49));
        assert_eq!(
            (indices(&next)[0], next["page"].as_u64(), next["total"].as_u64()),
            (50, Some(0), Some(70))
        );
        assert_eq!(
            indices(&lab.page(RowFilter::All, "", None, 9, None))[0],
            100,
            "past the end shows the last page"
        );
        assert_eq!(indices(&lab.page(RowFilter::All, "K119", None, 0, None)), [119]);
    }

    #[test]
    fn edits_are_validated_and_lines_in_a_run_are_locked() {
        let mut lab = lab(2);
        let write = |text: &str| Edit { translation: Some(text.into()), ..Default::default() };
        lab.edit(0, write("أهلاً")).unwrap();
        assert_eq!(lab.entries[0].status, EntryStatus::NeedsReview);
        lab.edit(0, write(" ")).unwrap();
        assert_eq!((&lab.entries[0].status, lab.entries[0].note.as_str()), (&EntryStatus::Pending, ""));
        lab.queued.insert(1);
        assert!(lab.edit(1, write("أهلاً {name}")).is_err());
        assert!(lab.edit(9, write("x")).is_err());
    }

    #[test]
    fn a_new_run_leaves_drafts_waiting_for_an_answer() {
        let mut lab = lab(3);
        lab.entries[1].status = EntryStatus::NeedsReview;
        lab.entries[2].selected = false;
        assert_eq!((lab.todo(false), lab.todo(true)), (HashSet::from([0]), HashSet::from([1])));
    }

    #[test]
    fn notes_explain_codes_and_keep_questions() {
        let text = note_text("PLACEHOLDERS ENGLISH_LEFT:cute", true);
        assert!(text.contains(", ") && text.ends_with(": cute") && !text.contains("PLACEHOLDERS"), "{text}");
        assert_eq!(note_text("هل المتحدث رجل أم امرأة؟", false), "هل المتحدث رجل أم امرأة؟");
        assert_eq!(note_text("", true), "");
    }

    #[test]
    fn a_translation_only_model_never_studies_the_game() {
        let mut lab = Lab::default();
        assert!(lab.resolve_director().is_err());
        lab.prefs.roles.translator = RoleTarget {
            provider_id: "nvidia".into(),
            model: "nvidia/riva-translate-4b-instruct-v2".into(),
        };
        assert!(lab.resolve_director().is_err_and(|e| e.contains("choose a director/agent model")));
        assert!(lab.resolve_fixer().unwrap().is_none());
        lab.prefs.roles.director = Some(RoleTarget {
            provider_id: "nvidia".into(),
            model: "qwen/qwen3-235b-a22b".into(),
        });
        assert_eq!(lab.resolve_director().unwrap().1, "qwen/qwen3-235b-a22b");
        assert_eq!(lab.resolve_fixer().unwrap().unwrap().1, "qwen/qwen3-235b-a22b");
    }

    #[test]
    fn agent_reports_update_their_card_and_an_unfinished_search_ends_them() {
        let mut lab = Lab::default();
        let report = |lab: &mut Lab, line: &str| put_agent(&mut lab.agents, parse_agent(line).unwrap());
        report(&mut lab, "w1|running|قارئ\tReader|يقرأ\tReading|1|4");
        report(&mut lab, "w2|done|باحث\tResearcher|انتهى\tDone|2|2");
        report(&mut lab, "w1|running|قارئ\tReader|يقرأ\tReading|3|4");
        assert_eq!(lab.agents.len(), 2);
        assert_eq!(
            (lab.agents[0].name_en.as_str(), lab.agents[0].activity_ar.as_str(), lab.agents[0].done),
            ("Reader", "يقرأ", 3)
        );
        assert!(parse_agent("w1|running|too few").is_none());
        lab.end_search("stopped");
        assert_eq!((lab.agents[0].state.as_str(), lab.agents[1].state.as_str()), ("stopped", "done"));
        assert_eq!(lab.status()["discovery_outcome"], "stopped");
        lab.forget_search();
        assert!(lab.agents.is_empty() && lab.status()["discovery_outcome"].is_null());
    }

    #[test]
    fn status_caps_log_to_last_200_lines() {
        let mut l = lab(1);
        for i in 0..350 {
            l.log.push(format!("line {i}"));
        }
        let st = l.status();
        let log = st["log"].as_array().unwrap();
        assert_eq!(log.len(), MAX_STATUS_LOG);
        assert_eq!(st["log_total"].as_u64(), Some(350));
        assert_eq!(log[0].as_str(), Some("line 150"));
        assert_eq!(log[199].as_str(), Some("line 349"));
    }

    #[test]
    fn switching_games_preserves_each_games_group_and_place_dialects() {
        with_temp_data_dir("switch-dialects", |_| {
            let base = std::env::temp_dir().join(format!("gtl-switch-{}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            let game_a = base.join("Game Alpha");
            let game_b = base.join("Game Beta");
            fs::create_dir_all(game_a.join("texts")).unwrap();
            fs::create_dir_all(game_b.join("texts")).unwrap();
            fs::write(game_a.join("texts/en.lang"), "a=Hello\n").unwrap();
            fs::write(game_b.join("texts/en.lang"), "b=World\n").unwrap();

            let mut lab = Lab::default();
            lab.load_accents();
            lab.begin_open(&game_a).unwrap();
            lab.finish_open(&game_a, scan(&game_a)).unwrap();
            lab.accent_assignments.group_accent_ids.insert("pirates".into(), "alexandrian".into());
            lab.accent_assignments.place_accent_ids.insert("harbor".into(), "saidi".into());
            lab.mark_dirty();

            // Switch to Game B: Game A's dialects are saved and Game B starts clean.
            lab.begin_open(&game_b).unwrap();
            lab.finish_open(&game_b, scan(&game_b)).unwrap();
            assert!(lab.accent_assignments.group_accent_ids.is_empty());
            assert!(lab.accent_assignments.place_accent_ids.is_empty());

            // Switch back to Game A: Game A's dialects are restored.
            lab.begin_open(&game_a).unwrap();
            lab.finish_open(&game_a, scan(&game_a)).unwrap();
            assert_eq!(
                lab.accent_assignments.group_accent_ids.get("pirates").map(String::as_str),
                Some("alexandrian")
            );
            assert_eq!(
                lab.accent_assignments.place_accent_ids.get("harbor").map(String::as_str),
                Some("saidi")
            );

            fs::remove_dir_all(base).unwrap();
        });
    }

    #[test]
    fn row_classification_uses_discovered_knowledge() {
        let mut lab = Lab::default();
        lab.entries = vec![HarnessEntry::new("menus.json", "lbl_1", "Hornet")];
        lab.knowledge.characters.push(Character {
            name: "Hornet".into(),
            source: "fandom".into(),
            ..Default::default()
        });
        let page = lab.page(RowFilter::All, "", None, 0, None);
        assert_eq!(page["rows"][0]["type"].as_str(), Some("names"));
    }

    #[test]
    fn default_catalog_points_to_live_vercel_url() {
        if option_env!("CATALOG_URL").filter(|u| !u.is_empty()).is_none() {
            assert_eq!(DEFAULT_CATALOG, "https://game-localization-studio.vercel.app");
        }
    }

    #[test]
    fn legacy_local_catalog_url_migrates_to_default_catalog() {
        assert_eq!(resolve_catalog_url(""), DEFAULT_CATALOG);
        assert_eq!(resolve_catalog_url("   "), DEFAULT_CATALOG);
        assert_eq!(resolve_catalog_url("http://127.0.0.1:3000"), DEFAULT_CATALOG);
        assert_eq!(resolve_catalog_url("http://127.0.0.1:3000/"), DEFAULT_CATALOG);
        assert_eq!(
            resolve_catalog_url("https://custom.example.com/"),
            "https://custom.example.com"
        );

        let mut prefs = Preferences {
            catalog_url: "http://127.0.0.1:3000".into(),
            ..Preferences::default()
        };
        prefs.sanitize();
        assert_eq!(prefs.catalog_url, DEFAULT_CATALOG);

        with_temp_data_dir("migrate-catalog-url", |data| {
            let legacy_settings = json!({
                "schema_version": SETTINGS_SCHEMA_VERSION,
                "providers": default_providers(),
                "catalog_url": "http://127.0.0.1:3000",
            });
            fs::write(
                data.join("settings.json"),
                serde_json::to_vec_pretty(&legacy_settings).unwrap(),
            )
            .unwrap();

            let mut lab = Lab::default();
            lab.load_settings();
            assert_eq!(lab.prefs.catalog_url, DEFAULT_CATALOG);

            let saved: Value =
                serde_json::from_slice(&fs::read(data.join("settings.json")).unwrap()).unwrap();
            assert_eq!(saved["catalog_url"].as_str(), Some(DEFAULT_CATALOG));
        });
    }

    #[test]
    fn direct_install_and_restore_track_backups_and_restore_originals() {
        with_temp_data_dir("direct-install", |data| {
            let game = data.join("SampleGame");
            fs::create_dir_all(game.join("Localization")).unwrap();
            let target = game.join("Localization/ar.json");
            fs::write(&target, br#"{"hello":"Hello"}"#).unwrap();

            let before = inspect_game_install(&game);
            assert!(before.has_game_folder);
            assert!(!before.installed);
            assert_eq!(before.backup_files, 0);

            let settings = PackSettings {
                title: "SampleGame".into(),
                locale: "ar".into(),
                release: "1.0.0".into(),
                ..Default::default()
            };
            let translated = r#"{"hello":"مرحباً"}"#.as_bytes();
            let files = [game_translation_pack::OutputFile {
                path: "Localization/ar.json".into(),
                original: Some(br#"{"hello":"Hello"}"#.to_vec()),
                bytes: translated.to_vec(),
            }];
            let archive = project::pack(&settings, &files, None, Vec::new()).unwrap();
            assert_eq!(install_pack(&archive, &game, &game.join(BACKUP_FOLDER)).unwrap(), 1);
            assert_eq!(fs::read(&target).unwrap(), translated);

            let after = inspect_game_install(&game);
            assert!(after.installed);
            assert!(!after.broken);
            assert_eq!(after.backup_files, 1);
            assert_eq!(after.packs[0].release, "1.0.0");

            let restored = restore_originals(&game, &game.join(BACKUP_FOLDER)).unwrap();
            assert_eq!(restored.restored, 1);
            assert!(restored.skipped.is_empty());
            assert_eq!(fs::read(&target).unwrap(), br#"{"hello":"Hello"}"#);

            let final_status = inspect_game_install(&game);
            assert!(!final_status.installed);
        });
    }

    #[test]
    fn single_file_supports_nested_json_and_csv_roundtrip() {
        let nested = r#"{"ui":{"play":"Play","quit":"Quit"}}"#;
        let (mut entries, _) = analyze_single_file(Some(Path::new("ui.json")), nested).unwrap();
        assert_eq!(entries.len(), 2);
        entries[0].translation = "ابدأ".into();
        entries[0].status = EntryStatus::Passed;
        let merged = merge_single_file_translations(Some(Path::new("ui.json")), nested, &entries).unwrap();
        assert!(merged.contains("ابدأ") && merged.contains("Quit"), "got: {merged}");

        let csv_raw = "key,en\nhello,Hello\n";
        let (mut csv_entries, _) = analyze_single_file(Some(Path::new("lines.csv")), csv_raw).unwrap();
        assert_eq!(csv_entries.len(), 1);
        csv_entries[0].translation = "أهلاً".into();
        csv_entries[0].status = EntryStatus::Passed;
        let csv_out = merge_single_file_translations(Some(Path::new("lines.csv")), csv_raw, &csv_entries).unwrap();
        assert!(csv_out.contains("أهلاً"), "got: {csv_out}");
    }

    #[test]
    fn avatar_data_url_enforces_safe_raster_mime_magic_and_size() {
        let png_bytes = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
        let encoded = encode_avatar_data_url("image/png; charset=binary", &png_bytes).unwrap();
        assert!(encoded.starts_with("data:image/png;base64,"));

        let svg = b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
        assert!(encode_avatar_data_url("image/svg+xml", svg).is_none());
        assert!(encode_avatar_data_url("image/png", svg).is_none());
        assert!(encode_avatar_data_url("text/html", &png_bytes).is_none());

        let too_big = vec![0x89u8; MAX_AVATAR_BYTES + 1];
        assert!(encode_avatar_data_url("image/png", &too_big).is_none());
    }

    #[test]
    fn agent_pack_status_and_check_output_dir_work() {
        let base = std::env::temp_dir().join(format!("gtl-ap-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let game_dir = base.join("game");
        let work_dir = base.join("work");
        fs::create_dir_all(&game_dir).unwrap();
        fs::create_dir_all(&work_dir).unwrap();

        let mut l = lab(2);
        l.game_dir = game_dir.to_string_lossy().into_owned();
        // Fresh subfolder inside game dir must be rejected; outside must be allowed.
        assert!(l.check_output_dir(&game_dir.join("new_sub/agent_pack")).is_err());
        let pack_dir = work_dir.join("agent_pack");
        assert!(l.check_output_dir(&pack_dir).is_ok());

        // Missing pack reports exists = false.
        let empty = scan_agent_pack_dir(&pack_dir, &pack_dir);
        assert!(!empty.exists);
        assert_eq!(empty.total_lines, 0);

        // Export a real pack, translate 1 line, verify scan counts.
        let todo: HashSet<usize> = [0, 1].into_iter().collect();
        let job = l.offline_job(todo);
        let exported = agent_pack::export_agent_pack_with_options(
            &job,
            &pack_dir,
            &AgentPackOptions::default(),
        )
        .unwrap();
        assert!(exported.files.iter().any(|f| f == "validate_pack.py"));
        let shard = pack_dir.join(exported.files.iter().find(|f| f.ends_with(".tsv")).unwrap());
        let raw = fs::read_to_string(&shard).unwrap();
        let updated: Vec<String> = raw
            .lines()
            .enumerate()
            .map(|(i, line)| if i == 1 { format!("{line}أهلاً {{name}}") } else { line.to_owned() })
            .collect();
        fs::write(&shard, updated.join("\n") + "\n").unwrap();

        let st = scan_agent_pack_dir(&pack_dir, &pack_dir);
        assert!(st.exists);
        assert!(st.has_manifest && st.has_instructions && st.has_validator);
        assert_eq!(st.shard_count, 1);
        assert_eq!(st.total_lines, 2);
        assert_eq!(st.translated_lines, 1);
        assert!(st.agent_prompt.as_deref().is_some_and(|p| p.contains("INSTRUCTIONS.md")));
        assert!(st.modified_epoch_secs.is_some());

        let _ = fs::remove_dir_all(&base);
    }
}

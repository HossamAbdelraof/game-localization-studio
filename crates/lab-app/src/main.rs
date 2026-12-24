#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Game Translation Lab: extract a game's text, translate it, publish a pack.
mod harness;
mod project;

use eframe::egui;
use game_translation_adapters::{Engine, GameScan, InstalledGame, game_title, installed_games, outputs_from_files, scan};
use game_translation_app_ui::{MUTED, OK, WARN};
use game_translation_catalog_core::{CatalogClient, PackSummary};
use game_translation_lab_core::{
    AccentAssignment, AccentProfile, TranslationEntry, load_accent_json,
    validate_translation as validate_entry, visual_text,
};
use game_translation_model_provider::{OpenAiProvider, load_api_key, store_api_key};
use game_translation_pack::game_id_from_title;
use project::PackSettings;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

const MAX_IMPORT_BYTES: u64 = 64 * 1024 * 1024;
const ROWS_PER_PAGE: usize = 25;
const AUTOSAVE: Duration = Duration::from_secs(15);
const LOCAL_MODEL_URL: &str = "http://127.0.0.1:1234/v1";
/// Set `CATALOG_URL` when building a release that talks to a hosted catalog.
const DEFAULT_CATALOG: &str = match option_env!("CATALOG_URL") {
    Some(url) => url,
    None => "http://127.0.0.1:3000",
};

fn app_data() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("GameTranslationLab")
}

fn supported_text_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "json" | "csv" | "po"))
}

fn translated_output_path(source: &Path) -> PathBuf {
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("translation");
    let ext = source.extension().and_then(|s| s.to_str()).unwrap_or("txt");
    source.with_file_name(format!("{stem}.translated.{ext}"))
}

fn bundled_accents() -> Vec<AccentProfile> {
    [
        include_bytes!("../../../accents/egyptian_cairene.json").as_slice(),
        include_bytes!("../../../accents/alexandrian.json").as_slice(),
        include_bytes!("../../../accents/levantine.json").as_slice(),
        include_bytes!("../../../accents/modern_standard.json").as_slice(),
    ]
    .into_iter()
    .filter_map(|raw| load_accent_json(raw).ok())
    .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum EntryStatus {
    Pending,
    Passed,
    NeedsReview,
    Failed,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct HarnessEntry {
    /// Game file the line came from; empty for a single imported JSON file.
    #[serde(default)]
    file: String,
    key: String,
    source: String,
    character: String,
    groups: String,
    accent_override: String,
    translation: String,
    selected: bool,
    attempts: u8,
    status: EntryStatus,
    note: String,
}

impl HarnessEntry {
    fn new(file: &str, key: &str, source: &str) -> Self {
        Self {
            file: file.into(),
            key: key.into(),
            source: source.into(),
            character: String::new(),
            groups: String::new(),
            accent_override: String::new(),
            translation: String::new(),
            selected: true,
            attempts: 0,
            status: EntryStatus::Pending,
            note: String::new(),
        }
    }
}

fn validate_translation_row(
    key: &str,
    source: &str,
    translated_key: &str,
    translation: &str,
) -> Result<(), String> {
    let source_entry = TranslationEntry {
        key: key.to_owned(),
        source: source.to_owned(),
        target: String::new(),
    };
    let target_entry = TranslationEntry {
        key: translated_key.to_owned(),
        source: source.to_owned(),
        target: translation.to_owned(),
    };
    let issues = validate_entry(&source_entry, &target_entry);
    if issues.is_empty() {
        Ok(())
    } else {
        Err(format!("validation issues: {issues:?}"))
    }
}

fn extract_character_names(value: &serde_json::Value) -> Vec<String> {
    let mut names = BTreeSet::new();
    fn walk(value: &serde_json::Value, names: &mut BTreeSet<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    let lower = key.to_ascii_lowercase();
                    if (lower.contains("character")
                        || lower.contains("speaker")
                        || lower.ends_with("_name"))
                        && value.is_string()
                    {
                        let name = value.as_str().unwrap_or_default().trim();
                        if !name.is_empty() {
                            names.insert(name.to_owned());
                        }
                    }
                    if let Some(text) = value.as_str() {
                        for marker in ["character:", "speaker:", "name:"] {
                            if let Some((_, rest)) = text.to_ascii_lowercase().split_once(marker) {
                                let count = rest.find(['\n', ',', ';']).unwrap_or(rest.len());
                                let candidate = text[text.len() - rest.len()..]
                                    .chars()
                                    .take(count)
                                    .collect::<String>()
                                    .trim()
                                    .trim_matches(['"', '\''])
                                    .to_owned();
                                if !candidate.is_empty() {
                                    names.insert(candidate);
                                }
                            }
                        }
                    }
                    walk(value, names);
                }
            }
            serde_json::Value::Array(values) => {
                for item in values {
                    walk(item, names);
                }
            }
            _ => {}
        }
    }
    walk(value, &mut names);
    names.into_iter().collect()
}

fn analyze_json_translation_map(raw: &str) -> Result<(Vec<HarnessEntry>, Vec<String>), String> {
    let value: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let object = value
        .as_object()
        .ok_or("JSON translation input must be an object of string values")?;
    let names = extract_character_names(&value);
    let entries: Vec<HarnessEntry> = object
        .iter()
        .filter_map(|(key, value)| {
            value.as_str().map(|source| HarnessEntry {
                character: infer_entry_character(key, source, &names),
                ..HarnessEntry::new("", key, source)
            })
        })
        .collect();
    if entries.is_empty() {
        return Err("no top-level JSON string entries found".into());
    }
    Ok((entries, names))
}

fn infer_entry_character(key: &str, source: &str, names: &[String]) -> String {
    let key_lower = key.to_lowercase();
    let source_lower = source.to_lowercase();
    names
        .iter()
        .find(|name| {
            let lower = name.to_lowercase();
            key_lower.contains(&lower)
                || ["speaker:", "character:", "name:"].iter().any(|marker| {
                    source_lower.contains(&format!("{marker} {lower}"))
                        || source_lower.contains(&format!("{marker}{lower}"))
                })
        })
        .cloned()
        .unwrap_or_default()
}

fn merge_harness_translations(raw: &str, entries: &[HarnessEntry]) -> Result<String, String> {
    let mut value: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let object = value
        .as_object_mut()
        .ok_or("JSON translation input must be an object")?;
    for entry in entries
        .iter()
        .filter(|entry| entry.status == EntryStatus::Passed && !entry.translation.is_empty())
    {
        let Some(target) = object.get_mut(&entry.key) else {
            return Err(format!("translation key disappeared: {}", entry.key));
        };
        *target = serde_json::Value::String(entry.translation.clone());
    }
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}

fn decode_translation_response(response: &str, expected_key: &str) -> Result<String, String> {
    let text = response
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        if let Some(key) = value.get("key").and_then(|v| v.as_str()) {
            if key != expected_key {
                return Err(format!("key mismatch: expected {expected_key}, got {key}"));
            }
        }
        return value
            .get("translation")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .ok_or_else(|| "JSON response has no translation string".into());
    }
    if text.is_empty() {
        Err("empty model response".into())
    } else {
        Ok(text.to_owned())
    }
}

/// Results of background work, applied on the UI thread.
enum Msg {
    Games(Vec<InstalledGame>),
    Scanned(PathBuf, Result<GameScan, String>),
    Extracted(Result<Vec<HarnessEntry>, String>),
    Harness(harness::Event),
    HarnessDone,
    Models(Result<Vec<String>, String>),
    Packed(Result<Vec<u8>, String>),
    Published(Result<PackSummary, String>),
}

struct Inbox {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for Inbox {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self { tx, rx }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum AfterPack {
    SaveZip,
    Upload,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum RowFilter {
    #[default]
    All,
    Untranslated,
    Review,
    Done,
}

#[derive(Default)]
struct LabApp {
    page: usize,
    english: bool,
    inbox: Inbox,
    /// Short bilingual status and whether it reports a problem.
    status: Option<(String, bool)>,
    busy: bool,

    games: Vec<InstalledGame>,
    game_dir: String,
    scan: Option<GameScan>,
    project_title: String,
    settings: PackSettings,

    accents: Vec<AccentProfile>,
    accent_assignments: AccentAssignment,
    character: String,
    character_groups: String,
    accent_id: String,
    group_name: String,
    group_accent_id: String,

    entries: Vec<HarnessEntry>,
    log: Vec<String>,
    running: Option<Arc<AtomicBool>>,
    filter: String,
    row_filter: RowFilter,
    row_page: usize,
    character_candidates: Vec<String>,
    dirty: bool,
    last_save: Option<Instant>,

    source_file: Option<PathBuf>,
    translation_text: String,

    model_url: String,
    model: String,
    model_key: String,
    local_models: Vec<String>,

    catalog_url: String,
    catalog_token: String,
    pack_files: Vec<PathBuf>,
    originals_dir: Option<PathBuf>,
    after_pack: Option<AfterPack>,
}

impl LabApp {
    fn t(&self, en: &str, ar: &str) -> String {
        if self.english { en.to_owned() } else { visual_text(ar) }
    }

    fn say(&mut self, en: impl AsRef<str>, ar: impl AsRef<str>) {
        self.status = Some((self.t(en.as_ref(), ar.as_ref()), false));
    }

    fn fail(&mut self, en: &str, ar: &str, error: &str) {
        self.status = Some((format!("{}: {error}", self.t(en, ar)), true));
    }

    fn spawn(&self, ctx: &egui::Context, work: impl FnOnce() -> Msg + Send + 'static) {
        let (tx, ctx) = (self.inbox.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }

    fn settings_path() -> PathBuf {
        app_data().join("settings.json")
    }

    fn load_settings(&mut self) {
        let value: serde_json::Value =
            fs::read(Self::settings_path()).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let or = |text: String, default: &str| if text.is_empty() { default.to_owned() } else { text };
        self.game_dir = text("game_dir");
        self.character = text("character");
        self.accent_id = text("accent_id");
        self.character_groups = text("character_groups");
        self.group_name = text("group_name");
        self.group_accent_id = text("group_accent_id");
        self.accent_assignments = serde_json::from_value(value["accent_assignments"].clone()).unwrap_or_default();
        self.english = value["english"].as_bool().unwrap_or(false);
        self.model_url = or(text("model_url"), LOCAL_MODEL_URL);
        self.model = or(text("model"), "google/gemma-4-e4b");
        self.catalog_url = or(text("catalog_url"), DEFAULT_CATALOG);
        self.model_key = load_api_key(&self.model_account()).ok().flatten().unwrap_or_default();
        self.catalog_token = load_api_key(&self.catalog_account()).ok().flatten().unwrap_or_default();
    }

    fn save_settings(&self) {
        let _ = fs::create_dir_all(app_data());
        let value = serde_json::json!({"game_dir":self.game_dir,"character":self.character,"accent_id":self.accent_id,"character_groups":self.character_groups,"group_name":self.group_name,"group_accent_id":self.group_accent_id,"accent_assignments":self.accent_assignments,"model_url":self.model_url,"model":self.model,"english":self.english,"catalog_url":self.catalog_url});
        let _ = fs::write(Self::settings_path(), serde_json::to_vec_pretty(&value).unwrap_or_default());
    }

    /// Secrets are stored per address, so changing it never sends a key elsewhere.
    fn model_account(&self) -> String {
        format!("model {}", self.model_url.trim().trim_end_matches('/'))
    }

    fn catalog_account(&self) -> String {
        format!("catalog {}", self.catalog_url.trim().trim_end_matches('/'))
    }

    fn accent_folder() -> PathBuf {
        app_data().join("accents")
    }

    /// Built-in presets plus the user's own; a user file with the same id wins.
    fn load_accents(&mut self) {
        self.accents = bundled_accents();
        for item in fs::read_dir(Self::accent_folder()).into_iter().flatten().flatten() {
            if let Some(accent) = fs::read(item.path()).ok().and_then(|raw| load_accent_json(&raw).ok()) {
                self.accents.retain(|a| a.id != accent.id);
                self.accents.push(accent);
            }
        }
        let known = |id: &String| self.accents.iter().any(|a| &a.id == id);
        if !self.accent_assignments.default_accent_id.as_ref().is_some_and(known) {
            self.accent_assignments.default_accent_id = self.accents.first().map(|a| a.id.clone());
        }
    }

    fn accent_name(&self, id: &str) -> String {
        match self.accents.iter().find(|a| a.id == id) {
            Some(accent) if self.english && !accent.name.is_ascii() => accent.id.replace('_', " "),
            Some(accent) => visual_text(&accent.name),
            None => self.t("Choose dialect", "اختر لهجة"),
        }
    }

    fn accent_choices(&self) -> Vec<(String, String)> {
        self.accents.iter().map(|a| (a.id.clone(), self.accent_name(&a.id))).collect()
    }

    fn provider(&self) -> OpenAiProvider {
        let url = self.model_url.trim().trim_end_matches('/');
        OpenAiProvider {
            base_url: if url.is_empty() { LOCAL_MODEL_URL.into() } else { url.into() },
            api_key: Some(self.model_key.trim().to_owned()).filter(|k| !k.is_empty()),
        }
    }

    fn open_game(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.save_project();
        self.game_dir = path.to_string_lossy().into_owned();
        self.scan = None;
        self.entries.clear();
        self.project_title.clear();
        self.settings = PackSettings::default();
        self.pack_files.clear();
        self.originals_dir = None;
        self.row_page = 0;
        self.busy = true;
        self.say("Reading the game files…", "جارٍ قراءة ملفات اللعبة…");
        self.save_settings();
        self.spawn(ctx, move || {
            let result = scan(&path);
            Msg::Scanned(path, result)
        });
    }

    fn on_scanned(&mut self, path: PathBuf, result: Result<GameScan, String>) {
        let root = game_translation_adapters::resolve_game_root(&path);
        let title = game_title(&root);
        match project::load(&title) {
            Ok(saved) => {
                let saved = saved.unwrap_or_default();
                self.entries = saved.entries;
                self.settings = saved.settings;
                self.project_title = title.clone();
            }
            // Leave the title empty so autosave cannot overwrite the damaged file.
            Err(error) => return self.fail("Could not open the project", "تعذر فتح المشروع", &error),
        }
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
        match result {
            Ok(scan) => {
                if new_project && scan.engine == Engine::Unreal {
                    // Unreal menus list only shipped cultures, so replace one of them.
                    let slot = ["ru-ru", "ru", "pl", "it", "fr", "es", "de"]
                        .iter()
                        .find_map(|code| scan.languages.iter().find(|l| l.code.eq_ignore_ascii_case(code)));
                    if let Some(slot) = slot {
                        self.settings.target_lang = slot.code.clone();
                    }
                    self.settings.replace_font = true;
                }
                if !scan.languages.iter().any(|l| l.code == self.settings.source_lang) {
                    self.settings.source_lang = scan.languages[0].code.clone();
                }
                self.say(
                    format!("Found {} language(s). Choose the source language, then extract the text.", scan.languages.len()),
                    format!("وُجدت {} لغة. اختر اللغة المصدر ثم استخرج النصوص.", scan.languages.len()),
                );
                self.scan = Some(scan);
            }
            Err(error) => self.fail("This game's text cannot be extracted here", "لا يمكن استخراج نصوص هذه اللعبة من هنا", &error),
        }
    }

    fn save_project(&mut self) {
        if !self.dirty || self.project_title.is_empty() {
            return;
        }
        let saved = project::Saved { settings: self.settings.clone(), entries: std::mem::take(&mut self.entries) };
        let result = project::save(&self.project_title, &saved);
        self.entries = saved.entries;
        self.last_save = Some(Instant::now());
        match result {
            Ok(()) => self.dirty = false,
            Err(error) => self.fail("Could not save the project", "تعذر حفظ المشروع", &error),
        }
    }

    fn extract_text(&mut self, ctx: &egui::Context) {
        let Some(scan) = self.scan.clone() else { return };
        let (language, previous) = (self.settings.source_lang.clone(), self.entries.clone());
        self.busy = true;
        self.say("Extracting text…", "جارٍ استخراج النصوص…");
        self.spawn(ctx, move || Msg::Extracted(project::extract_entries(&scan, &language, &previous)));
    }

    fn import_finished(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() else { return };
        let result = fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|raw| project::import_translations(&raw, &mut self.entries));
        match result {
            Ok((passed, review)) => {
                self.dirty = true;
                self.say(
                    format!("Imported {passed} translated line(s); {review} need review."),
                    format!("تم استيراد {passed} سطر مترجم، و{review} بحاجة لمراجعة."),
                );
            }
            Err(error) => self.fail("Import failed", "فشل الاستيراد", &error),
        }
    }

    fn import_file(&mut self, path: PathBuf) {
        if !supported_text_file(&path) {
            return self.say("Choose a JSON, CSV, or PO file.", "اختر ملف JSON أو CSV أو PO.");
        }
        if fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_IMPORT_BYTES) {
            return self.say("The file is too large.", "حجم الملف كبير جداً.");
        }
        match fs::read_to_string(&path) {
            Ok(text) => {
                self.translation_text = text;
                self.source_file = Some(path);
                self.say("File imported.", "تم استيراد الملف.");
            }
            Err(e) => self.fail("Import failed", "فشل الاستيراد", &e.to_string()),
        }
    }

    fn export_copy(&mut self) {
        let Some(source) = self.source_file.as_ref() else {
            return self.say("Import a file first.", "استورد ملفاً أولاً.");
        };
        let output = translated_output_path(source);
        match fs::write(&output, &self.translation_text) {
            Ok(()) => self.say(format!("Exported: {}", output.display()), format!("تم التصدير: {}", output.display())),
            Err(e) => self.fail("Export failed", "فشل التصدير", &e.to_string()),
        }
    }

    fn analyze_json(&mut self) {
        match analyze_json_translation_map(&self.translation_text) {
            Ok((entries, names)) => {
                self.save_project();
                // A single file is not the game project; do not save over it.
                self.project_title.clear();
                self.scan = None;
                self.say(format!("{} lines are ready to translate.", entries.len()), format!("{} سطر جاهز للترجمة.", entries.len()));
                self.entries = entries;
                self.character_candidates = names;
                self.row_page = 0;
                self.page = 2;
            }
            Err(error) => self.fail("This file is not a JSON text map", "الملف ليس كائن JSON نصياً", &error),
        }
    }

    fn apply_passed_entries(&mut self) {
        match merge_harness_translations(&self.translation_text, &self.entries) {
            Ok(updated) => {
                self.translation_text = updated;
                self.say("Applied. Export the copy from the Game page.", "تم التطبيق. صدّر النسخة من صفحة اللعبة.");
            }
            Err(error) => self.fail("Could not apply results", "تعذر تطبيق النتائج", &error),
        }
    }

    fn run_harness(&mut self, ctx: &egui::Context) {
        let entries: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.selected && e.status != EntryStatus::Passed)
            .map(|(i, e)| (i, e.clone()))
            .collect();
        if entries.is_empty() {
            return self.say("No selected line is waiting for translation.", "لا توجد سطور محددة بانتظار الترجمة.");
        }
        self.log.clear();
        self.say(format!("Translating {} line(s)…", entries.len()), format!("جارٍ ترجمة {} سطر…", entries.len()));
        let job = harness::Job {
            provider: self.provider(),
            model: self.model.clone(),
            entries,
            accents: self.accents.clone(),
            assignments: self.accent_assignments.clone(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.running = Some(stop.clone());
        let (tx, repaint) = (self.inbox.tx.clone(), ctx.clone());
        self.spawn(ctx, move || {
            harness::run(&job, &stop, &|event| {
                let _ = tx.send(Msg::Harness(event));
                repaint.request_repaint();
            });
            Msg::HarnessDone
        });
    }

    fn refresh_models(&mut self, ctx: &egui::Context) {
        let provider = self.provider();
        self.busy = true;
        self.say("Checking the model server…", "جارٍ فحص خادم النماذج…");
        self.spawn(ctx, move || Msg::Models(provider.list_models()));
    }

    fn make_pack(&mut self, ctx: &egui::Context, from_files: bool, then: AfterPack) {
        self.after_pack = Some(then);
        self.busy = true;
        self.dirty = true;
        self.say("Building the pack…", "جارٍ بناء الحزمة…");
        let (settings, dialect) = (self.settings.clone(), self.accent_assignments.default_accent_id.clone());
        if from_files {
            let (game, originals, files) = (PathBuf::from(&self.game_dir), self.originals_dir.clone(), self.pack_files.clone());
            return self.spawn(ctx, move || {
                Msg::Packed(
                    outputs_from_files(&game, originals.as_deref(), &files)
                        .and_then(|files| project::pack(&settings, &files, None)),
                )
            });
        }
        let Some(scan) = self.scan.clone() else { return };
        let entries = self.entries.clone();
        self.spawn(ctx, move || {
            Msg::Packed(
                project::build_outputs(&scan, &settings, &entries)
                    .and_then(|files| project::pack(&settings, &files, dialect)),
            )
        });
    }

    fn on_packed(&mut self, archive: Vec<u8>, ctx: &egui::Context) {
        if self.after_pack.take() == Some(AfterPack::Upload) {
            let client = CatalogClient {
                bearer_token: Some(self.catalog_token.clone()),
                ..CatalogClient::new(&self.catalog_url)
            };
            self.busy = true;
            self.say("Uploading to the catalog…", "جارٍ الرفع إلى قاعدة البيانات…");
            return self.spawn(ctx, move || Msg::Published(client.publish(archive)));
        }
        let name = format!("{}-{}-{}.zip", game_id_from_title(&self.settings.title), self.settings.locale, self.settings.release);
        let Some(path) = rfd::FileDialog::new().set_file_name(name).add_filter("ZIP", &["zip"]).save_file() else {
            return self.say("The pack was not saved.", "لم تُحفظ الحزمة.");
        };
        match fs::write(&path, archive) {
            Ok(()) => self.say(format!("Saved: {}", path.display()), format!("تم الحفظ: {}", path.display())),
            Err(e) => self.fail("Could not save", "تعذر الحفظ", &e.to_string()),
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.inbox.rx.try_recv() {
            if !matches!(message, Msg::Harness(_) | Msg::HarnessDone | Msg::Games(_)) {
                self.busy = false;
            }
            match message {
                Msg::Games(games) => self.games = games,
                Msg::Scanned(path, result) => self.on_scanned(path, result),
                Msg::Extracted(Ok(entries)) => {
                    let selected = entries.iter().filter(|e| e.selected).count();
                    self.say(
                        format!("{} lines extracted; {selected} are ready to translate.", entries.len()),
                        format!("تم استخراج {} سطر، منها {selected} جاهز للترجمة.", entries.len()),
                    );
                    self.entries = entries;
                    self.dirty = true;
                }
                Msg::Extracted(Err(error)) => self.fail("Extraction failed", "فشل الاستخراج", &error),
                Msg::Harness(harness::Event::Entry(index, entry)) => {
                    // Lines keep their order while a run is active.
                    if let Some(slot) = self.entries.get_mut(index).filter(|slot| slot.key == entry.key) {
                        *slot = entry;
                        self.dirty = true;
                    }
                }
                Msg::Harness(harness::Event::Log(line)) => self.log.push(line),
                Msg::HarnessDone => {
                    self.running = None;
                    let (done, review) = (self.count(EntryStatus::Passed), self.count(EntryStatus::NeedsReview));
                    match self.log.last().cloned() {
                        Some(error) => self.fail("Translation stopped", "توقفت الترجمة", &error),
                        None => self.say(
                            format!("Translated: {done}. Need review: {review}."),
                            format!("تمت ترجمة {done} سطر، و{review} بحاجة لمراجعة."),
                        ),
                    }
                    self.save_project();
                }
                Msg::Models(Ok(models)) => {
                    self.say(format!("{} model(s) found.", models.len()), format!("وُجد {} نموذج.", models.len()));
                    if !models.contains(&self.model) {
                        if let Some(first) = models.first() {
                            self.model = first.clone();
                        }
                    }
                    self.local_models = models;
                    self.save_settings();
                }
                Msg::Models(Err(error)) => self.fail("Could not reach the model server", "تعذر الاتصال بخادم النماذج", &error),
                Msg::Packed(Ok(archive)) => self.on_packed(archive, ctx),
                Msg::Packed(Err(error)) => self.fail("Could not build the pack", "تعذر بناء الحزمة", &error),
                Msg::Published(Ok(pack)) => {
                    let _ = store_api_key(&self.catalog_account(), self.catalog_token.trim());
                    self.say(
                        format!("Published version {} of {}.", pack.latest_version, pack.title),
                        format!("تم نشر الإصدار {} من {}.", pack.latest_version, pack.title),
                    );
                }
                Msg::Published(Err(error)) => self.fail("Upload failed", "فشل الرفع", &error),
            }
        }
    }

    fn count(&self, status: EntryStatus) -> usize {
        self.entries.iter().filter(|e| e.status == status).count()
    }

    fn accent_combo(&self, ui: &mut egui::Ui, id: &str, value: &mut String, inherit: bool) -> bool {
        let before = value.clone();
        let inherited = self.t("Inherited", "موروثة");
        let label = if inherit && value.is_empty() { inherited.clone() } else { self.accent_name(value) };
        egui::ComboBox::from_id_salt(id).selected_text(label).show_ui(ui, |ui| {
            if inherit {
                ui.selectable_value(value, String::new(), inherited);
            }
            for (id, name) in self.accent_choices() {
                ui.selectable_value(value, id, name);
            }
        });
        *value != before
    }

    fn game_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading(self.t("Choose a game", "اختر اللعبة"));
        let idle = !self.busy && self.running.is_none();
        let mut open = None;
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal_wrapped(|ui| {
                for game in &self.games {
                    let chosen = Path::new(&self.game_dir) == game.path;
                    if ui.selectable_label(chosen, visual_text(&game.title)).on_hover_text(game.store).clicked() {
                        open = Some(game.path.clone());
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui.button(self.t("Choose another folder…", "اختيار مجلد آخر…")).clicked() {
                    open = rfd::FileDialog::new().pick_folder();
                }
                if !self.game_dir.is_empty() && ui.button(self.t("Open last game", "فتح آخر لعبة")).clicked() {
                    open = Some(PathBuf::from(&self.game_dir));
                }
            });
        });
        if let Some(path) = open {
            self.open_game(path, ctx);
        }
        if !self.game_dir.is_empty() {
            ui.colored_label(MUTED, &self.game_dir);
        }
        if let Some(scan) = self.scan.clone() {
            ui.separator();
            ui.heading(self.t("Extract the text", "استخراج النصوص"));
            ui.horizontal(|ui| {
                ui.label(self.t("Translate from", "الترجمة من"));
                egui::ComboBox::from_id_salt("source_language").selected_text(&self.settings.source_lang).show_ui(ui, |ui| {
                    for language in &scan.languages {
                        ui.selectable_value(&mut self.settings.source_lang, language.code.clone(), &language.code);
                    }
                });
                if ui.add_enabled(idle, egui::Button::new(self.t("Extract text", "استخراج النصوص"))).clicked() {
                    self.extract_text(ctx);
                }
                if ui
                    .add_enabled(idle && !self.entries.is_empty(), egui::Button::new(self.t("Import a finished translation…", "استيراد ترجمة جاهزة…")))
                    .on_hover_text(self.t("JSON text map, or sheets.json from the Python studio", "ملف JSON أو sheets.json من استوديو بايثون"))
                    .clicked()
                {
                    self.import_finished();
                }
            });
        }
        ui.separator();
        ui.collapsing(self.t("Edit a single JSON / CSV / PO file", "تعديل ملف JSON / CSV / PO واحد"), |ui| {
            ui.horizontal(|ui| {
                if ui.button(self.t("Import file…", "استيراد ملف…")).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Text", &["json", "csv", "po"]).pick_file() {
                        self.import_file(path);
                    }
                }
                if ui.add_enabled(idle, egui::Button::new(self.t("Translate this JSON", "ترجمة ملف JSON هذا"))).clicked() {
                    self.analyze_json();
                }
                if ui.button(self.t("Export translated copy", "تصدير نسخة مترجمة")).clicked() {
                    self.export_copy();
                }
            });
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut self.translation_text).desired_rows(8).desired_width(f32::INFINITY));
            });
        });
    }

    fn voices_page(&mut self, ui: &mut egui::Ui) {
        ui.heading(self.t("Dialects and characters", "اللهجات والشخصيات"));
        ui.label(self.t(
            "A character's dialect wins, then its first group, then the project default.",
            "تُستخدم لهجة الشخصية أولاً، ثم أول مجموعة لها، ثم اللهجة الافتراضية.",
        ));
        let mut changed = false;
        ui.group(|ui| {
            ui.strong(self.t("Project default", "اللهجة الافتراضية"));
            let mut value = self.accent_assignments.default_accent_id.clone().unwrap_or_default();
            if self.accent_combo(ui, "default_accent", &mut value, false) {
                self.accent_assignments.default_accent_id = Some(value);
                changed = true;
            }
        });
        ui.group(|ui| {
            ui.strong(self.t("Character group", "مجموعة شخصيات"));
            ui.horizontal(|ui| {
                changed |= ui.text_edit_singleline(&mut self.group_name).changed();
                let mut value = std::mem::take(&mut self.group_accent_id);
                changed |= self.accent_combo(ui, "group_accent", &mut value, false);
                self.group_accent_id = value;
                let group = self.group_name.trim().to_owned();
                let ready = !group.is_empty() && !self.group_accent_id.is_empty();
                if ui.add_enabled(ready, egui::Button::new(self.t("Assign", "تعيين"))).clicked() {
                    self.accent_assignments.group_accent_ids.insert(group, self.group_accent_id.clone());
                    changed = true;
                }
            });
            let mut removed = None;
            for (group, accent) in &self.accent_assignments.group_accent_ids {
                ui.horizontal(|ui| {
                    ui.label(format!("{}: {}", visual_text(group), self.accent_name(accent)));
                    if ui.small_button(self.t("Remove", "حذف")).clicked() {
                        removed = Some(group.clone());
                    }
                });
            }
            if let Some(group) = removed {
                self.accent_assignments.group_accent_ids.remove(&group);
                changed = true;
            }
        });
        ui.group(|ui| {
            ui.strong(self.t("Character", "شخصية"));
            egui::Grid::new("character").num_columns(2).show(ui, |ui| {
                ui.label(self.t("Name", "الاسم"));
                changed |= ui.text_edit_singleline(&mut self.character).changed();
                ui.end_row();
                ui.label(self.t("Groups, comma separated", "المجموعات مفصولة بفواصل"));
                changed |= ui.text_edit_singleline(&mut self.character_groups).changed();
                ui.end_row();
                ui.label(self.t("Dialect", "اللهجة"));
                let mut value = std::mem::take(&mut self.accent_id);
                changed |= self.accent_combo(ui, "character_accent", &mut value, true);
                self.accent_id = value;
                ui.end_row();
            });
            let count = self.entries.iter().filter(|e| !self.character.is_empty() && e.character == self.character).count();
            let label = self.t(&format!("Apply to this character's {count} line(s)"), &format!("تطبيق على سطور الشخصية ({count})"));
            if ui.add_enabled(count > 0 && self.running.is_none(), egui::Button::new(label)).clicked() {
                for entry in self.entries.iter_mut().filter(|e| e.character == self.character) {
                    entry.groups = self.character_groups.clone();
                    entry.accent_override = self.accent_id.clone();
                }
                self.dirty = true;
            }
        });
        ui.horizontal(|ui| {
            if ui.button(self.t("Reload dialect files", "إعادة تحميل ملفات اللهجات")).clicked() {
                self.load_accents();
            }
            ui.colored_label(MUTED, Self::accent_folder().display().to_string());
        });
        if changed {
            self.save_settings();
        }
    }

    fn translate_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading(self.t("Translate and review", "الترجمة والمراجعة"));
        if self.entries.is_empty() {
            ui.label(self.t("Extract a game's text first, from the Game page.", "استخرج نصوص اللعبة أولاً من صفحة اللعبة."));
            return;
        }
        let total = self.entries.len();
        let (done, review) = (self.count(EntryStatus::Passed), self.count(EntryStatus::NeedsReview));
        ui.add(egui::ProgressBar::new(done as f32 / total as f32).text(format!("{done} / {total}")));
        let running = self.running.is_some();
        ui.horizontal_wrapped(|ui| {
            if let Some(stop) = &self.running {
                if ui.button(self.t("Stop", "إيقاف")).clicked() {
                    stop.store(true, Ordering::Relaxed);
                }
                ui.spinner();
            } else if ui.add_enabled(!self.busy, egui::Button::new(self.t("Translate selected lines", "ترجمة السطور المحددة"))).clicked() {
                self.run_harness(ctx);
            }
            if self.source_file.is_some() && self.project_title.is_empty()
                && ui.add_enabled(!running, egui::Button::new(self.t("Apply to the imported file", "تطبيق على الملف المستورد"))).clicked()
            {
                self.apply_passed_entries();
            }
            ui.colored_label(MUTED, visual_text(&self.model));
        });
        ui.horizontal_wrapped(|ui| {
            let hint = self.t("Search", "بحث");
            let search = ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(hint).desired_width(200.0));
            let before = self.row_filter;
            for (value, label) in [
                (RowFilter::All, self.t("All", "الكل")),
                (RowFilter::Untranslated, self.t("Untranslated", "غير مترجم")),
                (RowFilter::Review, self.t(&format!("Needs review ({review})"), &format!("للمراجعة ({review})"))),
                (RowFilter::Done, self.t("Translated", "مترجم")),
            ] {
                ui.selectable_value(&mut self.row_filter, value, label);
            }
            if search.changed() || before != self.row_filter {
                self.row_page = 0;
            }
        });
        let search = self.filter.to_lowercase();
        let rows: Vec<usize> = (0..total)
            .filter(|&i| {
                let e = &self.entries[i];
                let state = match self.row_filter {
                    RowFilter::All => true,
                    RowFilter::Untranslated => matches!(e.status, EntryStatus::Pending | EntryStatus::Failed),
                    RowFilter::Review => e.status == EntryStatus::NeedsReview,
                    RowFilter::Done => e.status == EntryStatus::Passed,
                };
                state
                    && (search.is_empty()
                        || [&e.key, &e.source, &e.translation, &e.character].iter().any(|t| t.to_lowercase().contains(&search)))
            })
            .collect();
        let pages = rows.len().div_ceil(ROWS_PER_PAGE).max(1);
        self.row_page = self.row_page.min(pages - 1);
        ui.horizontal(|ui| {
            if ui.add_enabled(self.row_page > 0, egui::Button::new(self.t("Previous", "السابق"))).clicked() {
                self.row_page -= 1;
            }
            ui.label(format!("{} / {pages}", self.row_page + 1));
            if ui.add_enabled(self.row_page + 1 < pages, egui::Button::new(self.t("Next", "التالي"))).clicked() {
                self.row_page += 1;
            }
            for (value, en, ar) in [(true, "Select all shown", "تحديد كل النتائج"), (false, "Clear selection", "إلغاء التحديد")] {
                if ui.add_enabled(!running, egui::Button::new(self.t(en, ar))).clicked() {
                    for &row in &rows {
                        self.entries[row].selected = value;
                    }
                    self.dirty = true;
                }
            }
        });
        egui::ScrollArea::vertical().id_salt(self.row_page).auto_shrink([false, true]).show(ui, |ui| {
            for &row in rows.iter().skip(self.row_page * ROWS_PER_PAGE).take(ROWS_PER_PAGE) {
                let mut entry = self.entries[row].clone();
                let changed = ui.push_id(row, |ui| self.entry_row(ui, &mut entry)).inner;
                // While a run is active its results own the rows.
                if changed && !running {
                    self.entries[row] = entry;
                    self.dirty = true;
                }
            }
        });
        if !self.log.is_empty() {
            ui.collapsing(self.t("Log", "السجل"), |ui| {
                for line in &self.log {
                    ui.small(line);
                }
            });
        }
    }

    fn entry_row(&self, ui: &mut egui::Ui, entry: &mut HarnessEntry) -> bool {
        let mut changed = false;
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.add_enabled_ui(self.running.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui.checkbox(&mut entry.selected, "").changed();
                    let (label, color) = match entry.status {
                        EntryStatus::Pending => (self.t("Untranslated", "غير مترجم"), MUTED),
                        EntryStatus::Passed => (self.t("Translated", "مترجم"), OK),
                        EntryStatus::NeedsReview => (self.t("Needs review", "للمراجعة"), WARN),
                        EntryStatus::Failed => (self.t("Failed", "فشل"), WARN),
                    };
                    ui.colored_label(color, label);
                    ui.colored_label(MUTED, &entry.key).on_hover_text(&entry.file);
                    let mut names = self.character_candidates.clone();
                    if !self.character.is_empty() && !names.contains(&self.character) {
                        names.push(self.character.clone());
                    }
                    let nobody = self.t("No character", "بدون شخصية");
                    let selected = if entry.character.is_empty() { nobody.clone() } else { visual_text(&entry.character) };
                    let before = entry.character.clone();
                    egui::ComboBox::from_id_salt("character").selected_text(selected).show_ui(ui, |ui| {
                        ui.selectable_value(&mut entry.character, String::new(), nobody);
                        for name in names {
                            let label = visual_text(&name);
                            ui.selectable_value(&mut entry.character, name, label);
                        }
                    });
                    changed |= before != entry.character;
                    changed |= self.accent_combo(ui, "accent", &mut entry.accent_override, true);
                });
                ui.label(visual_text(&entry.source));
                let edit = ui.add(egui::TextEdit::multiline(&mut entry.translation).desired_rows(1).desired_width(f32::INFINITY));
                if edit.changed() {
                    changed = true;
                    match validate_translation_row(&entry.key, &entry.source, &entry.key, &entry.translation) {
                        _ if entry.translation.trim().is_empty() => {
                            entry.status = EntryStatus::Pending;
                            entry.note.clear();
                        }
                        Ok(()) => {
                            entry.status = EntryStatus::Passed;
                            entry.note.clear();
                        }
                        Err(error) => {
                            entry.status = EntryStatus::NeedsReview;
                            entry.note = error;
                        }
                    }
                }
                if !entry.translation.is_empty() {
                    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                        ui.label(egui::RichText::new(visual_text(&entry.translation)).size(18.0));
                    });
                }
                if !entry.note.is_empty() {
                    ui.colored_label(WARN, &entry.note);
                }
            });
        });
        changed
    }

    fn pack_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading(self.t("Pack and publish", "الحزمة والنشر"));
        if self.settings.title.is_empty() {
            ui.label(self.t("Choose a game first, from the Game page.", "اختر لعبة أولاً من صفحة اللعبة."));
            return;
        }
        let before = self.settings.clone();
        egui::Grid::new("pack_settings").num_columns(2).show(ui, |ui| {
            ui.label(self.t("Game name", "اسم اللعبة"));
            ui.text_edit_singleline(&mut self.settings.title)
                .on_hover_text(self.t("The installer finds the game by this name", "برنامج التثبيت يتعرف على اللعبة بهذا الاسم"));
            ui.end_row();
            ui.label(self.t("Translation language", "لغة الترجمة"));
            ui.text_edit_singleline(&mut self.settings.locale);
            ui.end_row();
            ui.label(self.t("Release", "الإصدار"));
            ui.text_edit_singleline(&mut self.settings.release);
            ui.end_row();
            if let Some(scan) = &self.scan {
                ui.label(self.t("Install as", "تُثبَّت مكان"));
                let new = self.t("New language: ar", "لغة جديدة: ar");
                let label = if self.settings.target_lang == "ar" { new.clone() } else { self.settings.target_lang.clone() };
                egui::ComboBox::from_id_salt("target_language").selected_text(label).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.settings.target_lang, "ar".into(), new);
                    for language in scan.languages.iter().filter(|l| l.code != "ar") {
                        ui.selectable_value(&mut self.settings.target_lang, language.code.clone(), &language.code);
                    }
                });
                ui.end_row();
            }
        });
        if let Some(engine) = self.scan.as_ref().map(|s| s.engine) {
            ui.horizontal(|ui| {
                let label = self.t(
                    "The game does not support Arabic: join and reverse letters, line width",
                    "اللعبة لا تدعم العربية: وصل الحروف وعكسها، طول السطر",
                );
                ui.checkbox(&mut self.settings.shape, label);
                ui.add_enabled(self.settings.shape, egui::DragValue::new(&mut self.settings.shape_width).range(10..=200));
            });
            if engine == Engine::Unreal {
                let label = self.t("Replace the game's fonts with an Arabic font (Amiri)", "استبدال خطوط اللعبة بخط عربي (أميري)");
                ui.checkbox(&mut self.settings.replace_font, label);
            }
        }
        self.dirty |= before != self.settings;
        ui.separator();
        ui.strong(self.t("Translation database", "قاعدة بيانات الترجمات"));
        ui.horizontal(|ui| {
            ui.label(self.t("Address", "العنوان"));
            if ui.text_edit_singleline(&mut self.catalog_url).lost_focus() {
                self.catalog_token = load_api_key(&self.catalog_account()).ok().flatten().unwrap_or_default();
                self.save_settings();
            }
            ui.label(self.t("Publish token", "رمز النشر"));
            ui.add(egui::TextEdit::singleline(&mut self.catalog_token).password(true).desired_width(180.0));
        });
        ui.separator();
        let idle = !self.busy && self.running.is_none();
        let done = self.count(EntryStatus::Passed);
        if self.scan.is_some() {
            ui.strong(self.t(&format!("From this project: {done} translated line(s)"), &format!("من هذا المشروع: {done} سطر مترجم")));
            self.pack_buttons(ui, ctx, idle && done > 0, false);
            ui.separator();
        }
        ui.strong(self.t("From finished game files", "من ملفات لعبة مترجمة جاهزة"));
        ui.label(self.t(
            "For Unity and other engines patched outside this program. The pack holds only the differences.",
            "لألعاب Unity وغيرها مما عُدّل خارج البرنامج. تحتوي الحزمة على الفروق فقط.",
        ));
        ui.horizontal(|ui| {
            if ui.button(self.t("Translated files…", "الملفات المترجمة…")).clicked() {
                if let Some(files) = rfd::FileDialog::new().pick_files() {
                    self.pack_files = files;
                }
            }
            if ui
                .button(self.t("Originals folder…", "مجلد الملفات الأصلية…"))
                .on_hover_text(self.t("Needed only when the installed game is already translated", "مطلوب فقط إذا كانت اللعبة المثبتة مترجمة بالفعل"))
                .clicked()
            {
                self.originals_dir = rfd::FileDialog::new().pick_folder();
            }
        });
        for path in self.pack_files.iter().chain(&self.originals_dir) {
            ui.colored_label(MUTED, path.display().to_string());
        }
        self.pack_buttons(ui, ctx, idle && !self.pack_files.is_empty(), true);
    }

    fn pack_buttons(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, enabled: bool, from_files: bool) {
        ui.push_id(from_files, |ui| {
            ui.horizontal(|ui| {
                let can_upload = enabled && !self.catalog_token.trim().is_empty();
                let upload = ui
                    .add_enabled(can_upload, egui::Button::new(self.t("Upload to the database", "رفع إلى قاعدة البيانات")))
                    .on_disabled_hover_text(self.t("Needs translated content and a publish token", "يحتاج محتوى مترجماً ورمز النشر"));
                if upload.clicked() {
                    self.make_pack(ctx, from_files, AfterPack::Upload);
                }
                if ui.add_enabled(enabled, egui::Button::new(self.t("Save as ZIP…", "حفظ كملف ZIP…"))).clicked() {
                    self.make_pack(ctx, from_files, AfterPack::SaveZip);
                }
            });
        });
    }

    fn models_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading(self.t("Translation model", "نموذج الترجمة"));
        ui.label(self.t(
            "LM Studio works without a key. Any OpenAI-compatible service, such as OpenRouter, works with your own key.",
            "يعمل LM Studio بدون مفتاح. وأي خدمة متوافقة مع OpenAI مثل OpenRouter تعمل بمفتاحك.",
        ));
        egui::Grid::new("model").num_columns(2).show(ui, |ui| {
            ui.label(self.t("Address", "العنوان"));
            if ui.add(egui::TextEdit::singleline(&mut self.model_url).desired_width(340.0)).lost_focus() {
                self.model_key = load_api_key(&self.model_account()).ok().flatten().unwrap_or_default();
                self.save_settings();
            }
            ui.end_row();
            ui.label(self.t("API key", "مفتاح API"));
            let key = ui.add(egui::TextEdit::singleline(&mut self.model_key).password(true).desired_width(340.0));
            if key.lost_focus() && !self.model_key.trim().is_empty() {
                if let Err(error) = store_api_key(&self.model_account(), self.model_key.trim()) {
                    self.fail("Could not store the key", "تعذر حفظ المفتاح", &error);
                }
            }
            ui.end_row();
            ui.label(self.t("Model", "النموذج"));
            if ui.add(egui::TextEdit::singleline(&mut self.model).desired_width(340.0)).lost_focus() {
                self.save_settings();
            }
            ui.end_row();
        });
        if ui.add_enabled(!self.busy, egui::Button::new(self.t("Find models", "البحث عن النماذج"))).clicked() {
            self.refresh_models(ctx);
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for model in self.local_models.clone() {
                if ui.selectable_label(self.model == model, &model).clicked() {
                    self.model = model;
                    self.save_settings();
                }
            }
        });
    }
}

impl eframe::App for LabApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive(ctx);
        if self.dirty {
            if self.last_save.is_none_or(|at| at.elapsed() >= AUTOSAVE) {
                self.save_project();
            }
            ctx.request_repaint_after(AUTOSAVE);
        }
        egui::SidePanel::left("navigation").exact_width(210.0).resizable(false).show(ctx, |ui| {
            ui.add_space(16.0);
            ui.heading("Game Translation Lab");
            ui.add_space(10.0);
            for (page, en, ar) in [
                (0, "Game", "اللعبة"),
                (1, "Dialects and characters", "اللهجات والشخصيات"),
                (2, "Translate and review", "الترجمة والمراجعة"),
                (3, "Pack and publish", "الحزمة والنشر"),
                (4, "Translation model", "نموذج الترجمة"),
            ] {
                if ui.selectable_label(self.page == page, self.t(en, ar)).clicked() {
                    self.page = page;
                }
            }
            ui.separator();
            if !self.settings.title.is_empty() {
                ui.strong(visual_text(&self.settings.title));
                ui.colored_label(MUTED, format!("{} / {}", self.count(EntryStatus::Passed), self.entries.len()));
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                ui.add_space(10.0);
                let other = if self.english { visual_text("العربية") } else { "English".into() };
                if ui.button(other).clicked() {
                    self.english = !self.english;
                    self.status = None;
                    self.save_settings();
                }
            });
        });
        if let Some((text, problem)) = &self.status {
            egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if self.busy {
                        ui.spinner();
                    }
                    ui.colored_label(if *problem { WARN } else { OK }, text);
                });
            });
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(12.0);
            match self.page {
                0 => self.game_page(ui, ctx),
                1 => self.voices_page(ui),
                2 => self.translate_page(ui, ctx),
                3 => self.pack_page(ui, ctx),
                _ => self.models_page(ui, ctx),
            }
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_project();
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1180.0, 760.0]).with_min_inner_size([900.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Game Translation Lab",
        options,
        Box::new(|cc| {
            game_translation_app_ui::setup(&cc.egui_ctx);
            let mut app = LabApp::default();
            app.load_settings();
            app.load_accents();
            app.spawn(&cc.egui_ctx, || Msg::Games(installed_games()));
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        EntryStatus, HarnessEntry, LabApp, analyze_json_translation_map,
        merge_harness_translations, supported_text_file, translated_output_path,
        validate_translation_row, visual_text,
    };
    use std::path::Path;

    #[test]
    fn accepts_only_supported_extensions_case_insensitively() {
        assert!(supported_text_file(Path::new("dialogue.JSON")));
        assert!(supported_text_file(Path::new("strings.csv")));
        assert!(supported_text_file(Path::new("ar.po")));
        assert!(!supported_text_file(Path::new("archive.json.bak")));
        assert!(!supported_text_file(Path::new("image.png")));
    }

    #[test]
    fn translated_export_keeps_directory_and_extension() {
        assert_eq!(
            translated_output_path(Path::new("game/text/en.json")),
            Path::new("game/text/en.translated.json")
        );
        assert_eq!(
            translated_output_path(Path::new("story.CSV")),
            Path::new("story.translated.CSV")
        );
    }

    #[test]
    fn status_text_follows_current_ui_language() {
        let mut app = LabApp { english: true, ..Default::default() };
        app.say("Found 4", "وُجد 4");
        assert_eq!(app.status.as_ref().unwrap().0, "Found 4");
        app.english = false;
        app.say("Found 4", "وُجد 4");
        assert!(!app.status.unwrap().0.contains("Found"));
    }

    #[test]
    fn readable_preview_preserves_multiline_structure() {
        let preview = visual_text("مرحبا\nكيف حالك؟");
        assert!(preview.contains('\n'));
        assert!(!preview.is_empty());
    }

    #[test]
    fn harness_extracts_names_and_json_string_entries() {
        let (entries, names) = analyze_json_translation_map(
            r#"{"character_name":"Mira","line_1":"speaker: Samir, Stop!","version":1}"#,
        )
        .unwrap();
        assert_eq!(entries.len(), 2);
        assert!(names.contains(&"Mira".to_owned()));
        assert!(names.contains(&"Samir".to_owned()));
    }

    #[test]
    fn harness_validation_checks_key_placeholders_and_markup() {
        assert!(
            validate_translation_row(
                "line_1",
                "Hello {player} <b>now</b> %s",
                "line_1",
                "مرحباً {player} <b>الآن</b> %s"
            )
            .is_ok()
        );
        assert!(
            validate_translation_row("line_1", "Hello {player}", "wrong_key", "مرحباً {player}")
                .is_err()
        );
        assert!(validate_translation_row("line_1", "Hello {player}", "line_1", "مرحباً").is_err());
    }

    #[test]
    fn harness_merge_changes_only_passed_entries() {
        let entries = vec![HarnessEntry {
            translation: "مرحباً".into(),
            status: EntryStatus::Passed,
            ..HarnessEntry::new("", "one", "Hello")
        }];
        let merged =
            merge_harness_translations(r#"{"one":"Hello","two":"Keep"}"#, &entries).unwrap();
        let value: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(value["one"], "مرحباً");
        assert_eq!(value["two"], "Keep");
    }
}

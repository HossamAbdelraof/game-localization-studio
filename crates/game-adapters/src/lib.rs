//! Reads translatable text from an installed game and produces translated
//! files. Nothing here writes into the game folder.
mod discover;
mod locres;
mod pak;
mod pck;
mod renpy;
mod rpgmaker;
mod silksong;
pub mod text;
mod unity;

pub use discover::{InstalledGame, game_title, installed_games, resolve_game_root};

use game_translation_lab_core::{game_text, has_translatable_text};
use game_translation_pack::OutputFile;
use pak::{PakReader, write_pak};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};

const MOD_PAK: &str = "ArabicLocalization_P.pak";
const MAX_TEXT_BYTES: u64 = 32 << 20;
const MAX_TEXT_FILES: usize = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Unreal,
    Unity,
    Godot,
    RenPy,
    RpgMaker,
    LooseText,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unreal => "Unreal Engine",
            Self::Unity => "Unity",
            Self::Godot => "Godot",
            Self::RenPy => "Ren'Py",
            Self::RpgMaker => "RPG Maker",
            Self::LooseText => "Text files",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Language {
    pub code: String,
    /// Game-relative paths; text inside an archive is `archive path::inner name`.
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameScan {
    pub root: PathBuf,
    pub engine: Engine,
    /// Engine version or the recognized game profile, for display.
    pub detail: String,
    pub languages: Vec<Language>,
    /// Recommended value for `BuildOptions::target_lang`.
    pub target: String,
    /// Whether the game accepts a language it does not ship; otherwise the
    /// translation has to replace one of `languages`.
    pub new_language: bool,
    /// Whether letters must be joined and reordered for this game.
    pub shape: bool,
    /// Whether `BuildOptions::font` has an effect.
    pub fonts: bool,
}

/// Unlikely to be the player's own language, so safe to replace.
fn spare_slot(languages: &[Language]) -> Option<String> {
    ["ru-ru", "ru", "pl", "it", "fr", "es", "de"]
        .iter()
        .find_map(|code| languages.iter().find(|l| l.code.eq_ignore_ascii_case(code)))
        .map(|l| l.code.clone())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub file: String,
    pub key: String,
    pub source: String,
    /// Who says the line, when the game's script names them; otherwise empty.
    pub character: String,
}

#[derive(Clone, Debug, Default)]
pub struct BuildOptions<'a> {
    pub source_lang: &'a str,
    /// An existing language slot to replace, or a new code such as `ar`.
    pub target_lang: &'a str,
    /// Join and reorder letters, wrapping at this width, for games without RTL support.
    pub shape_width: Option<usize>,
    /// Arabic font for games whose `GameScan::fonts` is set.
    pub font: Option<&'a [u8]>,
}

/// Translated text by `(file, key)`.
pub type Translations = HashMap<(String, String), String>;

fn walk(root: &Path, max_depth: usize, skip: &[&str]) -> Vec<(String, PathBuf, u64)> {
    let mut stack = vec![(root.to_path_buf(), 0)];
    let mut found = Vec::new();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(items) = fs::read_dir(dir) else { continue };
        for item in items.flatten() {
            // Never follow links: they can loop or leave the game folder.
            let Ok(meta) = item.metadata() else { continue };
            let path = item.path();
            if meta.is_dir() {
                let name = item.file_name().to_string_lossy().to_lowercase();
                if depth < max_depth && !skip.contains(&name.as_str()) && !name.starts_with('.') {
                    stack.push((path, depth + 1));
                }
            } else if meta.is_file() {
                if let Ok(relative) = path.strip_prefix(root) {
                    found.push((relative.to_string_lossy().replace('\\', "/"), path.clone(), meta.len()));
                }
            }
        }
    }
    found.sort();
    found
}

fn extension(path: &str) -> String {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn group(files: Vec<(String, String)>) -> Vec<Language> {
    let mut by_code: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (code, file) in files {
        by_code.entry(code).or_default().push(file);
    }
    let mut languages: Vec<Language> =
        by_code.into_iter().map(|(code, files)| Language { code, files }).collect();
    languages.sort_by_key(|l| !l.code.to_lowercase().starts_with("en"));
    languages
}

pub fn scan(path: &Path) -> Result<GameScan, String> {
    let root = resolve_game_root(path);
    if !root.is_dir() {
        return Err("game folder does not exist".into());
    }
    let files = walk(&root, 6, &["saved", "logs", "backup", "~mods"]);
    let found = |engine, languages: Vec<Language>| {
        let target = spare_slot(&languages).or_else(|| Some(languages.first()?.code.clone())).unwrap_or_default();
        GameScan { root: root.clone(), engine, detail: String::new(), languages, target, new_language: false, shape: false, fonts: false }
    };
    let (languages, pak_note) = scan_unreal(&files);
    if !languages.is_empty() {
        // Unreal menus list only shipped cultures, so prefer replacing one of them.
        let target = spare_slot(&languages).unwrap_or_else(|| "ar".into());
        // The Arabic font goes into the mod pak, so loose `.locres` games cannot take it.
        let fonts = languages.iter().any(|l| l.files.iter().any(|f| f.contains("::")));
        return Ok(GameScan { target, new_language: true, fonts, ..found(Engine::Unreal, languages) });
    }
    if let Some(folder) = rpgmaker::data_folder(&root) {
        let texts = files
            .iter()
            .filter(|(rel, ..)| rel.strip_prefix(folder).and_then(|r| r.strip_prefix('/')).is_some_and(rpgmaker::has_text))
            .map(|(rel, ..)| ("default".to_owned(), rel.clone()))
            .collect();
        let detail = if folder == "data" { "MZ / MV" } else { "MV" }.into();
        return Ok(GameScan { detail, shape: true, fonts: true, ..found(Engine::RpgMaker, group(texts)) });
    }
    if root.join("renpy").is_dir() || files.iter().any(|(rel, ..)| rel.starts_with("game/") && extension(rel) == "rpy") {
        let languages = scan_renpy(&files);
        if languages.is_empty() {
            return Err("Ren'Py game whose scripts are only inside .rpa or .rpyc files".into());
        }
        return Ok(GameScan { target: "arabic".into(), new_language: true, fonts: true, ..found(Engine::RenPy, languages) });
    }
    if files.iter().any(|(rel, ..)| {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        rel == "UnityPlayer.dll" || matches!(name, "globalgamemanagers" | "data.unity3d")
    }) {
        return scan_unity(&root, &files, found);
    }
    let pcks: Vec<_> = files.iter().filter(|(rel, ..)| extension(rel) == "pck").collect();
    if !pcks.is_empty() || root.join("project.godot").is_file() {
        let loose = scan_loose(&root);
        if !loose.is_empty() {
            return Ok(GameScan { target: "ar".into(), new_language: true, ..found(Engine::Godot, loose) });
        }
        let mut packed = Vec::new();
        let mut compiled = 0;
        for (rel, path, _) in pcks {
            for entry in pck::entries(path).map_err(|e| format!("Godot game, but {rel} could not be read: {e}"))? {
                compiled += usize::from(extension(&entry.path) == "translation");
                if extension(&entry.path) == "po" {
                    let code = language_span(&entry.path).map_or("default", |(s, e)| &entry.path[s..e]);
                    packed.push((code.to_owned(), format!("{rel}::{}", entry.path)));
                }
            }
        }
        if packed.is_empty() {
            return Err(format!("Godot game without readable text; it has {compiled} compiled .translation files"));
        }
        return Ok(found(Engine::Godot, group(packed)));
    }
    // Stray JSON or INI files next to IoStore containers are not the game's text.
    if files.iter().any(|(rel, ..)| extension(rel) == "utoc") {
        return Err("Unreal game, but its text could not be read: it uses IoStore containers (.utoc/.ucas), which are not supported".into());
    }
    let languages = scan_loose(&root);
    if !languages.is_empty() {
        return Ok(GameScan { target: "ar".into(), new_language: true, ..found(Engine::LooseText, languages) });
    }
    if let Some(note) = pak_note {
        return Err(format!("Unreal game, but its text could not be read: {note}"));
    }
    Err("no supported translation files were found".into())
}

/// The game's own scripts, then the translations it ships.
fn scan_renpy(files: &[(String, PathBuf, u64)]) -> Vec<Language> {
    let mut languages = group(
        files
            .iter()
            .filter(|(rel, ..)| extension(rel) == "rpy")
            .filter_map(|(rel, path, _)| {
                let inner = rel.strip_prefix("game/")?;
                let code = match inner.strip_prefix("tl/") {
                    Some(translation) => translation.split_once('/')?.0,
                    None => "source",
                };
                let useful = code != "None" && fs::read(path).is_ok_and(|raw| !renpy::lines(&raw).is_empty());
                useful.then(|| (code.to_owned(), rel.clone()))
            })
            .collect(),
    );
    languages.sort_by_key(|l| l.code != "source");
    languages
}

/// Byte range of the language in a TextAsset name such as `EN_Menu` or `text_en`.
fn asset_language(name: &str) -> Option<(usize, usize)> {
    let prefix = name.split('_').next().unwrap_or_default();
    let upper = prefix.len() < name.len() && prefix.chars().all(|c| c.is_ascii_uppercase());
    if upper && is_language_code(prefix) { Some((0, prefix.len())) } else { language_span(name) }
}

fn scan_unity(
    root: &Path, files: &[(String, PathBuf, u64)], found: impl Fn(Engine, Vec<Language>) -> GameScan,
) -> Result<GameScan, String> {
    const HINTS: [&str; 7] = ["lang", "loc", "text", "string", "dialog", "i2", "subtitle"];
    let hinted = |name: &str| HINTS.iter().any(|h| name.to_lowercase().contains(h));
    let data = files.iter().find_map(|(rel, ..)| rel.split('/').next().filter(|d| d.ends_with("_Data"))).unwrap_or_default();
    let silksong = files.iter().any(|(rel, ..)| {
        rel.strip_prefix(data).is_some_and(|r| r == "/Managed/TeamCherry.Localization.dll")
    }) || data == "Hollow Knight Silksong_Data";

    let (mut texts, mut others, mut problem) = (Vec::new(), Vec::new(), None);
    for (rel, path, _) in files {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let wanted = match extension(rel).as_str() {
            "assets" => true,
            "unity3d" => name == "data.unity3d",
            "bundle" => hinted(name),
            _ => false,
        };
        if !wanted {
            continue;
        }
        let assets = match unity::read_texts(path) {
            Ok(assets) => assets,
            Err(error) => {
                problem.get_or_insert(format!("{rel}: {error}"));
                continue;
            }
        };
        for (name, text) in assets {
            let Some(format) = text::sniff(&text) else { continue };
            let file = format!("{rel}::{name}");
            let columns = text::table_languages(&text);
            if !columns.is_empty() {
                texts.extend(columns.into_iter().map(|code| (code, file.clone())));
            } else if let Some((start, end)) = asset_language(&name) {
                texts.push((name[start..end].to_owned(), file));
            } else if !silksong && has_lines(format, &text) {
                if hinted(&name) { &mut texts } else { &mut others }.push(("default".to_owned(), file));
            }
        }
    }
    texts.extend(
        scan_loose(root)
            .into_iter()
            .flat_map(|l| l.files.into_iter().map(move |file| (l.code.clone(), file)))
            .filter(|(_, file)| file.contains("StreamingAssets/")),
    );
    let languages = group(if texts.is_empty() { others } else { texts });
    if languages.is_empty() {
        let reason = problem.map(|p| format!(" ({p})")).unwrap_or_default();
        return Err(format!("Unity game without text in TextAssets or loose files{reason}"));
    }
    let backend = if root.join("GameAssembly.dll").is_file() { "IL2CPP" } else { "Mono" };
    Ok(GameScan {
        detail: if silksong { silksong::NAME } else { backend }.into(),
        shape: true,
        fonts: silksong,
        ..found(Engine::Unity, languages)
    })
}

/// Skips data assets that hold no sentences.
fn has_lines(format: &str, text: &str) -> bool {
    let mut any = false;
    let result = text::transform(format, text.as_bytes(), &mut |_, line| {
        any |= line.trim().contains(' ') && has_translatable_text(line);
        None
    });
    result.is_ok() && any
}

fn unreal_language(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let at = parts.iter().rposition(|p| p.eq_ignore_ascii_case("localization"))?;
    // Localization/<target>/<culture>/<target>.locres
    (at + 3 < parts.len()).then(|| parts[at + 2].to_owned())
}

fn scan_unreal(files: &[(String, PathBuf, u64)]) -> (Vec<Language>, Option<String>) {
    let loose: Vec<_> = files
        .iter()
        .filter(|(rel, ..)| extension(rel) == "locres" && !rel.to_lowercase().starts_with("engine/"))
        .filter_map(|(rel, ..)| Some((unreal_language(rel)?, rel.clone())))
        .collect();
    if !loose.is_empty() {
        return (group(loose), None);
    }
    let mut note = None;
    // One copy of each virtual path: patch paks (`_P`) override, then the later name.
    let mut packed: BTreeMap<String, ((bool, &str), String, String)> = BTreeMap::new();
    for (rel, path, size) in files {
        if extension(rel) == "utoc" {
            note.get_or_insert("it uses IoStore containers".to_owned());
        }
        if extension(rel) != "pak" || *size < 64 {
            continue;
        }
        match PakReader::open(path) {
            Ok(pak) => {
                let priority = (rel.to_lowercase().ends_with("_p.pak"), rel.as_str());
                for inner in pak.entries.keys() {
                    if extension(inner) != "locres" || inner.to_lowercase().starts_with("engine/") {
                        continue;
                    }
                    let Some(code) = unreal_language(inner) else { continue };
                    let full = virtual_path(&pak.mount_point, inner).to_lowercase();
                    if packed.get(&full).is_none_or(|(known, ..)| *known < priority) {
                        packed.insert(full, (priority, code, format!("{rel}::{inner}")));
                    }
                }
            }
            Err(error) => note = Some(format!("{rel}: {error}")),
        }
    }
    let mut found: Vec<(String, String)> = packed.into_values().map(|(_, code, file)| (code, file)).collect();
    found.sort_by(|a, b| a.1.cmp(&b.1));
    (group(found), note)
}

/// Where the engine sees a pak entry.
fn virtual_path(mount: &str, inner: &str) -> String {
    if mount.is_empty() || mount.ends_with('/') { format!("{mount}{inner}") } else { format!("{mount}/{inner}") }
}

/// The longest folder prefix, ending in `/`, shared by every path.
fn common_folder<'a>(paths: impl Iterator<Item = &'a String>) -> String {
    let mut common: Option<&str> = None;
    for path in paths {
        let shared = common.unwrap_or(path);
        let same = shared.bytes().zip(path.bytes()).take_while(|(a, b)| a == b).count();
        let end = shared.as_bytes()[..same].iter().rposition(|b| *b == b'/').map_or(0, |at| at + 1);
        common = Some(&shared[..end]);
    }
    common.unwrap_or_default().to_owned()
}

fn is_language_code(text: &str) -> bool {
    const CODES: &str = " en ar ru fr de es it pt ja ko zh tr pl nl uk sv da fi no nb cs hu ro el he fa bg id sk th vi english arabic russian french german spanish italian portuguese japanese korean chinese ";
    let mut parts = text.splitn(2, ['-', '_']);
    let base = parts.next().unwrap_or_default().to_lowercase();
    let region = parts.next().is_none_or(|r| {
        (2..=4).contains(&r.len()) && r.chars().all(|c| c.is_ascii_alphanumeric())
    });
    region && !base.is_empty() && CODES.contains(&format!(" {base} "))
}

/// Byte range of the language code inside a game-relative path.
fn language_span(path: &str) -> Option<(usize, usize)> {
    let name_at = path.rfind('/').map_or(0, |i| i + 1);
    let stem = &path[name_at..path.rfind('.').filter(|i| *i > name_at).unwrap_or(path.len())];
    let stem_end = name_at + stem.len();
    if is_language_code(stem) {
        return Some((name_at, stem_end));
    }
    let mut end = name_at.saturating_sub(1);
    while end > 0 {
        let start = path[..end].rfind('/').map_or(0, |i| i + 1);
        if is_language_code(&path[start..end]) {
            return Some((start, end));
        }
        end = start.saturating_sub(1);
    }
    // Suffixes such as `strings_en` or `strings-en_US`; the longest code wins.
    stem.match_indices(['_', '-', '.'])
        .map(|(at, _)| name_at + at + 1)
        .find(|start| is_language_code(&path[*start..stem_end]))
        .map(|start| (start, stem_end))
}

fn replace_language(path: &str, target: &str) -> String {
    match language_span(path) {
        Some((start, end)) => format!("{}{target}{}", &path[..start], &path[end..]),
        None => {
            let dot = path.rfind('.').unwrap_or(path.len());
            format!("{}_{target}{}", &path[..dot], &path[dot..])
        }
    }
}

fn file_table_languages(path: &Path) -> Vec<String> {
    let table = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv"));
    let raw = if table { fs::read(path).unwrap_or_default() } else { Vec::new() };
    text::table_languages(&String::from_utf8_lossy(&raw))
}

fn scan_loose(root: &Path) -> Vec<Language> {
    const TEXT_FOLDERS: [&str; 14] = [
        "lang", "langs", "language", "languages", "loc", "locale", "locales", "localization",
        "localisation", "i18n", "text", "texts", "strings", "translations",
    ];
    const SKIP: [&str; 14] = [
        "node_modules", "backup", "cache", "logs", "saved", "shaders", "audio", "music", "sounds",
        "video", "videos", "textures", "models", "engine",
    ];
    let files = walk(root, 5, &SKIP)
        .into_iter()
        .filter(|(rel, path, size)| {
            let ext = extension(rel);
            let lower = rel.to_lowercase();
            let (folders, _) = lower.rsplit_once('/').unwrap_or_default();
            *size <= MAX_TEXT_BYTES
                && text::EXTENSIONS.contains(&ext.as_str())
                && (matches!(ext.as_str(), "po" | "lang")
                    || folders.split('/').any(|f| TEXT_FOLDERS.contains(&f))
                    || language_span(rel).is_some()
                    || !file_table_languages(path).is_empty())
        })
        .take(MAX_TEXT_FILES)
        .flat_map(|(rel, path, _)| {
            let columns = file_table_languages(&path);
            let codes = if columns.is_empty() {
                vec![language_span(&rel).map_or("default".to_owned(), |(s, e)| rel[s..e].to_owned())]
            } else {
                columns
            };
            codes.into_iter().map(move |code| (code, rel.clone()))
        })
        .collect();
    group(files)
}

pub(crate) fn fs_bytes(root: &Path, file: &str) -> Result<Vec<u8>, String> {
    fs::read(root.join(file)).map_err(|e| format!("{file}: {e}"))
}

/// Opens each archive once even when several texts come from it.
struct Source<'a> {
    root: &'a Path,
    paks: HashMap<String, PakReader>,
    unity: HashMap<String, HashMap<String, String>>,
}

impl<'a> Source<'a> {
    fn new(root: &'a Path) -> Self {
        Self { root, paks: HashMap::new(), unity: HashMap::new() }
    }
    fn read(&mut self, file: &str) -> Result<Vec<u8>, String> {
        let Some((archive, inner)) = file.split_once("::") else {
            return fs_bytes(self.root, file);
        };
        let path = self.root.join(archive);
        match extension(archive).as_str() {
            "pak" => {
                if !self.paks.contains_key(archive) {
                    self.paks.insert(archive.to_owned(), PakReader::open(&path)?);
                }
                self.paks.get_mut(archive).ok_or("pak is not open")?.read(inner)
            }
            "pck" => pck::read(&path, inner),
            _ => {
                if !self.unity.contains_key(archive) {
                    self.unity.insert(archive.to_owned(), unity::read_texts(&path)?.into_iter().collect());
                }
                let text = self.unity[archive].get(inner).ok_or("text asset is missing")?;
                Ok(text.clone().into_bytes())
            }
        }
    }
}

/// Visit every line of a file and return it with the replacements. `target` is
/// the language column to write in tables.
fn convert(
    engine: Engine, file: &str, raw: &[u8], source: &str, target: &str,
    who: &mut HashMap<String, String>,
    visit: &mut dyn FnMut(&str, &str) -> Option<String>,
) -> Result<Vec<u8>, String> {
    if engine == Engine::RpgMaker {
        return rpgmaker::transform(file, raw, who, visit);
    }
    let packed = file.split_once("::").filter(|_| engine == Engine::Unity);
    let format = match packed {
        Some(_) => text::sniff(&String::from_utf8_lossy(raw)).ok_or("unknown text format")?.to_owned(),
        None => extension(file),
    };
    if in_table(&format, raw, source) {
        return text::table(raw, source, target, visit);
    }
    text::transform(&format, raw, visit)
}

fn in_table(format: &str, raw: &[u8], language: &str) -> bool {
    format == "csv" && text::table_languages(&String::from_utf8_lossy(raw)).iter().any(|l| l == language)
}

fn files_of<'a>(scan: &'a GameScan, code: &str) -> Result<&'a [String], String> {
    scan.languages
        .iter()
        .find(|l| l.code == code)
        .map(|l| l.files.as_slice())
        .ok_or_else(|| format!("language not found in this game: {code}"))
}

pub fn extract(scan: &GameScan, language: &str) -> Result<Vec<Line>, String> {
    extract_report(scan, language).map(|(lines, _)| lines)
}

/// Like [`extract`], and also returns `file: reason` for every file that could
/// not be read, so the user learns the text is incomplete.
pub fn extract_report(scan: &GameScan, language: &str) -> Result<(Vec<Line>, Vec<String>), String> {
    let mut source = Source::new(&scan.root);
    let mut lines = Vec::new();
    let mut skipped = Vec::new();
    // Ren'Py tags are often defined in a script with no text of its own.
    let mut tags = HashMap::new();
    if scan.engine == Engine::RenPy {
        for (rel, path, _) in walk(&scan.root, 6, &["tl", "saved", "logs", "backup"]) {
            if rel.starts_with("game/") && extension(&rel) == "rpy" {
                if let Ok(raw) = fs::read(path) {
                    renpy::defines(&raw, &mut tags);
                }
            }
        }
    }
    let actors = if scan.engine == Engine::RpgMaker {
        rpgmaker::data_folder(&scan.root)
            .and_then(|data| fs::read(scan.root.join(data).join("Actors.json")).ok())
            .and_then(|raw| serde_json::from_slice(raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw)).ok())
            .unwrap_or_default()
    } else {
        serde_json::Value::Null
    };
    for file in files_of(scan, language)? {
        let mut found: Vec<(String, String)> = Vec::new();
        let mut who: HashMap<String, String> = HashMap::new();
        let result = source.read(file).and_then(|raw| match extension(file).as_str() {
            "locres" => {
                let table = locres::LocRes::parse(&raw)?;
                found.extend(table.lines().map(|(k, t)| (k.to_owned(), t.to_owned())));
                Ok(())
            }
            "rpy" => {
                for (key, text, tag) in renpy::spoken_lines(&raw) {
                    let name = tag.strip_prefix('"').or_else(|| tags.get(&tag).map(String::as_str));
                    // The first use of a text is the one kept below.
                    who.entry(key.clone()).or_insert_with(|| name.unwrap_or_default().to_owned());
                    found.push((key, text));
                }
                Ok(())
            }
            _ => convert(scan.engine, file, &raw, language, language, &mut who, &mut |k, t| {
                found.push((k.to_owned(), t.to_owned()));
                None
            })
            .map(|_| ()),
        });
        // One unreadable file must not hide the rest of the game's text.
        if let Err(error) = result {
            skipped.push(format!("{file}: {error}"));
            continue;
        }
        let mut seen = std::collections::HashSet::new();
        lines.extend(
            found
                .into_iter()
                .filter(|(key, text)| !text.trim().is_empty() && seen.insert(key.clone()))
                .map(|(key, source)| {
                    let name = who.get(&key).map(String::as_str).unwrap_or_default();
                    let character = if scan.engine == Engine::RpgMaker { rpgmaker::speaker_name(name, &actors) } else { name.to_owned() };
                    Line { file: file.clone(), key, source, character }
                }),
        );
    }
    if lines.is_empty() {
        return Err(skipped.pop().unwrap_or_else(|| "no text was found".into()));
    }
    Ok((lines, skipped))
}

/// Shape a translation for games that cannot do it themselves.
fn prepare(scan: &GameScan, options: &BuildOptions, file: &str, key: &str, text: &str) -> String {
    let Some(width) = options.shape_width else { return text.to_owned() };
    let packed = file.split_once("::").filter(|_| scan.engine == Engine::Unity);
    let Some((_, name)) = packed.filter(|_| scan.detail == silksong::NAME) else { return shape_blocks(text, width) };
    let sheet = name.split_once('_').map_or(name, |(_, s)| s);
    let (most, right) = silksong::layout_of(sheet, key);
    let shaped = shape_blocks(text, width.min(most)).replace('\n', "<br>");
    // Lines with no Arabic (names kept in English) stay where the game puts them.
    if right && shaped != text { format!("<align=right>{shaped}</align>") } else { shaped }
}

/// Shape the text between line and page breaks on its own: reordering across a
/// break would swap the pages or lines around it.
fn shape_blocks(text: &str, width: usize) -> String {
    let (mut out, mut from, mut at) = (String::new(), 0, 0);
    while at < text.len() {
        let rest = &text[at..];
        let tag = rest.strip_prefix('<').and_then(|r| r.find('>').map(|end| (&r[..end], end + 2)));
        let len = if rest.starts_with('\n') {
            1
        } else if let Some((_, len)) = tag.filter(|(tag, _)| matches!(tag.split('=').next(), Some("br" | "br/" | "page" | "hpage"))) {
            len
        } else {
            at += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        out.push_str(&game_text(&text[from..at], width));
        out.push_str(&text[at..at + len]);
        at += len;
        from = at;
    }
    out.push_str(&game_text(&text[from..], width));
    out
}

/// Engines such as Godot take a catalogue's locale from its header, not its name.
fn set_po_language(bytes: Vec<u8>, target: &str) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(&bytes) else { return bytes };
    let mut in_header = true;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        in_header &= !line.trim().is_empty();
        if in_header && line.trim_start().starts_with("\"Language:") {
            let end = &line[line.trim_end_matches(['\r', '\n']).len()..];
            out.push_str(&format!("\"Language: {}\\n\"{end}", target.replace('-', "_")));
        } else {
            out.push_str(line);
        }
    }
    out.into_bytes()
}

/// Whether the replaced language has its own copy of this source file.
fn has_twin(file: &str, target: &str, replaced: &[String]) -> bool {
    let twin = match file.split_once("::") {
        Some((archive, inner)) => match asset_language(inner).or_else(|| language_span(inner)) {
            Some((start, end)) => format!("{archive}::{}{target}{}", &inner[..start], &inner[end..]),
            None => file.to_owned(),
        },
        None => replace_language(file, target),
    };
    // Unreal culture folders are not named like Unity assets.
    let culture = unreal_language(file).map(|code| file.replacen(&format!("/{code}/"), &format!("/{target}/"), 1));
    replaced.iter().any(|known| *known == twin || Some(known) == culture.as_ref())
}

/// Build the translated game files in memory.
pub fn build(
    scan: &GameScan,
    options: &BuildOptions,
    translations: &Translations,
) -> Result<Vec<OutputFile>, String> {
    let target = options.target_lang.trim();
    if target.is_empty() || !target.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("target language must be a code such as ar or ru-RU".into());
    }
    let mut by_file: HashMap<&str, HashMap<&str, String>> = HashMap::new();
    for ((file, key), text) in translations.iter().filter(|(_, text)| !text.trim().is_empty()) {
        by_file.entry(file).or_default().insert(key, prepare(scan, options, file, key, text));
    }
    if scan.engine == Engine::RenPy {
        let texts: BTreeMap<&str, String> = by_file.into_values().flatten().collect();
        return renpy::build(&scan.root, target, &texts, options.font);
    }
    let mut source = Source::new(&scan.root);
    let mut outputs = Vec::new();
    let mut packed: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut pak_home: Option<String> = None;
    let mut mounts = Vec::new();
    let mut edits: BTreeMap<&str, HashMap<String, Vec<u8>>> = BTreeMap::new();
    // Replacing a shipped language: files with no translated line must show the
    // source text there too, not the replaced language.
    let replaced: &[String] = if target != options.source_lang { files_of(scan, target).unwrap_or_default() } else { &[] };
    let silksong = scan.detail == silksong::NAME;
    let none = HashMap::new();
    let mut translated = false;
    for file in files_of(scan, options.source_lang)? {
        let found = by_file.get(file.as_str());
        translated |= found.is_some();
        // The language's name in the settings menu.
        let title = (silksong && target != options.source_lang && file.ends_with("_MainMenu"))
            .then(|| found.cloned().unwrap_or_default())
            .map(|mut lines| { lines.entry("LANG_CURRENT").or_insert_with(|| "Arabic".to_owned()); lines });
        let updates = match (&title, found) {
            (Some(lines), _) => lines,
            (None, Some(lines)) => lines,
            (None, None) if has_twin(file, target, replaced) => &none,
            (None, None) => continue,
        };
        let raw = source.read(file)?;
        let mut bytes = match extension(file).as_str() {
            "locres" => locres::LocRes::parse(&raw)?.rebuild(updates),
            _ => convert(scan.engine, file, &raw, options.source_lang, target, &mut HashMap::new(), &mut |key, _| updates.get(key).cloned())?,
        };
        let whole_table = in_table("csv", &raw, options.source_lang);
        if target != options.source_lang && target != "default" && (extension(file) == "po" || text::sniff(&String::from_utf8_lossy(&raw)) == Some("po")) {
            bytes = set_po_language(bytes, target);
        }
        if let Some((archive, inner)) = file.split_once("::").filter(|_| scan.engine != Engine::Unreal) {
            let span = if scan.engine == Engine::Unity { asset_language(inner) } else { language_span(inner) };
            let name = match span {
                Some((start, end)) if !whole_table => format!("{}{target}{}", &inner[..start], &inner[end..]),
                _ => inner.to_owned(),
            };
            edits.entry(archive).or_default().insert(name, bytes);
        } else if let Some((pak, inner)) = file.split_once("::") {
            let folder = pak.rsplit_once('/').map_or("", |(folder, _)| folder);
            // The shallowest pak folder is the game's own `Paks`.
            let depth = |f: &str| f.matches('/').count();
            if pak_home.as_deref().is_none_or(|home| depth(folder) < depth(home)) {
                pak_home = Some(folder.to_owned());
            }
            let mount = source.paks[pak].mount_point.clone();
            let mut parts: Vec<&str> = inner.split('/').collect();
            let culture = parts.len().checked_sub(2).ok_or("unexpected locres path")?;
            parts[culture] = target;
            packed.insert(virtual_path(&mount, &parts.join("/")), bytes);
            mounts.push(virtual_path(&mount, ""));
        } else {
            let path = if scan.engine == Engine::Unreal {
                let (folder, name) = file.rsplit_once('/').ok_or("unexpected locres path")?;
                let (parent, _) = folder.rsplit_once('/').ok_or("unexpected locres path")?;
                format!("{parent}/{target}/{name}")
            } else if whole_table
                || scan.engine == Engine::RpgMaker
                // A game that takes no new language would never load `name_default.json`.
                || (!scan.new_language && language_span(file).is_none())
            {
                file.clone()
            } else {
                replace_language(file, target)
            };
            let original = fs::read(scan.root.join(&path)).ok();
            outputs.push(OutputFile { path, original, bytes });
        }
    }
    if let Some(folder) = pak_home {
        if let Some(font) = options.font {
            for (mount, path) in compact_fonts(&scan.root.join(&folder)) {
                packed.insert(virtual_path(&mount, &path), font.to_vec());
                mounts.push(virtual_path(&mount, ""));
            }
        }
        let mount = common_folder(mounts.iter());
        let packed: BTreeMap<String, Vec<u8>> =
            packed.into_iter().map(|(path, bytes)| (path[mount.len()..].to_owned(), bytes)).collect();
        outputs.push(OutputFile {
            path: format!("{folder}/~mods/{MOD_PAK}").trim_start_matches('/').to_owned(),
            original: None,
            bytes: write_pak(&packed, &mount),
        });
    }
    for (archive, texts) in edits {
        let original = fs_bytes(&scan.root, archive)?;
        let bytes = if scan.engine == Engine::Unity {
            let texts = texts.into_iter().map(|(name, raw)| (name, String::from_utf8_lossy(&raw).into_owned())).collect();
            unity::rewrite(&original, &texts)?
        } else {
            pck::rewrite(&original, &texts)?
        };
        outputs.push(OutputFile { path: archive.to_owned(), original: Some(original), bytes });
    }
    if outputs.is_empty() || !translated {
        return Err("there are no translated lines to build".into());
    }
    if let Some(font) = options.font {
        if scan.engine == Engine::RpgMaker {
            rpgmaker::add_font(&scan.root, font, &mut outputs)?;
        } else if scan.detail == silksong::NAME {
            let (bundle, prefix) = silksong::font_bundle(target)
                .ok_or("only RU, KO, JA and ZH have their own font in this game; choose one of them to replace")?;
            let data = outputs[0].path.split('/').next().unwrap_or_default();
            let path = format!("{data}/{bundle}");
            let original = fs_bytes(&scan.root, &path)?;
            let bytes = silksong::add_font(&original, prefix, font)?;
            outputs.push(OutputFile { path, original: Some(original), bytes });
        }
    }
    Ok(outputs)
}

/// Latin UI fonts small enough to be safely replaced; large ones are the
/// engine's CJK and fallback fonts.
fn compact_fonts(paks: &Path) -> Vec<(String, String)> {
    const KEEP: [&str; 14] = [
        "arialuni", "droidsans", "mxianghehei", "seolsans", "tazugane", "notosans", "notonaskh", "fallback",
        // Button prompts and icons drawn as glyphs.
        "icon", "button", "glyph", "symbol", "controller", "keyboard",
    ];
    let Ok(items) = fs::read_dir(paks) else { return Vec::new() };
    items
        .flatten()
        .map(|i| i.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak")))
        .filter_map(|p| PakReader::open(&p).ok())
        .flat_map(|pak| {
            let mount = pak.mount_point;
            pak.entries.into_iter().map(move |(path, entry)| (mount.clone(), path, entry))
        })
        .filter(|(_, path, entry)| {
            let lower = path.to_lowercase();
            lower.ends_with(".ufont")
                && !lower.starts_with("engine/")
                && !KEEP.iter().any(|k| lower.contains(k))
                && (10_000..=1_500_000).contains(&entry.uncompressed_size)
        })
        .map(|(mount, path, _)| (mount, path))
        .collect()
}

/// Pair finished translated files with the game's originals, for engines whose
/// patching happens in an external tool.
pub fn outputs_from_files(
    game: &Path,
    originals: Option<&Path>,
    translated: &[PathBuf],
) -> Result<Vec<OutputFile>, String> {
    let root = resolve_game_root(game);
    let files = walk(&root, 12, &["backup"]);
    let mut outputs = Vec::new();
    for path in translated {
        let name = path.file_name().ok_or("choose files, not folders")?.to_string_lossy().into_owned();
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let relative = match path.strip_prefix(&root) {
            Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
            Err(_) => {
                let mut matches = files.iter().filter(|(rel, ..)| {
                    rel.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case(&name))
                });
                match (matches.next(), matches.next()) {
                    (Some((rel, ..)), None) => rel.clone(),
                    (None, _) => return Err(format!("the game has no file named {name}")),
                    _ => return Err(format!("several game files are named {name}")),
                }
            }
        };
        let backup = originals.and_then(|dir| {
            fs::read(dir.join(&relative)).or_else(|_| fs::read(dir.join(&name))).ok()
        });
        // Only mod folders are certainly additions; anything else already in the
        // game needs its original, or the pack would carry the game's own asset.
        let added = relative.split('/').any(|part| part.eq_ignore_ascii_case("~mods"))
            || relative.to_lowercase().starts_with("game/tl/");
        let original = match backup {
            Some(bytes) => Some(bytes),
            None if path.starts_with(&root) && added => None,
            None if path.starts_with(&root) => {
                return Err(format!("{name} is inside the game folder; choose the folder that holds its original copy"));
            }
            None => Some(fs::read(root.join(&relative)).map_err(|e| e.to_string())?),
        };
        if original.as_deref() == Some(&bytes) {
            return Err(format!("{name} is identical to the original; choose the originals folder"));
        }
        outputs.push(OutputFile { path: relative, original, bytes });
    }
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("gtl-adapters-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn translate(lines: &[Line], key: &str, text: &str) -> Translations {
        let line = lines.iter().find(|l| l.key == key).unwrap();
        Translations::from([((line.file.clone(), line.key.clone()), text.to_owned())])
    }

    #[test]
    fn language_codes_are_found_and_replaced_in_paths() {
        for (path, target, expected) in [
            ("data/texts/en_US.lang", "ar", "data/texts/ar.lang"),
            ("loc/en/menu.json", "ar", "loc/ar/menu.json"),
            ("text/strings_en.csv", "ru", "text/strings_ru.csv"),
            ("text/strings-en_US.csv", "ar", "text/strings-ar.csv"),
            ("text/story.json", "ar", "text/story_ar.json"),
        ] {
            assert_eq!(replace_language(path, target), expected);
        }
        assert!(language_span("data/config.json").is_none());
    }

    #[test]
    fn loose_game_builds_a_new_language_without_touching_the_game() {
        let root = temp("loose");
        fs::create_dir_all(root.join("texts")).unwrap();
        fs::write(root.join("texts/en_US.lang"), "a=Play\nb=Quit\n").unwrap();
        fs::write(root.join("texts/fr_FR.lang"), "a=Jouer\nb=Quitter\n").unwrap();
        let scan = scan(&root).unwrap();
        assert_eq!((scan.engine, scan.languages[0].code.as_str()), (Engine::LooseText, "en_US"));
        let lines = extract(&scan, "en_US").unwrap();
        let map = translate(&lines, "a", "العب");
        let new = BuildOptions { source_lang: "en_US", target_lang: "ar", ..Default::default() };
        let out = build(&scan, &new, &map).unwrap();
        assert_eq!((out[0].path.as_str(), &out[0].original), ("texts/ar.lang", &None));
        assert_eq!(out[0].bytes, "a=العب\nb=Quit\n".as_bytes());
        assert!(!root.join("texts/ar.lang").exists());
        let slot = BuildOptions { target_lang: "fr_FR", ..new.clone() };
        assert_eq!(build(&scan, &slot, &map).unwrap()[0].original.as_deref(), Some(&b"a=Jouer\nb=Quitter\n"[..]));
        assert!(build(&scan, &BuildOptions { target_lang: "../x", ..new }, &map).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unreal_text_is_read_from_a_pak_and_shipped_as_a_mod_pak() {
        let root = temp("unreal");
        let paks = root.join("G/Content/Paks");
        fs::create_dir_all(&paks).unwrap();
        let table = locres::sample(&[("k1", "Jump"), ("k2", "Run")]);
        let inner = "G/Content/Localization/G/en/G.locres".to_owned();
        let font = ("G/Content/Fonts/Ui.ufont".to_owned(), vec![1u8; 20_000]);
        let archive = write_pak(&BTreeMap::from([(inner, table), font]), "../../../");
        fs::write(paks.join("main.pak"), archive).unwrap();
        let scan = scan(&root).unwrap();
        assert_eq!(scan.engine, Engine::Unreal);
        let lines = extract(&scan, "en").unwrap();
        assert_eq!(lines.len(), 2);
        let options = BuildOptions { source_lang: "en", target_lang: "ru-RU", font: Some(b"FONT"), ..Default::default() };
        let out = build(&scan, &options, &translate(&lines, "k1", "اقفز")).unwrap();
        assert_eq!(out[0].path, "G/Content/Paks/~mods/ArabicLocalization_P.pak");
        let built = root.join("built.pak");
        fs::write(&built, &out[0].bytes).unwrap();
        let mut pak = PakReader::open(&built).unwrap();
        assert_eq!(pak.read("G/Content/Fonts/Ui.ufont").unwrap(), b"FONT");
        let raw = pak.read("G/Content/Localization/G/ru-RU/G.locres").unwrap();
        let table = locres::LocRes::parse(&raw).unwrap();
        assert_eq!(table.lines().collect::<Vec<_>>(), [("k1", "اقفز"), ("k2", "Run")]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finished_files_are_matched_to_the_game_by_name() {
        let root = temp("finished");
        fs::create_dir_all(root.join("game/Data")).unwrap();
        fs::create_dir_all(root.join("built")).unwrap();
        fs::write(root.join("game/Data/res.assets"), "original").unwrap();
        fs::write(root.join("built/res.assets"), "translated").unwrap();
        let out = outputs_from_files(&root.join("game"), None, &[root.join("built/res.assets")]).unwrap();
        assert_eq!(out[0].path, "Data/res.assets");
        assert_eq!(out[0].original.as_deref(), Some(&b"original"[..]));
        assert!(outputs_from_files(&root.join("game"), None, &[root.join("built/none.x")]).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    fn write(root: &Path, files: &[(&str, &[u8])]) {
        for (path, content) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
    }

    /// Install the outputs into the test game and read it again.
    fn install(root: &Path, outputs: &[OutputFile]) {
        for output in outputs {
            assert_eq!(output.original, fs::read(root.join(&output.path)).ok(), "{}", output.path);
            write(root, &[(&output.path, &output.bytes)]);
        }
    }

    fn texts(root: &Path, language: &str) -> Vec<String> {
        extract(&scan(root).unwrap(), language).unwrap().into_iter().map(|l| l.source).collect()
    }

    #[test]
    fn unity_replaces_one_language_and_keeps_the_others() {
        let root = temp("unity");
        let table = "key,en,fr\nk1,Hi there,Salut\n";
        let assets = unity::sample(22, &[
            ("EN_Menu", "<r><e name=\"A\">New game</e><e name=\"B\">Quit</e></r>"),
            ("RU_Menu", "<r><e name=\"A\">Новая игра</e></r>"),
            ("sprites", "{\"frame\":\"a_b\"}"),
        ]);
        write(&root, &[
            ("Game_Data/globalgamemanagers", b""),
            ("Game_Data/resources.assets", &assets),
            ("Game_Data/sharedassets0.assets", &unity::sample(21, &[("dialog", table)])),
            ("Game_Data/StreamingAssets/lang/en.json", b"{\"x\":\"Loose text\"}"),
        ]);
        let found = scan(&root).unwrap();
        assert_eq!((found.engine, found.new_language, found.shape), (Engine::Unity, false, true));
        let codes: Vec<_> = found.languages.iter().map(|l| (l.code.as_str(), l.files.len())).collect();
        assert_eq!(codes, [("EN", 1), ("en", 2), ("RU", 1), ("fr", 1)]);
        let lines = extract(&found, "EN").unwrap();
        let map = translate(&lines, "A", "لعبة جديدة");
        let options = BuildOptions { source_lang: "EN", target_lang: "RU", ..Default::default() };
        install(&root, &build(&found, &options, &map).unwrap());
        assert_eq!(texts(&root, "RU"), ["لعبة جديدة", "Quit"]);
        assert_eq!(texts(&root, "EN"), ["New game", "Quit"]);
        let map = translate(&extract(&found, "en").unwrap(), "k1", "أهلاً");
        let options = BuildOptions { source_lang: "en", target_lang: "fr", ..Default::default() };
        install(&root, &build(&found, &options, &map).unwrap());
        assert_eq!(texts(&root, "fr"), ["أهلاً"]);
        assert!(build(&found, &BuildOptions { source_lang: "EN", target_lang: "KO", ..Default::default() }, &translate(&lines, "A", "x")).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rpg_maker_edits_its_data_files_and_font() {
        let root = temp("rpg");
        write(&root, &[
            ("www/data/MapInfos.json", b"[]"),
            ("www/data/System.json", br#"{"gameTitle":"Quest","terms":{"basic":["Level"],"messages":{"a":"%1 won!"}},"version":1.0}"#),
            ("www/data/Items.json", br#"[null,{"id":1,"name":"Potion","price":50}]"#),
            ("www/data/Map001.json", br#"{"displayName":"Town","events":[null,{"id":3,"pages":[{"list":[{"code":401,"parameters":["Hello"]},{"code":102,"parameters":[["Yes","No"],0]},{"code":355,"parameters":["script"]}]}]}]}"#),
            ("www/fonts/gamefont.css", b"@font-face { src: url(\"old.ttf\"); }"),
        ]);
        let found = scan(&root).unwrap();
        assert_eq!(found.engine, Engine::RpgMaker);
        let lines = extract(&found, "default").unwrap();
        let keys: Vec<_> = lines.iter().map(|l| l.key.as_str()).collect();
        assert_eq!(keys, ["id_1.name", "displayName", "ev_3.p_0.cmd_0", "ev_3.p_0.cmd_1.choice_0", "ev_3.p_0.cmd_1.choice_1",
            "gameTitle", "terms.basic.0", "terms.messages.a"]);
        let options = BuildOptions { source_lang: "default", target_lang: "default", font: Some(b"FONT"), ..Default::default() };
        install(&root, &build(&found, &options, &translate(&lines, "ev_3.p_0.cmd_1.choice_1", "لا")).unwrap());
        assert_eq!(texts(&root, "default")[4], "لا");
        assert_eq!(fs::read(root.join("www/fonts/gamefont.css")).unwrap(), b"@font-face { src: url(\"arabic_lab.ttf\"); }");
        assert_eq!(fs::read(root.join("www/fonts/arabic_lab.ttf")).unwrap(), b"FONT");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn renpy_gets_a_new_language_next_to_the_scripts() {
        let root = temp("renpy");
        write(&root, &[
            ("renpy/x.txt", b""),
            ("game/script.rpy", b"label start:\n    e \"Hi \\\"you\\\"\"\n    \"Bye\"\n    e \"Bye\"\n"),
            ("game/tl/russian/script.rpy", "translate russian strings:\n    old \"Bye\"\n    new \"Пока\"\n".as_bytes()),
        ]);
        let found = scan(&root).unwrap();
        let codes: Vec<_> = found.languages.iter().map(|l| l.code.as_str()).collect();
        assert_eq!((found.engine, codes), (Engine::RenPy, vec!["source", "russian"]));
        let lines = extract(&found, "source").unwrap();
        assert_eq!(lines.len(), 2);
        let options = BuildOptions { source_lang: "source", target_lang: "arabic", font: Some(b"F"), ..Default::default() };
        let map = translate(&lines, "Hi \"you\"", "أهلاً \"بك\"");
        install(&root, &build(&found, &options, &map).unwrap());
        assert_eq!(texts(&root, "arabic"), ["أهلاً \"بك\""]);
        // Building again over our own files works; replacing a shipped translation does not.
        assert!(build(&found, &options, &map).is_ok());
        assert!(build(&found, &BuildOptions { target_lang: "russian", ..options }, &map).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn godot_text_is_replaced_inside_the_archive() {
        let root = temp("godot");
        let po = |text: &str| format!("msgid \"\"\nmsgstr \"\"\n\nmsgid \"HI\"\nmsgstr \"{text}\"\n");
        let archive = pck::sample(2, &[("res://lang/en.po", &po("Hello")), ("res://lang/ru.po", &po("Привет"))]);
        write(&root, &[("game.pck", &archive)]);
        let found = scan(&root).unwrap();
        assert_eq!((found.engine, found.target.as_str(), found.new_language), (Engine::Godot, "ru", false));
        let map = translate(&extract(&found, "en").unwrap(), "HI", "أهلاً");
        let options = BuildOptions { source_lang: "en", target_lang: "ru", ..Default::default() };
        install(&root, &build(&found, &options, &map).unwrap());
        assert_eq!((texts(&root, "ru"), texts(&root, "en")), (vec!["أهلاً".to_owned()], vec!["Hello".to_owned()]));
        write(&root, &[("text/strings.csv", b"keys,en\nHI,Hello\n")]);
        let loose = scan(&root).unwrap();
        assert_eq!((loose.languages[0].files[0].as_str(), loose.new_language), ("text/strings.csv", true));
        fs::remove_dir_all(root).unwrap();
    }
}

//! Reads translatable text from an installed game and produces translated
//! files. Nothing here writes into the game folder.
mod discover;
mod locres;
mod pak;
mod text;

pub use discover::{InstalledGame, game_title, installed_games, resolve_game_root};

use game_translation_lab_core::game_text;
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
    /// Game-relative paths; text inside a pak is `pak path::inner path`.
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
}

#[derive(Clone, Debug, Default)]
pub struct BuildOptions<'a> {
    pub source_lang: &'a str,
    /// An existing language slot to replace, or a new code such as `ar`.
    pub target_lang: &'a str,
    /// Join and reorder letters, wrapping at this width, for games without RTL support.
    pub shape_width: Option<usize>,
    /// Replaces the compact UI fonts of Unreal games.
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
    let (languages, pak_note) = scan_unreal(&files);
    if !languages.is_empty() {
        // Unreal menus list only shipped cultures, so replace one of them.
        let target = spare_slot(&languages).unwrap_or_else(|| "ar".into());
        return Ok(GameScan {
            root, engine: Engine::Unreal, detail: String::new(), languages, target, new_language: true, shape: false, fonts: true,
        });
    }
    let languages = scan_loose(&root);
    if !languages.is_empty() {
        return Ok(GameScan {
            root, engine: Engine::LooseText, detail: String::new(), languages, target: "ar".into(), new_language: true, shape: false, fonts: false,
        });
    }
    if let Some(note) = pak_note {
        return Err(format!("Unreal game, but its text could not be read: {note}"));
    }
    if files.iter().any(|(rel, ..)| rel.ends_with("globalgamemanagers") || rel.ends_with("data.unity3d")) {
        return Err("Unity game without loose text files; use \"pack from translated files\"".into());
    }
    Err("no supported translation files were found".into())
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
        .filter(|(rel, ..)| extension(rel) == "locres")
        .filter_map(|(rel, ..)| Some((unreal_language(rel)?, rel.clone())))
        .collect();
    if !loose.is_empty() {
        return (group(loose), None);
    }
    let mut note = None;
    let mut packed = Vec::new();
    for (rel, path, size) in files {
        if extension(rel) == "utoc" {
            note.get_or_insert("it uses IoStore containers".to_owned());
        }
        if extension(rel) != "pak" || *size < 64 {
            continue;
        }
        match PakReader::open(path) {
            Ok(pak) => packed.extend(
                pak.entries
                    .keys()
                    .filter(|p| extension(p) == "locres" && !p.to_lowercase().starts_with("engine/"))
                    .filter_map(|p| Some((unreal_language(p)?, format!("{rel}::{p}")))),
            ),
            Err(error) => note = Some(format!("{rel}: {error}")),
        }
    }
    (group(packed), note)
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
        .filter(|(rel, _, size)| {
            let ext = extension(rel);
            let lower = rel.to_lowercase();
            let (folders, _) = lower.rsplit_once('/').unwrap_or_default();
            *size <= MAX_TEXT_BYTES
                && text::EXTENSIONS.contains(&ext.as_str())
                && (matches!(ext.as_str(), "po" | "lang")
                    || folders.split('/').any(|f| TEXT_FOLDERS.contains(&f))
                    || language_span(rel).is_some())
        })
        .take(MAX_TEXT_FILES)
        .map(|(rel, ..)| {
            let code = language_span(&rel).map_or("default".to_owned(), |(s, e)| rel[s..e].to_owned());
            (code, rel)
        })
        .collect();
    group(files)
}

/// Opens each pak once even when several files come from it.
struct Source<'a> {
    root: &'a Path,
    paks: HashMap<String, PakReader>,
}

impl<'a> Source<'a> {
    fn new(root: &'a Path) -> Self {
        Self { root, paks: HashMap::new() }
    }
    fn read(&mut self, file: &str) -> Result<Vec<u8>, String> {
        let Some((pak, inner)) = file.split_once("::") else {
            return fs::read(self.root.join(file)).map_err(|e| format!("{file}: {e}"));
        };
        if !self.paks.contains_key(pak) {
            self.paks.insert(pak.to_owned(), PakReader::open(&self.root.join(pak))?);
        }
        self.paks.get_mut(pak).ok_or("pak is not open")?.read(inner)
    }
}

fn files_of<'a>(scan: &'a GameScan, code: &str) -> Result<&'a [String], String> {
    scan.languages
        .iter()
        .find(|l| l.code == code)
        .map(|l| l.files.as_slice())
        .ok_or_else(|| format!("language not found in this game: {code}"))
}

pub fn extract(scan: &GameScan, language: &str) -> Result<Vec<Line>, String> {
    let mut source = Source::new(&scan.root);
    let mut lines = Vec::new();
    let mut last_error = None;
    for file in files_of(scan, language)? {
        let mut found: Vec<(String, String)> = Vec::new();
        let result = source.read(file).and_then(|raw| match extension(file).as_str() {
            "locres" => {
                let table = locres::LocRes::parse(&raw)?;
                found.extend(table.lines().map(|(k, t)| (k.to_owned(), t.to_owned())));
                Ok(())
            }
            ext => text::transform(ext, &raw, &mut |k, t| {
                found.push((k.to_owned(), t.to_owned()));
                None
            })
            .map(|_| ()),
        });
        // One unreadable file must not hide the rest of the game's text.
        if let Err(error) = result {
            last_error = Some(format!("{file}: {error}"));
            continue;
        }
        let mut seen = std::collections::HashSet::new();
        lines.extend(
            found
                .into_iter()
                .filter(|(key, text)| !text.trim().is_empty() && seen.insert(key.clone()))
                .map(|(key, source)| Line { file: file.clone(), key, source }),
        );
    }
    if lines.is_empty() {
        return Err(last_error.unwrap_or_else(|| "no text was found".into()));
    }
    Ok(lines)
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
        let text = match options.shape_width {
            Some(width) => game_text(text, width),
            None => text.clone(),
        };
        by_file.entry(file).or_default().insert(key, text);
    }
    let mut source = Source::new(&scan.root);
    let mut outputs = Vec::new();
    let mut packed: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut pak_home = None;
    for file in files_of(scan, options.source_lang)? {
        let Some(updates) = by_file.get(file.as_str()) else { continue };
        let raw = source.read(file)?;
        let bytes = match extension(file).as_str() {
            "locres" => locres::LocRes::parse(&raw)?.rebuild(updates),
            ext => text::transform(ext, &raw, &mut |key, _| updates.get(key).cloned())?,
        };
        if let Some((pak, inner)) = file.split_once("::") {
            let folder = pak.rsplit_once('/').map_or("", |(folder, _)| folder);
            pak_home = Some((folder.to_owned(), source.paks[pak].mount_point.clone()));
            let mut parts: Vec<&str> = inner.split('/').collect();
            let culture = parts.len().checked_sub(2).ok_or("unexpected locres path")?;
            parts[culture] = target;
            packed.insert(parts.join("/"), bytes);
        } else {
            let path = if scan.engine == Engine::Unreal {
                let (folder, name) = file.rsplit_once('/').ok_or("unexpected locres path")?;
                let (parent, _) = folder.rsplit_once('/').ok_or("unexpected locres path")?;
                format!("{parent}/{target}/{name}")
            } else {
                replace_language(file, target)
            };
            let original = fs::read(scan.root.join(&path)).ok();
            outputs.push(OutputFile { path, original, bytes });
        }
    }
    if let Some((folder, mount)) = pak_home {
        if let Some(font) = options.font {
            for path in compact_fonts(&scan.root.join(&folder)) {
                packed.insert(path, font.to_vec());
            }
        }
        outputs.push(OutputFile {
            path: format!("{folder}/~mods/{MOD_PAK}").trim_start_matches('/').to_owned(),
            original: None,
            bytes: write_pak(&packed, &mount),
        });
    }
    if outputs.is_empty() {
        return Err("there are no translated lines to build".into());
    }
    Ok(outputs)
}

/// Latin UI fonts small enough to be safely replaced; large ones are the
/// engine's CJK and fallback fonts.
fn compact_fonts(paks: &Path) -> Vec<String> {
    const KEEP: [&str; 8] = [
        "arialuni", "droidsans", "mxianghehei", "seolsans", "tazugane", "notosans", "notonaskh", "fallback",
    ];
    let Ok(items) = fs::read_dir(paks) else { return Vec::new() };
    items
        .flatten()
        .map(|i| i.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak")))
        .filter_map(|p| PakReader::open(&p).ok())
        .flat_map(|pak| pak.entries)
        .filter(|(path, entry)| {
            let lower = path.to_lowercase();
            lower.ends_with(".ufont")
                && !lower.starts_with("engine/")
                && !KEEP.iter().any(|k| lower.contains(k))
                && (10_000..=1_500_000).contains(&entry.uncompressed_size)
        })
        .map(|(path, _)| path)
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
        let original = match backup {
            Some(bytes) => Some(bytes),
            None if path.starts_with(&root) => None,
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
}

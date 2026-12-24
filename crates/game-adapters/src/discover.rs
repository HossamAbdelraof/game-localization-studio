//! Finds installed PC games and the title each store gives them.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledGame {
    pub title: String,
    pub store: &'static str,
    pub path: PathBuf,
}

fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(items) = fs::read_dir(dir) else { return Vec::new() };
    items.flatten().map(|i| i.path()).filter(|p| p.is_dir()).collect()
}

fn folder_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Xbox games keep their files in `Content`.
pub fn resolve_game_root(path: &Path) -> PathBuf {
    let content = path.join("Content");
    if content.join("MicrosoftGame.Config").is_file() { content } else { path.to_path_buf() }
}

pub fn game_title(root: &Path) -> String {
    if let Ok(config) = fs::read_to_string(root.join("MicrosoftGame.Config")) {
        let name = config
            .split_once("DefaultDisplayName=\"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(name, _)| name.replace("&amp;", "&").replace("&apos;", "'"));
        // `ms-resource:` points at a string table instead of holding the title.
        if let Some(name) = name.filter(|n| !n.trim().is_empty() && !n.starts_with("ms-resource")) {
            return name;
        }
    }
    let name = folder_name(root);
    match root.parent() {
        Some(parent) if name.eq_ignore_ascii_case("content") => folder_name(parent),
        _ => name,
    }
}

/// Values of `"key" "value"` lines in Valve's text format.
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('"').skip(1).step_by(2);
            (parts.next()? == key).then(|| parts.next().map(|v| v.replace("\\\\", "\\")))?
        })
        .collect()
}

fn steam_games(steamapps: &Path) -> Vec<InstalledGame> {
    let Ok(items) = fs::read_dir(steamapps) else { return Vec::new() };
    items
        .flatten()
        .filter(|i| i.file_name().to_string_lossy().starts_with("appmanifest_"))
        .filter_map(|i| {
            let text = fs::read_to_string(i.path()).ok()?;
            let path = steamapps.join("common").join(vdf_values(&text, "installdir").pop()?);
            Some(InstalledGame { title: vdf_values(&text, "name").into_iter().next()?, store: "Steam", path })
        })
        .collect()
}

fn epic_games(manifests: &Path) -> Vec<InstalledGame> {
    let Ok(items) = fs::read_dir(manifests) else { return Vec::new() };
    items
        .flatten()
        .filter_map(|i| {
            let value: serde_json::Value = serde_json::from_slice(&fs::read(i.path()).ok()?).ok()?;
            Some(InstalledGame {
                title: value["DisplayName"].as_str()?.to_owned(),
                store: "Epic Games",
                path: value["InstallLocation"].as_str()?.into(),
            })
        })
        .collect()
}

pub fn installed_games() -> Vec<InstalledGame> {
    let drives: Vec<PathBuf> = ('C'..='Z')
        .map(|d| PathBuf::from(format!("{d}:\\")))
        .filter(|d| d.is_dir())
        .collect();
    let mut games = Vec::new();
    let mut steam = BTreeSet::new();
    for drive in &drives {
        for (folder, store) in [
            ("XboxGames", "Xbox"),
            ("GOG Games", "GOG"),
            ("EAGames", "EA App"),
            ("EA Games", "EA App"),
            ("Program Files\\EA Games", "EA App"),
        ] {
            for path in subfolders(&drive.join(folder)) {
                let path = resolve_game_root(&path);
                if !folder_name(&path).eq_ignore_ascii_case("GameSave") {
                    games.push(InstalledGame { title: game_title(&path), store, path });
                }
            }
        }
        for base in ["Program Files (x86)\\Steam", "Program Files\\Steam", "Steam", "SteamLibrary"] {
            let library = drive.join(base);
            if let Ok(text) = fs::read_to_string(library.join("steamapps\\libraryfolders.vdf")) {
                steam.extend(vdf_values(&text, "path").into_iter().map(PathBuf::from));
            }
            steam.insert(library);
        }
    }
    for library in steam {
        games.extend(steam_games(&library.join("steamapps")));
    }
    if let Some(data) = std::env::var_os("ProgramData") {
        games.extend(epic_games(&Path::new(&data).join("Epic\\EpicGamesLauncher\\Data\\Manifests")));
    }
    let mut seen = BTreeSet::new();
    games.retain(|g| {
        g.path.is_dir() && seen.insert(g.path.to_string_lossy().to_lowercase().replace('/', "\\"))
    });
    games.sort_by_key(|g| g.title.to_lowercase());
    games
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_metadata() {
        let acf = "\"AppState\"\n{\n\t\"name\"\t\t\"It Takes Two\"\n\t\"installdir\"\t\t\"ItTakesTwo\"\n}";
        assert_eq!(vdf_values(acf, "name"), ["It Takes Two"]);
        assert_eq!(vdf_values("\"path\"  \"D:\\\\Steam Lib\"", "path"), ["D:\\Steam Lib"]);
    }
}

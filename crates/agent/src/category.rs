//! What kind of text a line is, so names, places and menus can stay untouched.
use crate::Knowledge;
use game_translation_lab_core::has_translatable_text;
use std::collections::HashSet;

/// `(id, translated unless the user says otherwise)`, in display order.
pub const CATEGORIES: [(&str, bool); 8] = [
    ("dialogue", true),
    ("items", true),
    ("menus", false),
    ("names", false),
    ("places", false),
    ("controls", false),
    ("system", false),
    ("technical", false),
];

pub struct Classifier {
    names: HashSet<String>,
    places: HashSet<String>,
}

fn any(text: &str, parts: &[&str]) -> bool {
    parts.iter().any(|p| text.contains(p))
}

/// `LearntBeastMelody`: an identifier, not a sentence.
fn identifier(text: &str) -> bool {
    !text.contains(char::is_whitespace) && text.chars().zip(text.chars().skip(1)).any(|(a, b)| a.is_lowercase() && b.is_uppercase())
}

impl Classifier {
    pub fn new(knowledge: &Knowledge) -> Self {
        let lower = |s: &str| s.trim().to_lowercase();
        Self {
            names: knowledge.characters.iter().flat_map(|c| std::iter::once(&c.name).chain(&c.aliases)).map(|n| lower(n)).collect(),
            places: knowledge.places.iter().filter(|p| p.source != "user").map(|p| lower(&p.name)).collect(),
        }
    }

    /// `file` may end in `::sheet`; `key` may start with `namespace::`.
    pub fn category(&self, file: &str, key: &str, source: &str) -> &'static str {
        let sheet = file.rsplit("::").next().unwrap_or(file);
        let sheet = sheet.rsplit(['/', '\\']).next().unwrap_or(sheet).to_lowercase();
        // Silksong sheets are named `EN_Titles`.
        let sheet = sheet.split_once('_').filter(|(code, _)| code.len() == 2).map_or(sheet.as_str(), |(_, rest)| rest);
        let (space, name) = key.split_once("::").unwrap_or(("", key));
        let (space, name) = (space.to_lowercase(), name.to_lowercase());
        let place = format!("{space} {sheet}");
        let text = source.trim();
        let words = text.split_whitespace().count();
        let sentence = words >= 5 || text.starts_with('-') || text.ends_with(['.', '!', '?', '…', '>']);

        if !has_translatable_text(text) || identifier(text) || any(&place, &["autosave", "deprecated", "debug"]) {
            "technical"
        } else if any(&place, &["credit", "eula", "online", "lobby", "nuts_sage", "network"]) || sheet == "error" {
            "system"
        } else if any(&place, &["mainmenu", "optionsmenu", "pausemenu", "settings", "options", "graphics", "chapterselect", "minigameselect", "messagedialog"])
            || name.starts_with("menu.")
            || name.starts_with("main_menu")
            || name.starts_with("opt_menu")
            || name.starts_with("ui_button")
            // Dotted keys such as `commands.editor.fill` belong to the interface, however long the text.
            || (name.contains('.') && any(&name, &["editor.", "commands.", "screen.", "gui.", "button", "tooltip", "options."]))
        {
            "menus"
        } else if name.starts_with("ctrl_") {
            "controls"
        } else if any(&place, &["map zones", "map_zones", "fast travel", "location"])
            || name.ends_with("_loc")
            || any(&name, &["location", "biome.", "area_name", "zone_name"])
            || self.places.contains(&text.to_lowercase())
        {
            "places"
        } else if sheet == "titles" || self.names.contains(&text.to_lowercase()) || (words <= 4 && !sentence && any(&name, &["speaker", "charname", "character_name", "npc_name"]))
            // Keys that hold a name or a title: `INV_NAME_X`, `X_NAME`, `X_TITLE`, `X_MAIN`.
            || (!sentence && words <= 6 && (name.starts_with("name_") || name.contains("inv_name_")
                || ["_name", "_title", "_main", "_super", "_sub"].iter().any(|s| name.ends_with(s))))
        {
            "names"
        } else if any(&place, &["keyboard", "gamepad", "controller", "input"]) {
            "controls"
        } else if any(&name, &["inv_name", "inv_desc", "item.", "tile.", "entity.", "quest", "lore", "journal", "_desc"])
            || any(sheet, &["quests", "journal", "lore", "tools", "items", "skills", "weapons", "armors", "achievements", "inspect"])
        {
            "items"
        } else if any(&place, &["cs_", "vo_", "_vo_", "dialog", "cutscene", "conversation", "subtitle"]) || sentence {
            "dialogue"
        } else if words <= 3 && (key.len() == 32 || !space.is_empty()) {
            // Short Unreal strings without context are button prompts.
            "controls"
        } else {
            "menus"
        }
    }

    /// Descriptions, journals and tablets: told by the game, not said by a speaker.
    pub(crate) fn narration(file: &str, key: &str) -> bool {
        let sheet = file.rsplit("::").next().unwrap_or(file).to_lowercase();
        let key = key.to_lowercase();
        ["quests", "journal", "lore", "tools", "inspect"].iter().any(|s| sheet.ends_with(s))
            || any(&key, &["inv_desc", "_desc", "journal", "note_"])
    }

    pub fn translated_by_default(&self, file: &str, key: &str, source: &str) -> bool {
        let id = self.category(file, key, source);
        CATEGORIES.iter().any(|(name, on)| *name == id && *on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Character;

    #[test]
    fn lines_are_sorted_into_types() {
        let mut known = Knowledge::default();
        known.confirm(Character { name: "Cody".into(), ..Default::default() });
        let sorter = Classifier::new(&known);
        for (file, key, source, expected) in [
            ("a.assets::EN_Bay", "BAY_01", "To reel!.. To catch!..", "dialogue"),
            ("a.assets::EN_Titles", "WISP_MAIN", "Wisp", "names"),
            ("a.assets::EN_Map Zones", "BONE", "Bonegrave", "places"),
            ("a.assets::EN_MainMenu", "PLAY", "Start Game", "menus"),
            ("a.assets::EN_AutoSaveNames", "X", "SavedBellhart", "technical"),
            ("a.assets::EN_UI", "INV_NAME_PIECE", "Silk Spool", "names"),
            ("a.assets::EN_UI", "CTRL_GIVE", "Give", "controls"),
            ("a.assets::EN_UI", "INV_DESC_BERRY", "Sweet fruit that grows in moist places.", "items"),
            ("g.locres", "CS_Shed::Line_1", "- Come on, May.", "dialogue"),
            ("g.locres", "UHazeGameSettings::Fps", "120 FPS", "menus"),
            ("g.locres", "FDF407FD4E6B4C81D8F4FF89B56F1E3B", "Boost", "controls"),
            ("g.locres", "Names::Speaker_1", "Cody", "names"),
            ("t/en_US.lang", "biome.plains.name", "Plains", "places"),
            ("t/en_US.lang", "tile.heat.name", "Heat Block", "items"),
            ("t/en_US.lang", "commands.editor.fill", "Fills the selected area with blocks.", "menus"),
        ] {
            assert_eq!(sorter.category(file, key, source), expected, "{file} {key}");
        }
        assert!(sorter.translated_by_default("g.locres", "CS_A::L", "Run!"));
        assert!(!sorter.translated_by_default("a::EN_Map Zones", "B", "Bonegrave"));
    }
}

//! RPG Maker MV and MZ: the game's own `data/*.json`, edited in place.
use crate::fs_bytes;
use game_translation_pack::OutputFile;
use serde_json::Value;
use std::{collections::HashMap, path::Path};

const DATABASE: [&str; 7] =
    ["Actors.json", "Classes.json", "Items.json", "Skills.json", "Weapons.json", "Armors.json", "Enemies.json"];
const FONT: &str = "arabic_lab.ttf";

type Visit<'a> = dyn FnMut(&str, &str) -> Option<String> + 'a;

/// Game-relative data folder.
pub(crate) fn data_folder(root: &Path) -> Option<&'static str> {
    ["data", "www/data"].into_iter().find(|dir| root.join(dir).join("MapInfos.json").is_file())
}

pub(crate) fn has_text(name: &str) -> bool {
    let map = name.strip_prefix("Map").and_then(|n| n.strip_suffix(".json"));
    DATABASE.contains(&name)
        || matches!(name, "System.json" | "States.json" | "Troops.json" | "CommonEvents.json")
        || map.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

fn edit(value: Option<&mut Value>, key: &str, visit: &mut Visit) {
    if let Some(Value::String(text)) = value {
        if let Some(new) = visit(key, text) {
            *text = new;
        }
    }
}

fn items<'a>(value: Option<&'a mut Value>) -> impl Iterator<Item = (usize, &'a mut Value)> {
    value.and_then(Value::as_array_mut).into_iter().flatten().enumerate()
}

/// `who` receives the message header's speaker for each dialogue key under it.
fn commands(list: Option<&mut Value>, prefix: &str, who: &mut HashMap<String, String>, visit: &mut Visit) {
    let mut speaker = String::new();
    for (index, command) in items(list) {
        let key = format!("{prefix}.cmd_{index}");
        let code = command["code"].as_u64();
        if code != Some(401) {
            speaker = command["parameters"][4].as_str().filter(|_| code == Some(101)).unwrap_or_default().to_owned();
        }
        match code {
            // Dialogue and scrolling text.
            Some(401 | 405) => {
                if !speaker.is_empty() {
                    who.insert(key.clone(), speaker.clone());
                }
                edit(command.pointer_mut("/parameters/0"), &key, visit);
            }
            Some(102) => {
                for (choice, text) in items(command.pointer_mut("/parameters/0")) {
                    edit(Some(text), &format!("{key}.choice_{choice}"), visit);
                }
            }
            // MZ keeps the speaker's name in the message header.
            Some(101) => edit(command.pointer_mut("/parameters/4"), &format!("{key}.name"), visit),
            _ => {}
        }
    }
}

fn pages(event: &mut Value, prefix: &str, who: &mut HashMap<String, String>, visit: &mut Visit) {
    for (index, page) in items(event.get_mut("pages")) {
        commands(page.get_mut("list"), &format!("{prefix}.p_{index}"), who, visit);
    }
}

pub(crate) fn transform(
    file: &str, raw: &[u8], who: &mut HashMap<String, String>, visit: &mut Visit,
) -> Result<Vec<u8>, String> {
    let name = file.rsplit('/').next().unwrap_or(file);
    let raw = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(raw);
    let mut data: Value = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    if name == "System.json" {
        edit(data.get_mut("gameTitle"), "gameTitle", visit);
        for section in ["basic", "commands", "params"] {
            for (index, term) in items(data.pointer_mut(&format!("/terms/{section}"))) {
                edit(Some(term), &format!("terms.{section}.{index}"), visit);
            }
        }
        for (key, message) in data.pointer_mut("/terms/messages").and_then(Value::as_object_mut).into_iter().flatten() {
            edit(Some(message), &format!("terms.messages.{key}"), visit);
        }
        for list in ["skillTypes", "weaponTypes", "armorTypes", "equipTypes", "elements"] {
            for (index, name) in items(data.get_mut(list)) {
                edit(Some(name), &format!("{list}.{index}"), visit);
            }
        }
        edit(data.get_mut("currencyUnit"), "currencyUnit", visit);
    } else if name.starts_with("Map") {
        edit(data.get_mut("displayName"), "displayName", visit);
        for (_, event) in items(data.get_mut("events")) {
            let prefix = format!("ev_{}", event["id"]);
            pages(event, &prefix, who, visit);
        }
    } else {
        for (_, item) in items(Some(&mut data)) {
            let id = item["id"].clone();
            match name {
                "CommonEvents.json" => commands(item.get_mut("list"), &format!("ce_{id}"), who, visit),
                "Troops.json" => pages(item, &format!("tr_{id}"), who, visit),
                _ => {
                    for field in ["name", "nickname", "profile", "description", "message1", "message2", "message3", "message4"] {
                        edit(item.get_mut(field), &format!("id_{id}.{field}"), visit);
                    }
                }
            }
        }
    }
    serde_json::to_vec(&data).map_err(|e| e.to_string())
}

/// Turns a header that is only `\N[2]` into that actor's name; other control codes name nobody.
pub(crate) fn speaker_name(header: &str, actors: &Value) -> String {
    let actor = header.strip_prefix("\\N[").or_else(|| header.strip_prefix("\\n[")).and_then(|h| h.strip_suffix(']'));
    let name = match actor.and_then(|id| id.parse::<usize>().ok()) {
        Some(id) => actors[id]["name"].as_str().unwrap_or_default(),
        None => header,
    };
    if name.contains('\\') { String::new() } else { name.trim().to_owned() }
}

/// MV names its font in `gamefont.css`, MZ in `System.json`.
pub(crate) fn add_font(root: &Path, font: &[u8], outputs: &mut Vec<OutputFile>) -> Result<(), String> {
    let data = data_folder(root).ok_or("the game data folder is missing")?;
    let fonts = data.replace("data", "fonts");
    outputs.push(OutputFile { path: format!("{fonts}/{FONT}"), original: None, bytes: font.to_vec() });

    let path = format!("{data}/System.json");
    let original = fs_bytes(root, &path)?;
    let known = outputs.iter().position(|o| o.path == path);
    let current = known.map_or(&original, |at| &outputs[at].bytes);
    let mut system: Value =
        serde_json::from_slice(current.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(current)).map_err(|e| e.to_string())?;
    if let Some(name) = system.pointer_mut("/advanced/mainFontFilename") {
        *name = FONT.into();
        let bytes = serde_json::to_vec(&system).map_err(|e| e.to_string())?;
        match known {
            Some(at) => outputs[at].bytes = bytes,
            None => outputs.push(OutputFile { path, original: Some(original), bytes }),
        }
        return Ok(());
    }
    let path = format!("{fonts}/gamefont.css");
    let original = std::fs::read(root.join(&path)).ok();
    let css = String::from_utf8_lossy(original.as_deref().unwrap_or_default()).into_owned();
    let link = format!("url(\"{FONT}\")");
    let place = css.find("url(").and_then(|start| Some((start, start + css[start..].find(')')? + 1)));
    let bytes = match place {
        Some((start, end)) => format!("{}{link}{}", &css[..start], &css[end..]),
        None => format!("{css}\n@font-face {{\n    font-family: GameFont;\n    src: {link};\n}}\n"),
    };
    outputs.push(OutputFile { path, original, bytes: bytes.into_bytes() });
    Ok(())
}

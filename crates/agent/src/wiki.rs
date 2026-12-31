//! Looks a game up in its Fandom wiki, then Wikipedia. Only the game's name
//! and the titles of its wiki pages are sent.
use crate::{Character, Place, Wiki};
use game_translation_lab_core::{Gender, sanitize_wiki_avatar_url};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    sync::LazyLock,
    time::Duration,
};

/// `(address, query)` to JSON; `None` when the page is missing or offline.
pub(crate) type Fetch<'a> = dyn Fn(&str, &[(&str, &str)]) -> Option<Value> + Sync + 'a;

static CHARACTERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(characters?|npcs?|protagonists?|antagonists?|boss(es)?|companions?|party( members)?|playable|cast|merchants?|vendors?|deities|spirits?|allies|villains?|factions?|groups?|tribes?|clans?|crews?|citizens?|inhabitants?|residents?|enemies|creatures?|pilgrims?|pirates?|guards?)\b").unwrap()
});
static OTHERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(locations?|areas?|zones?|regions?|worlds?|levels?|chapters?|acts?|quests?|missions?|events?|items?|objects?|weapons?|skills?|abilities|collectibles?|achievements?|trophies|soundtrack|mechanics|minigames?|puzzles?|settings?|places?)\b").unwrap()
});
static GENDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\|\s*(?:gender|sex|pronouns?)\s*=\s*([^\n|{}<]+)").unwrap());
static ROLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\|\s*(?:role|type|occupation|class)\s*=\s*([^\n|{}<]+)").unwrap());
static FACTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\|\s*(?:faction|affiliation|allegiance|clan|tribe|crew|guild|group|organization|team)\s*=\s*([^\n|{}<]+)").unwrap()
});
static ORIGIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\|\s*(?:location|home|origin|hometown|region|residence|birthplace)\s*=\s*([^\n|{}<]+)").unwrap()
});
static PERSONALITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\|\s*(?:personality|traits|alignment|temperament|nature)\s*=\s*([^\n|{}<]+)").unwrap());

fn page_avatar_url(page: &Value) -> String {
    let raw = page["thumbnail"]["source"]
        .as_str()
        .or_else(|| page["original"]["source"].as_str())
        .unwrap_or_default();
    sanitize_wiki_avatar_url(raw).unwrap_or_default()
}

fn clean_wiki_field(raw: &str, max_chars: usize) -> String {
    let mut text = raw.replace(['[', ']', '\''], "");
    if let Some((_, display)) = text.split_once('|') {
        text = display.to_owned();
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max_chars).collect()
}

fn is_generic_category(cat: &str) -> bool {
    let lower = cat.to_lowercase();
    let base = lower.split('(').next().unwrap_or(&lower).trim();
    matches!(
        base,
        "characters" | "npcs" | "npc" | "bosses" | "boss" | "enemies" | "enemy"
            | "creatures" | "male characters" | "female characters" | "non-binary characters"
            | "articles" | "stubs" | "stub" | "pages" | "disambiguation" | "all characters"
            | "additional content" | "cut content" | "dlc" | "hidden dreams" | "the grimm troupe"
            | "lifeblood" | "godmaster" | "silksong" | "hollow knight"
    ) || lower.contains("stub")
        || lower.contains("template")
        || lower.contains("needs ")
        || lower.contains("missing ")
        || lower.contains("content (")
}

fn extract_groups(categories: Option<&Value>, infobox: &str) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    let mut push_group = |raw: &str| -> usize {
        let cleaned = clean_wiki_field(raw, 36);
        let lower = cleaned.to_lowercase();
        if cleaned.len() >= 2 && !is_generic_category(&lower) && !groups.iter().any(|g| g.eq_ignore_ascii_case(&cleaned)) {
            groups.push(lower);
        }
        groups.len()
    };
    if let Some(re) = FACTION.captures(infobox) {
        for part in re[1].split([',', ';', '/']) {
            push_group(part);
        }
    }
    if let Some(re) = ORIGIN.captures(infobox) {
        for part in re[1].split([',', ';', '/']) {
            push_group(part);
        }
    }
    for cat in categories.and_then(|v| v.as_array()).into_iter().flatten() {
        if let Some(title) = cat["title"].as_str() {
            let name = title.strip_prefix("Category:").unwrap_or(title).trim();
            if push_group(name) >= 6 {
                break;
            }
        }
    }
    groups.truncate(6);
    groups
}

pub(crate) struct Found {
    pub wiki: Wiki,
    pub characters: Vec<Character>,
    pub places: Vec<Place>,
}

pub(crate) fn online(address: &str, query: &[(&str, &str)]) -> Option<Value> {
    static CLIENT: LazyLock<Option<reqwest::blocking::Client>> = LazyLock::new(|| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(8))
            .user_agent("GameTranslationLab/0.1 (game localization tool)")
            .build()
            .ok()
    });
    CLIENT.as_ref()?.get(address).query(query).send().ok()?.error_for_status().ok()?.json().ok()
}

/// Lowercase words, splitting names such as `ItTakesTwo`.
pub(crate) fn words(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut lower = false;
    for c in text.chars() {
        if !c.is_alphanumeric() || (c.is_uppercase() && lower) {
            out.push(String::new());
        }
        if c.is_alphanumeric() {
            out.last_mut().unwrap().extend(c.to_lowercase());
        }
        lower = c.is_lowercase() || c.is_numeric();
    }
    out.retain(|w| !w.is_empty());
    out
}

fn same_game(name: &str, title: &str) -> bool {
    let (a, b) = (words(name), words(title));
    let shared = a.iter().collect::<HashSet<_>>().intersection(&b.iter().collect()).count();
    let (joined_a, joined_b) = (a.concat(), b.concat());
    let inside = joined_a.len() >= 4 && !joined_b.is_empty() && (joined_b.contains(&joined_a) || joined_a.contains(&joined_b));
    inside || (shared > 0 && shared * 2 >= a.len().min(b.len()))
}

fn addresses(name: &str) -> Vec<String> {
    const EXTRA: [&str; 9] = ["the", "game", "edition", "remastered", "definitive", "goty", "enhanced", "hd", "pc"];
    let all: Vec<String> = words(name).into_iter().filter(|w| w.is_ascii()).collect();
    let short: Vec<String> = all.iter().filter(|w| !EXTRA.contains(&w.as_str())).cloned().collect();
    let mut out: Vec<String> = Vec::new();
    for slug in [all.concat(), all.join("-"), short.concat(), short.join("-")] {
        if !slug.is_empty() && !out.contains(&slug) {
            out.push(slug);
        }
    }
    out
}

pub(crate) fn gender(text: &str) -> Gender {
    let text = text.to_lowercase();
    let has = |words: &[&str]| text.split(|c: char| !c.is_alphanumeric()).any(|w| words.contains(&w));
    if has(&["female", "woman", "girl", "she", "her", "أنثى", "انثى", "مؤنث"]) {
        Gender::Female
    } else if has(&["male", "man", "boy", "he", "him", "ذكر", "مذكر"]) {
        Gender::Male
    } else if has(&["neutral", "nonbinary", "binary", "they", "them", "plural", "object", "machine", "none", "genderless", "محايد", "جمع"]) {
        Gender::NonBinary
    } else {
        Gender::Unknown
    }
}

/// How many titles are made only of words that occur in the game's text.
fn overlap(titles: &[String], corpus: &BTreeSet<String>) -> usize {
    titles
        .iter()
        .filter(|title| {
            let words: Vec<_> = words(title).into_iter().filter(|w| w.len() > 2).collect();
            !words.is_empty() && words.iter().all(|w| corpus.contains(w))
        })
        .count()
}

fn site_name(api: &str, fetch: &Fetch) -> Option<String> {
    let info = fetch(api, &[("action", "query"), ("meta", "siteinfo"), ("siprop", "general"), ("format", "json")])?;
    Some(info["query"]["general"]["sitename"].as_str()?.to_owned())
}

/// Guess the game's Fandom address and accept it only if its pages fit the text.
pub(crate) fn fandom(game: &str, corpus: &BTreeSet<String>, known_names: &[String], fetch: &Fetch) -> Option<Found> {
    let (host, title) = addresses(game).into_iter().find_map(|slug| {
        let host = format!("https://{slug}.fandom.com");
        let title = site_name(&format!("{host}/api.php"), fetch)?;
        same_game(game, &title).then_some((host, title))
    })?;
    read(game, corpus, known_names, fetch, format!("{host}/api.php"), host, title, false)
}

/// A wiki the user pointed to: any MediaWiki site, such as Fandom or wiki.gg.
pub(crate) fn at(address: &str, game: &str, corpus: &BTreeSet<String>, known_names: &[String], fetch: &Fetch) -> Option<Found> {
    let rest = address.trim().trim_start_matches("https://").trim_start_matches("http://");
    let host = rest.split(['/', '?', '#']).next().filter(|h| h.contains('.'))?;
    let host = format!("https://{host}");
    let (api, title) = ["api.php", "w/api.php"].iter().find_map(|path| {
        let api = format!("{host}/{path}");
        site_name(&api, fetch).map(|title| (api, title))
    })?;
    read(game, corpus, known_names, fetch, api, host, title, true)
}

fn read(
    game: &str, corpus: &BTreeSet<String>, known_names: &[String], fetch: &Fetch, api: String, host: String, title: String,
    trusted: bool,
) -> Option<Found> {
    let query = |extra: &[(&str, &str)]| {
        let mut all = vec![("action", "query"), ("format", "json")];
        all.extend(extra);
        fetch(&api, &all).map(|mut v| v["query"].take()).unwrap_or_default()
    };

    let categories = query(&[("list", "allcategories"), ("aclimit", "500")]);
    let categories: Vec<&str> =
        categories["allcategories"].as_array().into_iter().flatten().filter_map(|c| c["*"].as_str()).collect();
    // A wiki can cover a whole series: prefer categories naming this title, last word first.
    let specific: Vec<String> = words(game).into_iter().rev().filter(|w| w.len() > 2 && w != "the" && w != "and").collect();
    let pick = |wanted: &dyn Fn(&str) -> bool, count: usize, fallback: [&str; 2]| {
        let mut found: Vec<&str> = categories.iter().copied().filter(|c| wanted(c)).collect();
        // When a shared series wiki has categories for this specific title (e.g. "Silksong"),
        // keep only the most specific tier so prequel categories are excluded.
        if let Some(best_tier) = found
            .iter()
            .filter_map(|c| {
                let lower = c.to_lowercase();
                specific.iter().position(|w| lower.contains(w))
            })
            .min()
        {
            let tag = &specific[best_tier];
            found.retain(|c| c.to_lowercase().contains(tag));
        }
        found.sort_by_key(|c| c.to_lowercase());
        found.truncate(count);
        if found.is_empty() { fallback.map(str::to_owned).to_vec() } else { found.into_iter().map(str::to_owned).collect() }
    };
    let mut seen = HashSet::new();
    let mut members = |categories: Vec<String>| {
        let mut titles = Vec::new();
        for category in categories {
            let title = format!("Category:{category}");
            let page = query(&[("list", "categorymembers"), ("cmtitle", &title), ("cmlimit", "200"), ("cmtype", "page")]);
            for member in page["categorymembers"].as_array().into_iter().flatten() {
                let title = member["title"].as_str().unwrap_or_default().trim();
                if !title.is_empty() && !title.contains(':') && seen.insert(title.to_lowercase()) {
                    titles.push(title.to_owned());
                }
            }
        }
        titles
    };
    let people = members(pick(&|c| CHARACTERS.is_match(c), 8, ["Characters", "NPCs"]));
    let places = members(pick(&|c| OTHERS.is_match(c) && !CHARACTERS.is_match(c), 5, ["Locations", "Chapters"]));

    // Two shared names at least, or this is the wiki of another game.
    if !trusted && people.len() >= 3 && overlap(&people, corpus) + overlap(&places, corpus) < 2 {
        return None;
    }
    let people_set: HashSet<String> = people.iter().map(|p| p.to_lowercase()).collect();
    let mut present: Vec<String> = Vec::new();
    let mut seen_present: HashSet<String> = HashSet::new();
    // Prioritize characters already discovered from the game's translation files.
    for name in known_names {
        if seen_present.insert(name.to_lowercase()) {
            present.push(name.clone());
        }
    }
    for t in people {
        if overlap(std::slice::from_ref(&t), corpus) > 0 && seen_present.insert(t.to_lowercase()) {
            present.push(t);
            if present.len() >= 80 {
                break;
            }
        }
    }
    let mut characters = Vec::new();
    for batch in present.chunks(20) {
        let titles = batch.join("|");
        let pages = query(&[
            ("prop", "extracts|revisions|categories|pageimages"),
            ("exintro", "1"),
            ("explaintext", "1"),
            ("exchars", "350"),
            ("rvprop", "content"),
            ("rvsection", "0"),
            ("cllimit", "500"),
            ("piprop", "thumbnail"),
            ("pithumbsize", "320"),
            ("titles", &titles),
        ]);
        for page in pages["pages"].as_object().into_iter().flat_map(|p| p.values()) {
            let Some(name) = page["title"].as_str() else { continue };
            if page.get("missing").is_some() {
                continue;
            }
            let text = page["revisions"][0]["*"].as_str().unwrap_or_default();
            let mut found = GENDER.captures(text).map_or(Gender::Unknown, |c| gender(&c[1]));
            if found == Gender::Unknown {
                let in_category = |wanted: &str| {
                    page["categories"].as_array().into_iter().flatten().any(|c| {
                        c["title"].as_str().is_some_and(|t| words(t).windows(2).any(|w| w[0] == wanted && w[1].starts_with("character")))
                    })
                };
                if in_category("female") {
                    found = Gender::Female;
                } else if in_category("male") {
                    found = Gender::Male;
                }
            }
            let role = ROLE.captures(text).map(|c| clean_wiki_field(&c[1], 40)).unwrap_or_default();
            let has_char_category = page["categories"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|c| c["title"].as_str().is_some_and(|t| CHARACTERS.is_match(t)));
            let has_faction = FACTION.is_match(text);
            // If this page wasn't in the wiki's character categories, require character or faction evidence.
            if !people_set.contains(&name.to_lowercase()) && found == Gender::Unknown && role.is_empty() && !has_char_category && !has_faction {
                continue;
            }
            let extract: String = page["extract"]
                .as_str()
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let extract = shorten(&extract, 350);
            let bio = if !extract.is_empty() {
                extract
            } else {
                let mut bits = Vec::new();
                if let Some(p) = PERSONALITY.captures(text) {
                    let v = clean_wiki_field(&p[1], 80);
                    if !v.is_empty() { bits.push(format!("Personality: {v}")); }
                }
                if let Some(f) = FACTION.captures(text) {
                    let v = clean_wiki_field(&f[1], 60);
                    if !v.is_empty() { bits.push(format!("Faction: {v}")); }
                }
                if let Some(o) = ORIGIN.captures(text) {
                    let v = clean_wiki_field(&o[1], 60);
                    if !v.is_empty() { bits.push(format!("Origin: {v}")); }
                }
                bits.join("; ")
            };
            let groups = extract_groups(page.get("categories"), text);
            let avatar_url = page_avatar_url(page);
            characters.push(Character {
                name: name.to_owned(),
                gender: found,
                role,
                bio,
                groups,
                avatar_url,
                source: "fandom".into(),
                ..Default::default()
            });
        }
    }
    characters.sort_by(|a, b| a.name.cmp(&b.name));

    let mut place_summaries: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut place_titles: Vec<String> = places.iter().filter(|t| overlap(std::slice::from_ref(t), corpus) > 0).cloned().collect();
    if place_titles.is_empty() {
        place_titles = places.iter().take(40).cloned().collect();
    } else {
        place_titles.truncate(40);
    }
    for batch in place_titles.chunks(20) {
        let titles = batch.join("|");
        let pages = query(&[("prop", "extracts"), ("exintro", "1"), ("explaintext", "1"), ("exchars", "220"), ("titles", &titles)]);
        for page in pages["pages"].as_object().into_iter().flat_map(|p| p.values()) {
            if let (Some(title), Some(ext)) = (page["title"].as_str(), page["extract"].as_str()) {
                let summary = shorten(&ext.split_whitespace().collect::<Vec<_>>().join(" "), 220);
                if !summary.is_empty() {
                    place_summaries.insert(title.to_owned(), summary);
                }
            }
        }
    }
    let places = places
        .into_iter()
        .take(150)
        .map(|name| {
            let summary = place_summaries.remove(&name).unwrap_or_default();
            Place { name, kind: "place or event".into(), summary, source: "fandom".into() }
        })
        .collect();
    Some(Found { wiki: Wiki { provider: if host.ends_with(".fandom.com") { "Fandom" } else { "Wiki" }.into(), title, url: host, summary: String::new() }, characters, places })
}

pub(crate) fn wikipedia(game: &str, fetch: &Fetch) -> Option<Wiki> {
    let search = format!("{game} video game");
    let api = "https://en.wikipedia.org/w/api.php";
    let hits = fetch(api, &[("action", "query"), ("list", "search"), ("srsearch", &search), ("srlimit", "4"), ("format", "json")])?;
    let title = hits["query"]["search"]
        .as_array()?
        .iter()
        .filter_map(|h| h["title"].as_str())
        .find(|t| same_game(game, t))?
        .to_owned();
    let page = fetch(api, &[
        ("action", "query"), ("prop", "extracts|info|pageimages"), ("exintro", "1"), ("explaintext", "1"), ("inprop", "url"),
        ("piprop", "thumbnail"), ("pithumbsize", "320"), ("titles", &title), ("format", "json"),
    ])?;
    let page = page["query"]["pages"].as_object()?.values().next()?.clone();
    let summary: String = page["extract"].as_str()?.trim().chars().take(1000).collect();
    (!summary.is_empty()).then(|| Wiki {
        provider: "Wikipedia".into(), title, url: page["fullurl"].as_str().unwrap_or_default().into(), summary,
    })
}

pub(crate) struct Page {
    pub url: String,
    pub facts: Vec<(String, String)>,
    pub avatar_url: String,
}

/// Wikitext to plain words.
fn plain(text: &str) -> String {
    static DROP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)<!--.*?-->|<ref[^>]*/>|<ref[^>]*>.*?</ref>|\[\[(?:File|Image|Category):[^\]]*\]\]|\[https?://\S*\s*[^\]]*\]").unwrap()
    });
    static TEMPLATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{[^{}]*\}\}").unwrap());
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[(?:[^\]|]*\|)?([^\]|]*)\]\]").unwrap());
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^<>]*>|'{2,}|\[\[|\]\]").unwrap());
    let mut out = DROP.replace_all(text, " ").into_owned();
    // Innermost first, so nested templates go too.
    for _ in 0..4 {
        out = TEMPLATE.replace_all(&out, " ").into_owned();
    }
    let out = LINK.replace_all(&out, "$1");
    TAG.replace_all(&out, " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `max` characters, never cut inside a sentence when one fits, else
/// never inside a word, and then with an ellipsis.
pub(crate) fn shorten(text: &str, max: usize) -> String {
    let Some((cut, _)) = text.char_indices().nth(max) else { return text.to_owned() };
    // A full stop ends a sentence only before a space; one very early is likelier "Dr.".
    let end = text[..cut]
        .char_indices()
        .filter(|&(at, c)| matches!(c, '.' | '!' | '?' | '؟') && text[at + c.len_utf8()..].starts_with(char::is_whitespace))
        .map(|(at, c)| at + c.len_utf8())
        .next_back();
    if let Some(end) = end.filter(|&end| text[..end].chars().count() >= 15) {
        return text[..end].to_owned();
    }
    // One character is left for the ellipsis.
    let room = text.char_indices().nth(max.saturating_sub(1)).map_or(cut, |(at, _)| at);
    let words = if text[room..].starts_with(char::is_whitespace) {
        &text[..room]
    } else {
        text[..room].rfind(char::is_whitespace).map_or(&text[..room], |at| &text[..at])
    };
    format!("{}…", words.trim_end_matches(|c: char| c.is_whitespace() || ",;:-".contains(c)))
}

/// What one character page says.
fn facts(wikitext: &str) -> Vec<(String, String)> {
    static FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?im)^\s*\|\s*(gender|sex|pronouns|role|occupation|class|type|faction|affiliation|allegiance|tribe|species|location|area)\s*=[ \t]*(.*)$").unwrap()
    });
    static QUOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)\{\{quote\s*\|(.*?)\|\s*\[?https?:").unwrap());
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^==+\s*(.*?)\s*==+\s*$").unwrap());
    let mut out: Vec<(String, String)> = Vec::new();
    let mut push = |label: &str, value: String| {
        if value.chars().any(char::is_alphabetic) && !out.iter().any(|(l, _)| l == label) {
            out.push((label.to_owned(), value));
        }
    };
    for found in FIELD.captures_iter(wikitext) {
        let label = match found[1].to_lowercase().as_str() {
            "gender" | "sex" | "pronouns" => "Gender",
            "role" | "occupation" | "class" | "type" => "Role",
            "faction" | "affiliation" | "allegiance" | "tribe" => "Affiliation",
            "species" => "Species",
            _ => "Location",
        };
        push(label, shorten(&plain(&found[2]), 100));
    }
    if let Some(quote) = QUOTE.captures(wikitext) {
        push("Description", shorten(&plain(&quote[1]), 300));
    }
    let headings: Vec<_> = HEADING.captures_iter(wikitext).map(|c| (c.get(0).map_or(0..0, |m| m.range()), c[1].to_lowercase())).collect();
    for (at, (range, title)) in headings.iter().enumerate() {
        let label = if ["personality", "character", "behaviour", "behavior"].iter().any(|w| title.contains(w)) {
            "Personality"
        } else if title.contains("speech") || title.contains("voice") {
            "Speech"
        } else {
            continue;
        };
        let end = headings.get(at + 1).map_or(wikitext.len(), |h| h.0.start);
        push(label, shorten(&plain(&wikitext[range.end..end]), 300));
    }
    // The opening text, without what it says about trailers and first showings.
    let intro = plain(&wikitext[..headings.first().map_or(wikitext.len(), |h| h.0.start)]);
    let about: Vec<&str> = intro
        .split_inclusive(['.', '!', '?'])
        .filter(|s| {
            let s = s.to_lowercase();
            !["trailer", "first revealed", "appearance", "|", "="].iter().any(|w| s.contains(w))
        })
        .take(3)
        .collect();
    push("About", shorten(about.concat().trim(), 300));
    out
}

/// The pages of these characters, by name. Only the names are sent.
pub(crate) fn character_pages(
    wiki_url: &str, game: &str, names: &[String], fetch: &Fetch, stopped: &dyn Fn() -> bool,
) -> Vec<(String, Page)> {
    let host = wiki_url.trim().trim_end_matches('/');
    if !host.starts_with("https://") {
        return Vec::new();
    }
    let Some(api) = ["api.php", "w/api.php"].iter().map(|p| format!("{host}/{p}")).find(|api| site_name(api, fetch).is_some()) else {
        return Vec::new();
    };
    // A series wiki keeps each game's page as "Name (Title)".
    let tag = words(game).pop().map(|w| {
        // By letter, not byte: "Ōkami" starts with a two-byte one.
        let mut rest = w.chars();
        rest.next().into_iter().flat_map(char::to_uppercase).chain(rest).collect::<String>()
    }).unwrap_or_default();
    let get = |titles: &str| {
        fetch(&api, &[
            ("action", "query"), ("format", "json"), ("redirects", "1"),
            ("prop", "revisions|pageimages"), ("rvprop", "content"),
            ("piprop", "thumbnail"), ("pithumbsize", "320"),
            ("titles", titles),
        ])
        .map(|mut v| v["query"].take())
        .unwrap_or_default()
    };
    // Wiki title (lowercase) -> (title, text, avatar_url), following the server's renames.
    let read = |titles: &[String]| {
        let answer = get(&titles.join("|"));
        let mut found = std::collections::HashMap::new();
        for page in answer["pages"].as_object().into_iter().flat_map(|p| p.values()) {
            if let (Some(title), Some(text)) = (page["title"].as_str(), page["revisions"][0]["*"].as_str()) {
                found.insert(title.to_lowercase(), (title.to_owned(), text.to_owned(), page_avatar_url(page)));
            }
        }
        for kind in ["redirects", "normalized"] {
            for step in answer[kind].as_array().into_iter().flatten() {
                let (Some(from), Some(to)) = (step["from"].as_str(), step["to"].as_str()) else { continue };
                if let Some(page) = found.get(&to.to_lowercase()).cloned() {
                    found.insert(from.to_lowercase(), page);
                }
            }
        }
        found
    };
    let usable = |name: &str| !name.is_empty() && !name.contains(['|', '#', '[', ']', '{', '}']);
    let mut out = Vec::new();
    for batch in names.iter().filter(|n| usable(n)).cloned().collect::<Vec<_>>().chunks(20) {
        if stopped() {
            break;
        }
        // Speakers are often named after a script, such as "Shakra Aid" or "Seth Bay": when the
        // rest of the name only says where or what the script is, try the first word too.
        // Never for "Hunter Fan", who is not the Hunter.
        const SCRIPT: &str = "Aid Shop Repair Sauna Saved Quest Sit Final Festival Guardian Bay Slab Citadel Boneforest Greymoor Shellwood Belltown";
        let first = |n: &str| {
            let (first, rest) = n.split_once(' ')?;
            SCRIPT.split(' ').any(|w| w == rest).then(|| first.to_owned())
        };
        let asked: Vec<String> =
            batch.iter().flat_map(|n| [Some(format!("{n} ({tag})")), Some(n.clone()), first(n)]).flatten().collect();
        let mut found = std::collections::HashMap::new();
        for some in asked.chunks(20) {
            found.extend(read(some));
        }
        for name in batch {
            let mut page = found
                .get(&format!("{name} ({tag})").to_lowercase())
                .or_else(|| found.get(&name.to_lowercase()))
                .cloned()
                .or_else(|| {
                    let first = first(name)?;
                    found.get(&first.to_lowercase()).filter(|(title, _, _)| title.eq_ignore_ascii_case(&first)).cloned()
                });
            // "Garmond" lives at "Garmond and Zaza": search, and accept only a title holding the name.
            if page.is_none() && !stopped() {
                let hits = fetch(&api, &[("action", "query"), ("format", "json"), ("list", "search"), ("srsearch", name), ("srlimit", "3")]);
                let wanted = words(name);
                let title = hits.as_ref().and_then(|h| {
                    h["query"]["search"].as_array()?.iter().filter_map(|h| h["title"].as_str()).find(|t| {
                        let title = words(t);
                        !t.contains(':') && wanted.iter().all(|w| title.contains(w))
                    })
                });
                page = title.and_then(|t| read(&[t.to_owned()]).remove(&t.to_lowercase()));
            }
            let Some((title, text, avatar_url)) = page else { continue };
            let said = facts(&text);
            // A page about a person, not about a place or an item.
            if said.iter().any(|(l, _)| l == "Gender") || text.to_lowercase().contains("infobox npc") || text.to_lowercase().contains("infobox boss") {
                let url = format!("{host}/wiki/{}", title.replace(' ', "_").replace('?', "%3F").replace('#', "%23"));
                out.push((name.clone(), Page { url, facts: said, avatar_url }));
            }
        }
    }
    out
}

/// Fetch specific wiki pages (characters, factions, or locations) on demand for the discovery agent.
pub(crate) fn fetch_pages(wiki_url: &str, titles: &[String], fetch: &Fetch) -> Vec<Value> {
    let rest = wiki_url.trim().trim_start_matches("https://").trim_start_matches("http://");
    let Some(host) = rest.split(['/', '?', '#']).next().filter(|h| h.contains('.')) else {
        return Vec::new();
    };
    let host = format!("https://{host}");
    let Some(api) = ["api.php", "w/api.php"]
        .iter()
        .map(|p| format!("{host}/{p}"))
        .find(|api| site_name(api, fetch).is_some())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for batch in titles.iter().take(15).cloned().collect::<Vec<_>>().chunks(15) {
        let joined = batch.join("|");
        let Some(resp) = fetch(
            &api,
            &[
                ("action", "query"),
                ("format", "json"),
                ("redirects", "1"),
                ("prop", "extracts|revisions|categories|pageimages"),
                ("exintro", "1"),
                ("explaintext", "1"),
                ("exchars", "450"),
                ("rvprop", "content"),
                ("rvsection", "0"),
                ("cllimit", "30"),
                ("piprop", "thumbnail"),
                ("pithumbsize", "320"),
                ("titles", &joined),
            ],
        ) else {
            continue;
        };
        for page in resp["query"]["pages"].as_object().into_iter().flat_map(|p| p.values()) {
            let Some(title) = page["title"].as_str() else { continue };
            if page.get("missing").is_some() {
                continue;
            }
            let raw = page["revisions"][0]["*"].as_str().unwrap_or_default();
            let found_gender = GENDER.captures(raw).map_or(Gender::Unknown, |c| gender(&c[1]));
            let role = ROLE.captures(raw).map(|c| clean_wiki_field(&c[1], 50)).unwrap_or_default();
            let groups = extract_groups(page.get("categories"), raw);
            let origin = ORIGIN.captures(raw).map(|c| clean_wiki_field(&c[1], 60)).unwrap_or_default();
            let extract: String = page["extract"]
                .as_str()
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(400)
                .collect();
            let avatar_url = page_avatar_url(page);
            let mut item = serde_json::json!({
                "title": title,
                "gender": format!("{found_gender:?}").to_lowercase(),
                "role": role,
                "origin": origin,
                "groups": groups,
                "summary": extract,
            });
            if !avatar_url.is_empty() {
                item["avatar_url"] = serde_json::json!(avatar_url);
            }
            out.push(item);
        }
    }
    out
}

fn is_valid_fandom_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    if bytes.len() < 2 || bytes.len() > 49 {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn derive_fandom_slugs(game_title: &str) -> Vec<String> {
    let trimmed = game_title.trim();
    if trimmed.is_empty() || trimmed.contains("://") {
        return Vec::new();
    }
    let first_seg = trimmed.split(':').next().map(str::trim).unwrap_or("");
    let mut candidates = Vec::new();
    if !first_seg.is_empty() {
        candidates.extend(addresses(first_seg));
    }
    candidates.extend(addresses(trimmed));
    let mut out = Vec::new();
    for slug in candidates {
        if is_valid_fandom_slug(&slug) && !out.contains(&slug) {
            out.push(slug);
            if out.len() >= 4 {
                break;
            }
        }
    }
    out
}

fn best_pageimage_from_query(resp: &Value) -> Option<String> {
    let pages_obj = resp["query"]["pages"].as_object()?;
    let mut pages: Vec<(i64, &Value)> = pages_obj
        .values()
        .map(|p| (p["index"].as_i64().unwrap_or(i64::MAX), p))
        .collect();
    pages.sort_by_key(|(idx, _)| *idx);
    for (_, page) in pages {
        if page.get("missing").is_some() {
            continue;
        }
        let url = page_avatar_url(page);
        if !url.is_empty() {
            return Some(url);
        }
    }
    None
}

fn lookup_pageimage_on_api(api: &str, character: &str, search_query: &str, fetch: &Fetch) -> Option<String> {
    let direct = fetch(
        api,
        &[
            ("action", "query"),
            ("format", "json"),
            ("redirects", "1"),
            ("prop", "pageimages"),
            ("piprop", "thumbnail"),
            ("pithumbsize", "320"),
            ("titles", character),
        ],
    )?;
    if let Some(url) = best_pageimage_from_query(&direct) {
        return Some(url);
    }
    let search = fetch(
        api,
        &[
            ("action", "query"),
            ("format", "json"),
            ("generator", "search"),
            ("gsrsearch", search_query),
            ("gsrlimit", "3"),
            ("prop", "pageimages"),
            ("piprop", "thumbnail"),
            ("pithumbsize", "320"),
        ],
    )?;
    best_pageimage_from_query(&search)
}

/// Resolve a single character's portrait thumbnail URL from a preferred MediaWiki
/// site, candidate Fandom wikis for the game, or English Wikipedia.
/// Returned URLs are strictly validated against trusted wiki image hosts.
pub(crate) fn resolve_character_avatar_url_with(
    game_title: &str,
    character_name: &str,
    preferred_wiki_url: Option<&str>,
    fetch: &Fetch,
) -> Option<String> {
    let character = character_name.trim();
    if character.is_empty() || character.len() > 120 {
        return None;
    }
    let game = game_title.trim();

    // 1. Preferred project wiki URL (e.g. Fandom or wiki.gg already discovered).
    if let Some(raw_wiki) = preferred_wiki_url.map(str::trim).filter(|s| !s.is_empty()) {
        let rest = raw_wiki.trim_start_matches("https://").trim_start_matches("http://");
        if let Some(host) = rest.split(['/', '?', '#']).next().filter(|h| h.contains('.')) {
            for path in ["api.php", "w/api.php"] {
                let api = format!("https://{host}/{path}");
                if let Some(url) = lookup_pageimage_on_api(&api, character, character, fetch) {
                    return Some(url);
                }
            }
        }
    }

    // 2. Derived Fandom wiki slugs for the game.
    for slug in derive_fandom_slugs(game) {
        let api = format!("https://{slug}.fandom.com/api.php");
        if let Some(url) = lookup_pageimage_on_api(&api, character, character, fetch) {
            return Some(url);
        }
    }

    // 3. English Wikipedia fallback.
    let wiki_search = if game.is_empty() {
        character.to_owned()
    } else {
        format!("{character} {game}")
    };
    lookup_pageimage_on_api("https://en.wikipedia.org/w/api.php", character, &wiki_search, fetch)
}

/// Resolve a character's portrait thumbnail URL strictly from English Wikipedia
/// (`thumb.wikimedia.org` / `upload.wikimedia.org`), useful as a fallback when
/// Fandom's CDN blocks server-side HTTP clients.
pub fn resolve_wikipedia_avatar_url(game_title: &str, character_name: &str) -> Option<String> {
    let character = character_name.trim();
    if character.is_empty() || character.len() > 120 {
        return None;
    }
    let game = game_title.trim();
    let wiki_search = if game.is_empty() {
        character.to_owned()
    } else {
        format!("{character} {game}")
    };
    lookup_pageimage_on_api("https://en.wikipedia.org/w/api.php", character, &wiki_search, &online)
}

/// Online wrapper for `resolve_character_avatar_url_with`.
pub fn resolve_character_avatar_url(
    game_title: &str,
    character_name: &str,
    preferred_wiki_url: Option<&str>,
) -> Option<String> {
    resolve_character_avatar_url_with(game_title, character_name, preferred_wiki_url, &online)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fake(address: &str, query: &[(&str, &str)]) -> Option<Value> {
        let get = |name: &str| query.iter().find(|(k, _)| *k == name).map(|(_, v)| *v).unwrap_or_default();
        if !address.starts_with("https://moonquest.fandom.com") {
            return None;
        }
        let result = match (get("meta"), get("list"), get("cmtitle")) {
            ("siteinfo", ..) => json!({"general": {"sitename": "Moon Quest Wiki"}}),
            (_, "allcategories", _) => json!({"allcategories": [{"*": "Characters"}, {"*": "Locations"}, {"*": "Staff"}]}),
            (_, _, "Category:Characters") => json!({"categorymembers": [{"title": "Lena"}, {"title": "Old Tom"}, {"title": "Zzyx"}, {"title": "User:Bob"}]}),
            (_, _, "Category:Locations") => json!({"categorymembers": [{"title": "Harbor"}]}),
            _ => json!({"pages": {
                "1": {
                    "title": "Lena",
                    "revisions": [{"*": "{{Info\n| gender = Female\n| role = [[Pilot]]\n}}"}],
                    "thumbnail": {"source": "https://static.wikia.nocookie.net/moonquest/images/l/la/Lena.png/revision/latest"}
                },
                "2": {
                    "title": "Old Tom",
                    "categories": [{"title": "Category:Male characters"}],
                    "thumbnail": {"source": "https://evil.example/tracker.png"}
                },
            }}),
        };
        Some(json!({"query": result}))
    }

    #[test]
    fn a_wiki_is_used_only_when_it_matches_the_game_text() {
        let corpus = |text: &str| words(text).into_iter().collect::<BTreeSet<_>>();
        let found = fandom("MoonQuest", &corpus("Lena met old Tom at the harbor"), &[], &fake).unwrap();
        let people: Vec<_> = found.characters.iter().map(|c| (c.name.as_str(), c.gender.clone(), c.role.as_str())).collect();
        assert_eq!(people, [("Lena", Gender::Female, "Pilot"), ("Old Tom", Gender::Male, "")]);
        assert_eq!(
            found.characters[0].avatar_url,
            "https://static.wikia.nocookie.net/moonquest/images/l/la/Lena.png/revision/latest"
        );
        assert_eq!(found.characters[1].avatar_url, "");
        assert_eq!((found.wiki.title.as_str(), found.places[0].name.as_str()), ("Moon Quest Wiki", "Harbor"));
        assert!(fandom("Moon Quest", &corpus("something else entirely"), &[], &fake).is_none());
        assert!(fandom("Other", &corpus("Lena Tom harbor"), &[], &fake).is_none());
        assert!(wikipedia("Moon Quest", &fake).is_none());
        // The user's own link is used even when the game's name differs.
        let given = at("moonquest.fandom.com/wiki/Lena", "Other", &corpus("x"), &[], &fake).unwrap();
        assert_eq!(given.wiki.url, "https://moonquest.fandom.com");
        assert!(at("nonsense", "Other", &corpus("x"), &[], &fake).is_none());
    }

    #[test]
    fn titles_are_compared_by_their_words() {
        assert!(same_game("ItTakesTwo", "It Takes Two Wiki"));
        assert!(!same_game("Hollow Knight: Silksong", "Minecraft Wiki"));
        assert_eq!(addresses("The Moon Quest: HD"), ["themoonquesthd", "the-moon-quest-hd", "moonquest", "moon-quest"]);
    }

    #[test]
    fn resolves_single_character_avatar_with_fandom_and_wikipedia_fallback() {
        let fetch = |address: &str, query: &[(&str, &str)]| -> Option<Value> {
            let titles = query.iter().find(|(k, _)| *k == "titles").map(|(_, v)| *v).unwrap_or("");
            if address == "https://hollowknight.fandom.com/api.php" && titles == "Hornet" {
                return Some(json!({
                    "query": {
                        "pages": {
                            "1": {
                                "title": "Hornet",
                                "thumbnail": { "source": "https://static.wikia.nocookie.net/hollowknight/images/h/hornet.png" }
                            }
                        }
                    }
                }));
            }
            if address == "https://en.wikipedia.org/w/api.php" && titles == "Geralt" {
                return Some(json!({
                    "query": {
                        "pages": {
                            "1": {
                                "title": "Geralt",
                                "thumbnail": { "source": "https://upload.wikimedia.org/wikipedia/en/geralt.jpg" }
                            }
                        }
                    }
                }));
            }
            if address == "https://en.wikipedia.org/w/api.php" && titles == "Untrusted" {
                return Some(json!({
                    "query": {
                        "pages": {
                            "1": {
                                "title": "Untrusted",
                                "thumbnail": { "source": "https://evil.example/a.png" }
                            }
                        }
                    }
                }));
            }
            None
        };

        assert_eq!(
            resolve_character_avatar_url_with("Hollow Knight: Silksong", "Hornet", None, &fetch).as_deref(),
            Some("https://static.wikia.nocookie.net/hollowknight/images/h/hornet.png")
        );
        assert_eq!(
            resolve_character_avatar_url_with("Unknown Indie", "Geralt", None, &fetch).as_deref(),
            Some("https://upload.wikimedia.org/wikipedia/en/geralt.jpg")
        );
        assert_eq!(
            resolve_character_avatar_url_with("Unknown Indie", "Untrusted", None, &fetch),
            None
        );
    }
}

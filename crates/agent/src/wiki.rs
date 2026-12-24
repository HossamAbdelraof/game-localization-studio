//! Looks a game up in its Fandom wiki, then Wikipedia. Only the game's name
//! and the titles of its wiki pages are sent.
use crate::{Character, Place, Wiki};
use game_translation_lab_core::Gender;
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    sync::LazyLock,
    time::Duration,
};

/// `(address, query)` to JSON; `None` when the page is missing or offline.
pub(crate) type Fetch<'a> = dyn Fn(&str, &[(&str, &str)]) -> Option<Value> + 'a;

static CHARACTERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(characters?|npcs?|protagonists?|antagonists?|boss(es)?|companions?|party( members)?|playable|cast|merchants?|vendors?|deities|spirits?|allies|villains?)\b").unwrap()
});
static OTHERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(locations?|areas?|zones?|regions?|worlds?|levels?|chapters?|acts?|quests?|missions?|events?|items?|objects?|tools?|weapons?|skills?|abilities|collectibles?|achievements?|trophies|soundtrack|mechanics|minigames?|puzzles?|settings?|places?)\b").unwrap()
});
static GENDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\|\s*(?:gender|sex|pronouns?)\s*=\s*([^\n|{}<]+)").unwrap());
static ROLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\|\s*(?:role|type|occupation)\s*=\s*([^\n|{}<]+)").unwrap());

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
pub(crate) fn fandom(game: &str, corpus: &BTreeSet<String>, fetch: &Fetch) -> Option<Found> {
    let (host, title) = addresses(game).into_iter().find_map(|slug| {
        let host = format!("https://{slug}.fandom.com");
        let title = site_name(&format!("{host}/api.php"), fetch)?;
        same_game(game, &title).then_some((host, title))
    })?;
    read(game, corpus, fetch, format!("{host}/api.php"), host, title, false)
}

/// A wiki the user pointed to: any MediaWiki site, such as Fandom or wiki.gg.
pub(crate) fn at(address: &str, game: &str, corpus: &BTreeSet<String>, fetch: &Fetch) -> Option<Found> {
    let rest = address.trim().trim_start_matches("https://").trim_start_matches("http://");
    let host = rest.split(['/', '?', '#']).next().filter(|h| h.contains('.'))?;
    let host = format!("https://{host}");
    let (api, title) = ["api.php", "w/api.php"].iter().find_map(|path| {
        let api = format!("{host}/{path}");
        site_name(&api, fetch).map(|title| (api, title))
    })?;
    read(game, corpus, fetch, api, host, title, true)
}

fn read(
    game: &str, corpus: &BTreeSet<String>, fetch: &Fetch, api: String, host: String, title: String, trusted: bool,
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
        found.sort_by_key(|c| {
            let lower = c.to_lowercase();
            (specific.iter().position(|w| lower.contains(w)).unwrap_or(specific.len()), lower)
        });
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
    let people = members(pick(&|c| CHARACTERS.is_match(c), 4, ["Characters", "NPCs"]));
    let places = members(pick(&|c| OTHERS.is_match(c) && !CHARACTERS.is_match(c), 5, ["Locations", "Chapters"]));

    // Two shared names at least, or this is the wiki of another game.
    if !trusted && people.len() >= 3 && overlap(&people, corpus) + overlap(&places, corpus) < 2 {
        return None;
    }
    let present: Vec<String> =
        people.into_iter().filter(|t| overlap(std::slice::from_ref(t), corpus) > 0).take(60).collect();
    let mut characters = Vec::new();
    for batch in present.chunks(20) {
        let titles = batch.join("|");
        let pages = query(&[
            ("prop", "revisions|categories"), ("rvprop", "content"), ("rvsection", "0"), ("cllimit", "500"), ("titles", &titles),
        ]);
        for page in pages["pages"].as_object().into_iter().flat_map(|p| p.values()) {
            let Some(name) = page["title"].as_str() else { continue };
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
            let role = ROLE.captures(text).map(|c| c[1].replace(['[', ']', '\''], "").trim().chars().take(40).collect());
            characters.push(Character {
                name: name.to_owned(), gender: found, role: role.unwrap_or_default(), source: "fandom".into(), ..Default::default()
            });
        }
    }
    characters.sort_by(|a, b| a.name.cmp(&b.name));
    let places = places.into_iter().take(150).map(|name| Place { name, kind: "place or event".into(), source: "fandom".into() }).collect();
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
        ("action", "query"), ("prop", "extracts|info"), ("exintro", "1"), ("explaintext", "1"), ("inprop", "url"),
        ("titles", &title), ("format", "json"),
    ])?;
    let page = page["query"]["pages"].as_object()?.values().next()?.clone();
    let summary: String = page["extract"].as_str()?.trim().chars().take(1000).collect();
    (!summary.is_empty()).then(|| Wiki {
        provider: "Wikipedia".into(), title, url: page["fullurl"].as_str().unwrap_or_default().into(), summary,
    })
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
                "1": {"title": "Lena", "revisions": [{"*": "{{Info\n| gender = Female\n| role = [[Pilot]]\n}}"}]},
                "2": {"title": "Old Tom", "categories": [{"title": "Category:Male characters"}]},
            }}),
        };
        Some(json!({"query": result}))
    }

    #[test]
    fn a_wiki_is_used_only_when_it_matches_the_game_text() {
        let corpus = |text: &str| words(text).into_iter().collect::<BTreeSet<_>>();
        let found = fandom("MoonQuest", &corpus("Lena met old Tom at the harbor"), &fake).unwrap();
        let people: Vec<_> = found.characters.iter().map(|c| (c.name.as_str(), c.gender.clone(), c.role.as_str())).collect();
        assert_eq!(people, [("Lena", Gender::Female, "Pilot"), ("Old Tom", Gender::Male, "")]);
        assert_eq!((found.wiki.title.as_str(), found.places[0].name.as_str()), ("Moon Quest Wiki", "Harbor"));
        assert!(fandom("Moon Quest", &corpus("something else entirely"), &fake).is_none());
        assert!(fandom("Other", &corpus("Lena Tom harbor"), &fake).is_none());
        assert!(wikipedia("Moon Quest", &fake).is_none());
        // The user's own link is used even when the game's name differs.
        let given = at("moonquest.fandom.com/wiki/Lena", "Other", &corpus("x"), &fake).unwrap();
        assert_eq!(given.wiki.url, "https://moonquest.fandom.com");
        assert!(at("nonsense", "Other", &corpus("x"), &fake).is_none());
    }

    #[test]
    fn titles_are_compared_by_their_words() {
        assert!(same_game("ItTakesTwo", "It Takes Two Wiki"));
        assert!(!same_game("Hollow Knight: Silksong", "Minecraft Wiki"));
        assert_eq!(addresses("The Moon Quest: HD"), ["themoonquesthd", "the-moon-quest-hd", "moonquest", "moon-quest"]);
    }
}

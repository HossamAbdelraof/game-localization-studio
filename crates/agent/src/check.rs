//! Rules every translated line has to pass.
use crate::Character;
use game_translation_lab_core::{AccentProfile, Gender, TranslationEntry, validate_translation};
use regex::Regex;
use std::{collections::HashSet, sync::LazyLock};

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).unwrap());
    };
}
pattern!(TOKENS, r"</?[A-Za-z][^<>]*>|\{[^{}]*\}|%[-+#0]*\d*(\.\d+)?[a-zA-Z]|\\[A-Za-z]+\[[^\]]*\]|\\[A-Za-z.|!<>^{}$\\]|\[[^\[\]]*\]");
pattern!(CC, r"(?m)^\s*CC\s*:");
pattern!(NO_CC, r"(?m)^\s*NO_CC\s*:");
pattern!(NUMBERING, r"(?m)^\s*\d+\s*\||<<<\s*\d+\s*>>>");
pattern!(FOREIGN, r"[\u3040-\u30FF\u4E00-\u9FFF\uAC00-\uD7AF\u0400-\u04FF]");
pattern!(CHATTER, r"(?i)^sure[,!]?\s+here|^here\s+(is|are)\s+the\s+translation|\bas an ai\b|i cannot translate|إليك الترجمة|تفضل الترجمة|previous_draft|ask_user|question_ar");
pattern!(ENGLISH, r"[A-Za-z]{2,}");
pattern!(ARABIC, r"[\u0600-\u06FF]");

const KEEP_ENGLISH: &str = " nintendo switch xbox playstation steam epic discord youtube twitter windows wifi fps gps usb dvd cpu gpu api vip atm inc ";

/// Self-reference words, masculine then feminine.
const SELF: [(&str, &str); 14] = [
    ("آسف", "آسفة"), ("عايز", "عايزة"), ("متأكد", "متأكدة"), ("خايف", "خايفة"), ("تعبان", "تعبانة"),
    ("جاهز", "جاهزة"), ("مضطر", "مضطرة"), ("رايح", "رايحة"), ("مبسوط", "مبسوطة"), ("زعلان", "زعلانة"),
    ("حاسس", "حاسة"), ("فاهم", "فاهمة"), ("عارف", "عارفة"), ("شاكر", "شاكرة"),
];
const ABOUT_OTHERS: [&str; 14] =
    ["انت", "إنت", "أنت", "انتي", "إنتي", "أنتِ", "إنتِ", "هو", "هي", "إنك", "انك", "إنها", "إنه", "كنت"];

fn wrong_gender(text: &str, speaker: &Character) -> bool {
    let feminine = match speaker.gender {
        Gender::Female => true,
        Gender::Male => false,
        _ => return false,
    };
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric() && c != '\u{650}').filter(|w| !w.is_empty()).collect();
    words.iter().enumerate().any(|(at, word)| {
        let wrong = SELF.iter().any(|(male, female)| word == if feminine { male } else { female });
        wrong && !(at > 0 && ABOUT_OTHERS.contains(&words[at - 1]))
    })
}

/// Problem codes; empty when the line is good. `names` are lowercase words
/// that may stay in Latin letters.
pub(crate) fn issues(source: &str, text: &str, speaker: Option<&Character>, names: &HashSet<String>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    if text.trim().is_empty() {
        return vec!["EMPTY".into()];
    }
    let entry = |target: &str| TranslationEntry { key: "k".into(), source: source.into(), target: target.into() };
    // `[Name]` tags may be translated, but not dropped.
    let tags = |t: &str| t.matches('[').count();
    if !validate_translation(&entry(""), &entry(text)).is_empty() || tags(source) != tags(text) {
        found.push("PLACEHOLDERS".into());
    }
    if (CC.is_match(source) && !CC.is_match(text)) || (NO_CC.is_match(source) && !NO_CC.is_match(text)) {
        found.push("CAPTION_PREFIX".into());
    }
    if NUMBERING.is_match(text) && !NUMBERING.is_match(source) || CHATTER.is_match(text) {
        found.push("MODEL_CHATTER".into());
    }
    if FOREIGN.is_match(text) && !FOREIGN.is_match(source) {
        found.push("FOREIGN_SCRIPT".into());
    }
    let plain = |text: &str| TOKENS.replace_all(text, " ").trim().to_owned();
    let (bare_source, bare_text) = (plain(source), plain(text));
    let (from, to) = (bare_source.chars().count(), bare_text.chars().count());
    if from > 0 && to > (from * 7 / 2).max(from + 80) {
        found.push("TOO_LONG".into());
    }
    if from >= 35 && to * 100 < from * 22 {
        found.push("CUT_SHORT".into());
    }
    if ENGLISH.find_iter(&bare_source).count() >= 2 && !ARABIC.is_match(&bare_text) {
        found.push("UNTRANSLATED".into());
    } else {
        let left = ENGLISH.find_iter(&bare_text).map(|w| w.as_str()).find(|w| {
            let lower = w.to_lowercase();
            let code = w.len() <= 4 && w.chars().all(|c| c.is_ascii_uppercase());
            w.len() > 2 && !code && !names.contains(&lower) && !KEEP_ENGLISH.contains(&format!(" {lower} "))
        });
        found.extend(left.map(|w| format!("ENGLISH_LEFT:{w}")));
    }
    let speakers = |text: &str| text.lines().filter(|l| l.trim_start().starts_with('-')).count();
    if speakers(source) >= 2 && speakers(text) < 2 {
        found.push("MISSING_SPEAKER".into());
    }
    let known = speaker.filter(|s| (s.confirmed || s.source != "text") && speakers(source) < 2 && !source.contains("<hpage"));
    if known.is_some_and(|s| wrong_gender(&bare_text, s)) {
        found.push("GENDER".into());
    }
    found
}

/// Arabic words, also tried without an attached "and/so/with".
fn has_word<'a>(text: &str, list: impl Iterator<Item = &'a str> + Clone) -> bool {
    let listed = |w: &str| list.clone().any(|m| m == w);
    text.split(|c: char| !c.is_alphabetic())
        .any(|w| listed(w) || w.strip_prefix(['و', 'ف', 'ب']).is_some_and(listed))
}

/// A line that ignored its dialect, names the dialect, or speaks to a woman as to a man.
/// `text` holds only what is said in that dialect.
pub(crate) fn voice_issues(source: &str, text: &str, accent: Option<&AccentProfile>, female_listener: bool) -> Vec<String> {
    let mut found = Vec::new();
    let words = text.split_whitespace().filter(|w| ARABIC.is_match(w)).count();
    let wrong = accent.is_some_and(|a| {
        let missing = words >= 6 && !a.markers.is_empty() && !has_word(text, a.markers.iter().map(String::as_str));
        missing || has_word(text, a.forbidden.iter().map(String::as_str))
    });
    if wrong {
        found.push("WRONG_DIALECT".into());
    }
    let lower = source.to_lowercase();
    if has_word(text, "صعيدي شامي إسكندراني خليجي مغاربي".split(' '))
        && !["saidi", "levant", "alexandria", "gulf", "maghreb", "damascus", "syria"].iter().any(|w| lower.contains(w))
    {
        found.push("DIALECT_LEAK".into());
    }
    let addressed = ["you", "child", "spider"].iter().any(|w| lower.contains(w));
    if female_listener && addressed && (has_word(text, ["أيها"].into_iter()) || text.contains("يا سيدي ") || text.ends_with("يا سيدي")) {
        found.push("LISTENER_GENDER".into());
    }
    found
}

/// What the model has to do about a problem.
pub(crate) fn advice(issue: &str) -> &'static str {
    match issue.split(':').next().unwrap_or_default() {
        "PLACEHOLDERS" => "Copy every placeholder and markup token from the text exactly, the same number of times.",
        "CAPTION_PREFIX" => "Include the 'CC:' and 'NO_CC:' lines exactly like the source.",
        "MODEL_CHATTER" => "Write only the translation, without numbering, notes or explanations.",
        "FOREIGN_SCRIPT" => "Use Arabic letters only.",
        "TOO_LONG" => "Keep the length close to the source.",
        "CUT_SHORT" => "Translate the whole text.",
        "MISSING_SPEAKER" => "Translate every '- ' line on its own line.",
        "WRONG_DIALECT" => "Rewrite it in the requested dialect only, with its own words and grammar.",
        "DIALECT_LEAK" => "Do not put the dialect's name in the line; translate the English words.",
        "LISTENER_GENDER" => "The one spoken to is female: use feminine forms (أيتها، أنتِ، يا سيدتي).",
        "GENDER" => "Make the speaker's words about themselves agree with the speaker's gender.",
        _ => "Translate every remaining English word naturally into Arabic.",
    }
}

/// A problem code in words for the user.
pub fn explain(issue: &str, english: bool) -> String {
    let (code, detail) = issue.split_once(':').unwrap_or((issue, ""));
    let (en, ar) = match code {
        "DISCOVERY_NOT_COMMITTED" => ("the model did not finish sorting characters and dialects", "النموذج لم يكمل تصنيف الشخصيات واللهجات"),
        "DISCOVERY_MODEL_FAILED" => ("the model failed, so only the wiki and the game's text were used", "تعذر الرد من النموذج، فاعتمدنا على الويكي ونص اللعبة فقط"),
        "EMPTY" => ("the model gave no answer for this line", "النموذج لم يرجع ترجمة لهذا السطر"),
        "PLACEHOLDERS" => ("a placeholder or tag changed", "رمز أو وسم تغيّر أو ضاع"),
        "CAPTION_PREFIX" => ("a caption prefix is missing", "بادئة CC ناقصة"),
        "MODEL_CHATTER" => ("the model added its own words", "النموذج أضاف كلاماً من عنده"),
        "FOREIGN_SCRIPT" => ("it contains letters of another language", "فيه حروف من لغة أخرى"),
        "TOO_LONG" => ("much longer than the source", "أطول بكثير من الأصل"),
        "CUT_SHORT" => ("part of the text is missing", "جزء من النص ناقص"),
        "UNTRANSLATED" => ("it was left in English", "بقي بالإنجليزية"),
        "ENGLISH_LEFT" => ("an English word was left", "بقيت كلمة إنجليزية"),
        "MISSING_SPEAKER" => ("one speaker's line is missing", "كلام أحد المتحدثين ناقص"),
        "WRONG_DIALECT" => ("it is not in the chosen dialect", "ليست باللهجة المختارة"),
        "DIALECT_LEAK" => ("the dialect's name slipped into the line", "اسم اللهجة دخل في النص"),
        "LISTENER_GENDER" => ("it speaks to a woman as to a man", "تخاطب امرأة بصيغة المذكر"),
        "GENDER" => ("the wording does not fit the speaker's gender", "الصياغة لا تناسب جنس المتحدث"),
        _ => return issue.to_owned(),
    };
    let text = if english { en } else { ar };
    if detail.is_empty() { text.to_owned() } else { format!("{text}: {detail}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_rule_catches_its_problem() {
        let lena = Character { name: "Lena".into(), gender: Gender::Female, source: "fandom".into(), ..Default::default() };
        let names = HashSet::from(["lena".to_owned()]);
        for (source, text, expected) in [
            ("Hi {name}, open the <b>gate</b>", "أهلاً {name}، افتح <b>البوابة</b>", None),
            ("Hi {name}", "أهلاً", Some("PLACEHOLDERS")),
            ("[Lena] Hi there", "أهلاً", Some("PLACEHOLDERS")),
            ("[Lena] Hi there", "[لينا] أهلاً", None),
            ("Hello there", "Hello there", Some("UNTRANSLATED")),
            ("Use the slingshot", "استخدم slingshot", Some("ENGLISH_LEFT:slingshot")),
            ("Lena plays on Xbox", "Lena بتلعب على Xbox", None),
            ("Hello there", "你好", Some("FOREIGN_SCRIPT")),
            ("Hello there", "2| أهلاً", Some("MODEL_CHATTER")),
            ("CC: [Lena] Hi\nNO_CC: Hi", "أهلاً", Some("CAPTION_PREFIX")),
            ("- Where are you?\n- I am here.", "- أنت فين؟", Some("MISSING_SPEAKER")),
            ("I'm so sorry about it", "أنا آسف جداً", Some("GENDER")),
            ("I'm so sorry about it", "أنا آسفة جداً", None),
            ("Are you ready?", "انت جاهز؟", None),
            ("A long sentence that says many things about the sea.", "بحر", Some("CUT_SHORT")),
        ] {
            let found = issues(source, text, Some(&lena), &names);
            assert_eq!(found.is_empty(), expected.is_none(), "{text}: {found:?}");
            if let Some(expected) = expected {
                assert!(found.iter().any(|f| f == expected), "{text}: {found:?}");
                assert_ne!(explain(expected, true), expected);
            }
        }
    }
}

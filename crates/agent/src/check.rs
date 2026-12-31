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
pattern!(HEADING, r"(?m)^[ \t*#]*ITEM[ \t]*\d+[ \t:*]*\r?$");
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
/// Everyday words of the dialects of `locale`, which show a line is colloquial
/// even without one of its marker words, and words only other dialects use,
/// which take that proof away. The first list has no word formal Arabic has.
fn colloquial(locale: &str) -> (&'static str, &'static str) {
    const SHARED: &str = "بس يلا اللي انتي انتو انتوا";
    match locale.rsplit(['-', '_']).next().unwrap_or_default() {
        "EG" => (
            "بس يلا اللي كتير انتي انتو انتوا عشان علشان مش مفيش فيش برضه برضو حاجة خالص بص ده دي دول",
            "مو شو ليش وين ايش وش هلق هون بدي بدك الحين دابا واش",
        ),
        "LB" | "SY" | "JO" | "PS" => (
            "بس يلا اللي كتير انتي انتو انتوا عشان مش مو شو ليش وين خالص",
            "ده دي دلوقتي عايز عايزة اوي ازاي برضه وش الحين دابا واش",
        ),
        "SA" | "AE" | "KW" | "QA" | "BH" | "OM" | "IQ" => (
            "بس يلا اللي انتي انتو انتوا عشان علشان مو شو ليش وين ايش خالص",
            "مش ده دي دلوقتي عايز عايزة اوي ازاي برضه هلق هون دابا واش",
        ),
        "MA" | "DZ" | "TN" | "LY" => (
            "بس يلا اللي انتي انتو انتوا وين",
            "مش مو شو ده دي دلوقتي عايز عايزة اوي ازاي برضه وش الحين هلق هون",
        ),
        _ => (SHARED, ""),
    }
}

/// Explicit formal Arabic markers that reveal MSA leaked into a colloquial dialect.
const MSA_MARKERS: &str = "هل سوف لم لن ماذا أين لماذا الذي التي الذين ليس ليست الآن هؤلاء أولئك بحاجة للمزيد";

const ABOUT_OTHERS: [&str; 14] =
    ["انت", "إنت", "أنت", "انتي", "إنتي", "أنتِ", "إنتِ", "هو", "هي", "إنك", "انك", "إنها", "إنه", "كنت"];

/// With someone being spoken to, a word of the other gender is likely about
/// them ("لو عايزة تعبري"), unless the speaker says "I", or it opens a statement
/// (not a question) in a line where the English speaker talks about themselves.
fn wrong_gender(text: &str, speaker: &Character, source: &str) -> bool {
    let said: Vec<String> = source.split(|c: char| !c.is_alphabetic()).map(str::to_ascii_lowercase).collect();
    let says = |list: &[&str]| said.iter().any(|w| list.contains(&w.as_str()));
    let addresses = says(&["you", "your", "ye", "yer", "thou", "thee", "thy"]);
    let feminine = match speaker.gender {
        Gender::Female => true,
        Gender::Male => false,
        _ => return false,
    };
    let split = |part: &'_ str| -> Vec<String> {
        part.split(|c: char| !c.is_alphanumeric() && c != '\u{650}').filter(|w| !w.is_empty()).map(str::to_owned).collect()
    };
    let mine = says(&["i"]);
    text.split_inclusive(['.', '!', '?', '؟', '…', '\n', '،', ',']).any(|part| {
        let question = part.ends_with(['?', '؟']);
        let words = split(part);
        words.iter().enumerate().any(|(at, word)| {
            let wrong = SELF.iter().any(|(male, female)| word == if feminine { male } else { female });
            let before = at.checked_sub(1).map(|i| words[i].as_str());
            let own = matches!(before, Some("أنا" | "انا" | "وأنا" | "وانا"));
            // An apology is one's own even without "I".
            let opens = at == 0 && !question && (mine || word.starts_with("آسف") && says(&["sorry"]));
            wrong && (own || opens || !addresses && !before.is_some_and(|w| ABOUT_OTHERS.contains(&w)))
        })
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
    let numbering = NUMBERING.is_match(text) && !NUMBERING.is_match(source);
    if numbering || HEADING.is_match(text) && !HEADING.is_match(source) || CHATTER.is_match(text) {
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
    if known.is_some_and(|s| wrong_gender(&bare_text, s, &bare_source)) {
        found.push("GENDER".into());
    }
    found
}

fn normalize_ar(word: &str) -> String {
    word.chars()
        .filter(|c| !matches!(c, '\u{64B}'..='\u{652}' | '\u{670}' | '\u{640}'))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            other => other,
        })
        .collect()
}

/// Remove Egyptian "face" idioms (`في وش`, `على وش`, `قدام وش`...) so `وش`
/// is not misclassified as Gulf interrogative "what".
fn strip_egyptian_face(text: &str) -> String {
    let mut out = text.to_owned();
    for phrase in ["في وش ", "فى وش ", "على وش ", "قدام وش ", "عن وش ", "من وش "] {
        out = out.replace(phrase, " ");
    }
    out
}

/// Arabic words (and short phrases), normalized for hamza/tashkeel and also tried
/// without an attached "and/so/with".
fn has_word<'a>(text: &str, list: impl Iterator<Item = &'a str> + Clone) -> bool {
    let norms: Vec<String> = list.map(normalize_ar).filter(|s| !s.is_empty()).collect();
    if norms.is_empty() {
        return false;
    }
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphabetic())
        .map(normalize_ar)
        .filter(|w| !w.is_empty())
        .collect();
    if words.iter().any(|w| {
        norms.iter().any(|m| {
            !m.contains(' ')
                && (m == w
                    || w.strip_prefix(['و', 'ف']).is_some_and(|rest| rest == m)
                    || (m.chars().count() >= 3 && w.strip_prefix('ب').is_some_and(|rest| rest == m)))
        })
    }) {
        return true;
    }
    let phrases: Vec<&str> = norms.iter().map(String::as_str).filter(|m| m.contains(' ')).collect();
    if phrases.is_empty() {
        return false;
    }
    let joined = format!(" {} ", words.join(" "));
    phrases.iter().any(|p| joined.contains(&format!(" {p} ")))
}

/// A line that ignored its dialect, names the dialect, or speaks to a woman as to a man.
/// `text` holds only what is said in that dialect.
pub(crate) fn voice_issues(source: &str, text: &str, accent: Option<&AccentProfile>, female_listener: bool) -> Vec<String> {
    let mut found = Vec::new();
    let words = text.split_whitespace().filter(|w| ARABIC.is_match(w)).count();
    let wrong = accent.is_some_and(|a| {
        let is_eg = a.locale.ends_with("EG");
        let checked_text = if is_eg { strip_egyptian_face(text) } else { text.to_owned() };
        let (everyday, others) = colloquial(&a.locale);
        // "Need" in formal Arabic, not the everyday word for a thing.
        let plain = checked_text.replace("بحاجة", " ").replace("حاجة إلى", " ").replace("حاجة الى", " ");
        let has_marker = !a.markers.is_empty() && has_word(&checked_text, a.markers.iter().map(String::as_str));
        let has_levantine_halla = !matches!(a.locale.rsplit(['-', '_']).next().unwrap_or_default(), "LB" | "SY" | "JO" | "PS")
            && checked_text.split(|c: char| !c.is_alphabetic()).any(|w| matches!(w, "هلأ" | "وهلأ" | "فهلأ"));
        let has_other_dialect = !a.markers.is_empty() && (has_word(&checked_text, others.split_whitespace()) || has_levantine_halla);
        let proven = has_word(&plain, everyday.split(' ')) && !has_other_dialect;
        let has_msa = has_word(&checked_text, MSA_MARKERS.split(' '));
        let forbidden = has_word(&checked_text, a.forbidden.iter().map(String::as_str));
        let missing = !a.markers.is_empty()
            && !has_marker
            && !proven
            && (has_other_dialect || has_msa || words >= 10);
        forbidden || missing
    });
    if wrong {
        found.push("WRONG_DIALECT".into());
    }
    let lower = source.to_lowercase();
    if has_word(text, "مصري صعيدي شامي إسكندراني خليجي مغاربي".split(' '))
        && !["egypt", "saidi", "levant", "alexandria", "gulf", "maghreb", "damascus", "syria"].iter().any(|w| lower.contains(w))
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
    fn another_dialects_words_do_not_pass_for_the_requested_one() {
        let accent = |locale: &str, marker: &str| AccentProfile { locale: locale.into(), markers: vec![marker.into()], ..Default::default() };
        let wrong = |locale: &str, marker: &str, text: &str| !voice_issues("x", text, Some(&accent(locale, marker)), false).is_empty();
        // Levantine asked of Egyptian, and Egyptian of Gulf and Maghrebi.
        assert!(wrong("ar-EG", "ده", "ليش ما تعرف إنه الأمر مو كتير صعب"));
        assert!(wrong("ar-SA", "الحين", "أنا مش قادر أصدق إن الباب اتقفل"));
        assert!(wrong("ar-MA", "دابا", "أنا مش قادر أصدق إن الباب اتقفل"));
        // Formal Arabic that happens to hold an everyday word's letters.
        assert!(wrong("ar-EG", "ده", "نحن في حاجة إلى المزيد من الوقت الآن"));
        assert!(wrong("ar-EG", "ده", "أنت بحاجة للمزيد من القوة قبل الدخول"));
        // The dialect's own everyday words still do without a marker.
        assert!(!wrong("ar-EG", "ده", "يلا بينا قبل ما الباب يتقفل علينا"));
        assert!(!wrong("ar-EG", "ده", "هات أي حاجة تنفعنا في الطريق الطويل"));
        assert!(!wrong("ar-LB", "هلق", "ما بعرف ليش الباب مسكر من زمان"));
        assert!(!wrong("ar-SA", "الحين", "ما أدري ليش الباب مقفل من زمان"));
        // Short natural colloquial line without an explicit marker should not be flagged.
        assert!(!wrong("ar-EG", "ده", "خلي بالك على نفسك يا صاحبي"));
        // Egyptian homonym "وش" (face) passes, Gulf interrogative "وش" fails.
        let mut eg = accent("ar-EG", "ده");
        eg.forbidden = vec!["وش".into()];
        assert!(voice_issues("x", "محدش يقدر يقف في وش الطاقم ده", Some(&eg), false).is_empty());
        assert!(!voice_issues("x", "وش تبغى تسوي هنا", Some(&eg), false).is_empty());
    }

    #[test]
    fn all_bundled_accent_examples_pass_voice_issues() {
        for accent in game_translation_lab_core::bundled_accents() {
            for (i, ex) in accent.examples.iter().enumerate() {
                let issues = voice_issues(&ex.source, &ex.target, Some(&accent), false);
                assert!(
                    issues.is_empty(),
                    "accent '{}' example #{} failed voice_issues: {:?} | target: {}",
                    accent.id,
                    i + 1,
                    issues,
                    ex.target
                );
            }
        }
    }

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
            // Feminine words said to a woman are not about the female speaker's opposite.
            ("If you want to cross, pay me", "لو عايز تعدي ادفعيلي", None),
            ("I am ready for you", "أنا جاهز ليك", Some("GENDER")),
            ("A long sentence that says many things about the sea.", "بحر", Some("CUT_SHORT")),
            // Her apology, although the line also speaks to someone.
            ("I'm sorry for what I did to you", "آسف على اللي عملته ليك", Some("GENDER")),
            ("I'm sorry for what I did to you", "آسفة على اللي عملته ليك", None),
            ("Sorry, you go first", "آسف، اتفضلي انتي", Some("GENDER")),
            ("I think you are ready", "أظن إنك جاهز", None),
            ("I am waiting. Are you ready?", "مستنية. جاهز؟", None),
            ("Hello there", "ITEM 2\nأهلاً", Some("MODEL_CHATTER")),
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

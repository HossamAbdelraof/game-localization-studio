#!/usr/bin/env python3
"""Zero-dependency validator for Game Translation Lab External Agent Packs.

Mirrors the Studio's Rust QA rules in:
  - crates/lab-core/src/lib.rs (protected_spans, validate_translation)
  - crates/agent/src/check.rs    (issues, voice_issues, advice)
  - crates/agent/src/lib.rs      (pages, split_wrapping, validate_line_qa)
  - crates/agent/src/agent_pack.rs (TSV header, escaping, metadata schema)

Usage:
  python validate_pack.py <pack_dir_or_tsv> [--json] [--max-errors 50]
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections import Counter
from pathlib import Path
from typing import Any

TSV_HEADER = "id\tkey\tspeaker\tdialect\tcontext\tsource\ttranslation"

# Regexes mirroring crates/agent/src/check.rs
RE_TOKENS = re.compile(
    r"</?[A-Za-z][^<>]*>|\{[^{}]*\}|%[-+#0]*\d*(\.\d+)?[a-zA-Z]"
    r"|\\[A-Za-z]+\[[^\]]*\]|\\[A-Za-z.|!<>^{}$\\]|\[[^\[\]]*\]"
)
RE_CC = re.compile(r"(?m)^\s*CC\s*:")
RE_NO_CC = re.compile(r"(?m)^\s*NO_CC\s*:")
RE_NUMBERING = re.compile(r"(?m)^\s*\d+\s*\||<<<\s*\d+\s*>>>")
RE_HEADING = re.compile(r"(?m)^[ \t*#]*ITEM[ \t]*\d+[ \t:*]*\r?$")
RE_FOREIGN = re.compile(r"[\u3040-\u30FF\u4E00-\u9FFF\uAC00-\uD7AF\u0400-\u04FF]")
RE_CHATTER = re.compile(
    r"(?i)^sure[,!]?\s+here|^here\s+(is|are)\s+the\s+translation|\bas an ai\b"
    r"|i cannot translate|إليك الترجمة|تفضل الترجمة|previous_draft|ask_user|question_ar"
)
RE_ENGLISH = re.compile(r"[A-Za-z]{2,}")
RE_ARABIC = re.compile(r"[\u0600-\u06FF]")
RE_TASHKEEL = re.compile(r"[\u064B-\u0652\u0670]")
RE_PRESHAPED = re.compile(r"[\uFB50-\uFDFF\uFE70-\uFEFC]")
RE_PAGE = re.compile(r"<h?page(=[^<>]*)?>")
RE_LEAD = re.compile(r"^(\s|</?[A-Za-z][^<>]*>)+")
RE_TRAIL = re.compile(r"(\s|</?[A-Za-z][^<>]*>)+$")
RE_WORD_CHARS = re.compile(r"[0-9A-Za-z\u0600-\u06FF\u0650_]+")
RE_WIKI_WORDS = re.compile(r"[A-Za-z]+")

KEEP_ENGLISH = {
    "nintendo", "switch", "xbox", "playstation", "steam", "epic", "discord",
    "youtube", "twitter", "windows", "wifi", "fps", "gps", "usb", "dvd",
    "cpu", "gpu", "api", "vip", "atm", "inc",
}

CUES = {
    "sighs", "sigh", "laughs", "laugh", "laughter", "gasps", "gasp",
    "groans", "grunts", "screams", "crying", "chuckles", "coughs",
    "whispers", "yells", "pants", "music", "applause", "silence",
    "static", "inaudible",
}

SELF_PAIRS = [
    ("آسف", "آسفة"), ("عايز", "عايزة"), ("متأكد", "متأكدة"), ("خايف", "خايفة"),
    ("تعبان", "تعبانة"), ("جاهز", "جاهزة"), ("مضطر", "مضطرة"), ("رايح", "رايحة"),
    ("مبسوط", "مبسوطة"), ("زعلان", "زعلانة"), ("حاسس", "حاسة"), ("فاهم", "فاهمة"),
    ("عارف", "عارفة"), ("شاكر", "شاكرة"),
]

ABOUT_OTHERS = {
    "انت", "إنت", "أنت", "انتي", "إنتي", "أنتِ", "إنتِ",
    "هو", "هي", "إنك", "انك", "إنها", "إنه", "كنت",
}

MSA_MARKERS = [
    "هل", "سوف", "لم", "لن", "ماذا", "أين", "لماذا",
    "الذي", "التي", "الذين", "ليس", "ليست", "الآن",
    "هؤلاء", "أولئك", "بحاجة", "للمزيد",
]

VALID_GENDERS = {"female", "male", "non_binary", "unknown"}

ADVICE = {
    "EMPTY": "Provide a non-empty translation.",
    "PLACEHOLDERS": "Copy every placeholder and markup token from source exactly, the same number of times.",
    "CAPTION_PREFIX": "Keep 'CC:' and 'NO_CC:' prefixes identical to source.",
    "MODEL_CHATTER": "Write only the translation without numbering, notes, or AI chatter.",
    "FOREIGN_SCRIPT": "Use Arabic letters only (remove CJK/Cyrillic/Hangul).",
    "TOO_LONG": "Keep the length closer to the source.",
    "CUT_SHORT": "Translate the complete text without dropping sentences.",
    "UNTRANSLATED": "Translate this line into Arabic.",
    "ENGLISH_LEFT": "Transliterate or translate leftover English words (unless in glossary/characters/KEEP_ENGLISH).",
    "MISSING_SPEAKER": "Keep every '- ' speaker line on its own line.",
    "GENDER": "Match self-reference words (e.g. آسف/آسفة، جاهز/جاهزة) to the speaker's gender.",
    "LISTENER_GENDER": "The listener is female: use feminine address (أيتها، أنتِ، يا سيدتي).",
    "WRONG_DIALECT": "Rewrite strictly in the assigned dialect using its words/grammar; avoid MSA or other-dialect leaks.",
    "DIALECT_LEAK": "Do not write the dialect's name inside the dialogue.",
    "TASHKEEL": "Remove Arabic vowel marks (tashkeel); game fonts often break on them.",
    "PRESHAPED_ARABIC": "Use logical UTF-8 Arabic letters, never pre-shaped Presentation Forms.",
    "TSV_FORMAT": "Keep exactly 7 tab-separated columns on one physical line (escape newlines as \\n).",
}


def tsv_unescape(text: str) -> str:
    out: list[str] = []
    i = 0
    n = len(text)
    while i < n:
        c = text[i]
        if c == "\\" and i + 1 < n:
            nxt = text[i + 1]
            if nxt == "n":
                out.append("\n")
            elif nxt == "r":
                out.append("\r")
            elif nxt == "t":
                out.append("\t")
            elif nxt == "\\":
                out.append("\\")
            else:
                out.append("\\")
                out.append(nxt)
            i += 2
        else:
            out.append(c)
            i += 1
    return "".join(out)


def _escape_end(text: str, start: int) -> int | None:
    if text[start] != "\\":
        return None
    n = len(text)
    after = start + 1
    while after < n and text[after].isascii() and text[after].isalpha():
        after += 1
    letters = after - (start + 1)
    if letters > 0 and after < n and text[after] == "[":
        close = text.find("]", after)
        return close + 1 if close != -1 else None
    if start + 1 < n:
        nxt = text[start + 1]
        if (nxt.isascii() and nxt.isalpha()) or nxt in ".|!<>^{}$\\":
            return start + 2
    return None


def _variable_end(text: str, start: int) -> int | None:
    if text[start] != "[":
        return None
    depth = 0
    end = None
    for idx in range(start, len(text)):
        ch = text[idx]
        if ch == "[":
            depth += 1
        elif ch == "]":
            depth -= 1
            if depth == 0:
                end = idx + 1
                break
    if end is None:
        return None
    inner = text[start + 1 : end - 1]
    if not inner:
        return None
    first = inner[0]
    if not ((first.isascii() and first.isalpha()) or first == "_"):
        return None
    allowed_punct = set("_.!:[]'\"")
    if not all((c.isascii() and c.isalnum()) or c in allowed_punct for c in inner):
        return None
    if inner in CUES:
        return None
    capitalized = (
        len(inner) >= 1
        and inner[0].isascii()
        and inner[0].isupper()
        and all(c.isascii() and c.islower() for c in inner[1:])
    )
    before = text[:start].rsplit("\n", 1)[-1].strip()
    opens_line = before == "" or before == "-" or before.endswith("CC:") or before.endswith(">")
    if capitalized and opens_line:
        return None
    return end


def _printf_end(text: str, start: int) -> int | None:
    n = len(text)
    i = start + 1
    pos_start = i
    while i < n and text[i].isascii() and text[i].isdigit():
        i += 1
    if i > pos_start and i < n and text[i] == "$":
        i += 1
    else:
        i = pos_start
    while i < n and text[i] in "-+#0'":
        i += 1
    while i < n and text[i].isascii() and text[i].isdigit():
        i += 1
    if i < n and text[i] == ".":
        i += 1
        while i < n and text[i].isascii() and text[i].isdigit():
            i += 1
    while i < n and text[i] in "hlLzjt":
        i += 1
    if i < n and text[i] in "diuoxXfFeEgGaAcsp":
        return i + 1
    return None


def protected_tokens(text: str) -> Counter[str]:
    tokens: Counter[str] = Counter()
    n = len(text)
    i = 0
    while i < n:
        ch = text[i]
        if ch == "{":
            double = i + 1 < n and text[i + 1] == "{"
            open_idx = i + 2 if double else i + 1
            close_str = "}}" if double else "}"
            rel = text.find(close_str, open_idx)
            if rel != -1:
                end = rel + len(close_str)
                min_len = 4 if double else 2
                if end - i > min_len:
                    tokens[text[i:end]] += 1
                    i = end
                    continue
        if ch == "<" and i + 1 < n:
            j = i + 2 if text[i + 1] == "/" else i + 1
            if j < n and ((text[j].isascii() and text[j].isalpha()) or text[j] == "!"):
                rel = text.find(">", j)
                if rel != -1:
                    end = rel + 1
                    tokens[text[i:end]] += 1
                    i = end
                    continue
        if ch == "%":
            end = _printf_end(text, i)
            if end is not None:
                tokens[text[i:end]] += 1
                i = end
                continue
        end = _escape_end(text, i)
        if end is None:
            end = _variable_end(text, i)
        if end is not None:
            tokens[text[i:end]] += 1
            i = end
            continue
        i += 1
    return tokens


def protected_tokens_changed(source: str, target: str) -> bool:
    before = protected_tokens(source)
    after = protected_tokens(target)
    for tok in set(before.keys()) | set(after.keys()):
        if tok.startswith("["):
            if source.count(tok) != target.count(tok):
                return True
        elif before[tok] != after[tok]:
            return True
    return False


def split_wrapping(source: str) -> tuple[str, str, str]:
    if "<hpage" in source:
        stripped = source.strip()
        start = len(source) - len(source.lstrip())
        return source[:start], stripped, source[start + len(stripped) :]
    m_lead = RE_LEAD.match(source)
    start = m_lead.end() if m_lead else 0
    tail_src = source[start:]
    m_trail = RE_TRAIL.search(tail_src)
    end = start + m_trail.start() if m_trail else len(source)
    return source[:start], source[start:end], source[end:]


def split_pages(text: str) -> list[tuple[str, str]]:
    if "<hpage" not in text:
        return [("", text)]
    out: list[tuple[str, str]] = []
    tag = ""
    at = 0
    for m in RE_PAGE.finditer(text):
        out.append((tag, text[at : m.start()]))
        tag = m.group(0)
        at = m.end()
    out.append((tag, text[at:]))
    return out


def normalize_ar(word: str) -> str:
    chars: list[str] = []
    for c in word:
        if ("\u064B" <= c <= "\u0652") or c in ("\u0670", "\u0640"):
            continue
        if c in ("أ", "إ", "آ", "ٱ"):
            chars.append("ا")
        else:
            chars.append(c)
    return "".join(chars)


def strip_egyptian_face(text: str) -> str:
    out = text
    for phrase in ("في وش ", "فى وش ", "على وش ", "قدام وش ", "عن وش ", "من وش "):
        out = out.replace(phrase, " ")
    return out


def colloquial(locale: str) -> tuple[list[str], list[str]]:
    shared = "بس يلا اللي انتي انتو انتوا"
    region = locale.replace("_", "-").rsplit("-", 1)[-1]
    if region == "EG":
        return (
            "بس يلا اللي كتير انتي انتو انتوا عشان علشان مش مفيش فيش برضه برضو حاجة خالص بص ده دي دول".split(),
            "مو شو ليش وين ايش وش هلق هون بدي بدك الحين دابا واش".split(),
        )
    if region in ("LB", "SY", "JO", "PS"):
        return (
            "بس يلا اللي كتير انتي انتو انتوا عشان مش مو شو ليش وين خالص".split(),
            "ده دي دلوقتي عايز عايزة اوي ازاي برضه وش الحين دابا واش".split(),
        )
    if region in ("SA", "AE", "KW", "QA", "BH", "OM", "IQ"):
        return (
            "بس يلا اللي انتي انتو انتوا عشان علشان مو شو ليش وين ايش خالص".split(),
            "مش ده دي دلوقتي عايز عايزة اوي ازاي برضه هلق هون دابا واش".split(),
        )
    if region in ("MA", "DZ", "TN", "LY"):
        return (
            "بس يلا اللي انتي انتو انتوا وين".split(),
            "مش مو شو ده دي دلوقتي عايز عايزة اوي ازاي برضه وش الحين هلق هون".split(),
        )
    return shared.split(), []


def alpha_words(text: str) -> list[str]:
    buf: list[str] = []
    words: list[str] = []
    for c in text:
        if c.isalpha():
            buf.append(c)
        elif buf:
            words.append("".join(buf))
            buf = []
    if buf:
        words.append("".join(buf))
    return words


def has_word(text: str, candidates: list[str]) -> bool:
    norms = [normalize_ar(s) for s in candidates if normalize_ar(s)]
    if not norms:
        return False
    words = [normalize_ar(w) for w in alpha_words(text)]
    words = [w for w in words if w]
    for w in words:
        for m in norms:
            if " " not in m:
                if m == w:
                    return True
                if len(w) > 1 and w[0] in ("و", "ف") and w[1:] == m:
                    return True
                if len(m) >= 3 and w.startswith("ب") and w[1:] == m:
                    return True
    phrases = [m for m in norms if " " in m]
    if not phrases:
        return False
    joined = f" {' '.join(words)} "
    return any(f" {p} " in joined for p in phrases)


def wrong_gender(text: str, gender: str, source: str) -> bool:
    if gender == "female":
        feminine = True
    elif gender == "male":
        feminine = False
    else:
        return False
    said = [w.lower() for w in alpha_words(source)]
    addresses = any(w in said for w in ("you", "your", "ye", "yer", "thou", "thee", "thy"))
    mine = "i" in said
    parts = re.split(r"(?<=[.!?؟…\n،,])", text)
    for part in parts:
        if not part:
            continue
        question = part.endswith(("?", "؟"))
        words = [w for w in re.split(r"[^\w\u0650]+", part) if w]
        for at, word in enumerate(words):
            wrong = any(word == (m if feminine else f) for m, f in SELF_PAIRS)
            if not wrong:
                continue
            before = words[at - 1] if at > 0 else None
            own = before in ("أنا", "انا", "وأنا", "وانا")
            opens = at == 0 and not question and (mine or (word.startswith("آسف") and "sorry" in said))
            if own or opens or (not addresses and before not in ABOUT_OTHERS):
                return True
    return False


def check_core_issues(
    source: str,
    text: str,
    speaker: dict[str, Any] | None,
    allowed_names: set[str],
) -> list[str]:
    found: list[str] = []
    if not text.strip():
        return ["EMPTY"]
    if protected_tokens_changed(source, text) or source.count("[") != text.count("["):
        found.append("PLACEHOLDERS")
    if (RE_CC.search(source) and not RE_CC.search(text)) or (
        RE_NO_CC.search(source) and not RE_NO_CC.search(text)
    ):
        found.append("CAPTION_PREFIX")
    numbering = bool(RE_NUMBERING.search(text)) and not bool(RE_NUMBERING.search(source))
    if numbering or (RE_HEADING.search(text) and not RE_HEADING.search(source)) or RE_CHATTER.search(text):
        found.append("MODEL_CHATTER")
    if RE_FOREIGN.search(text) and not RE_FOREIGN.search(source):
        found.append("FOREIGN_SCRIPT")

    bare_source = RE_TOKENS.sub(" ", source).strip()
    bare_text = RE_TOKENS.sub(" ", text).strip()
    from_len, to_len = len(bare_source), len(bare_text)
    if from_len > 0 and to_len > max((from_len * 7) // 2, from_len + 80):
        found.append("TOO_LONG")
    if from_len >= 35 and to_len * 100 < from_len * 22:
        found.append("CUT_SHORT")

    if len(RE_ENGLISH.findall(bare_source)) >= 2 and not RE_ARABIC.search(bare_text):
        found.append("UNTRANSLATED")
    else:
        for m in RE_ENGLISH.finditer(bare_text):
            w = m.group(0)
            lower = w.lower()
            code = len(w) <= 4 and w.isascii() and w.isupper()
            if len(w) > 2 and not code and lower not in allowed_names and lower not in KEEP_ENGLISH:
                found.append(f"ENGLISH_LEFT:{w}")
                break

    src_speakers = sum(1 for ln in source.splitlines() if ln.lstrip().startswith("-"))
    txt_speakers = sum(1 for ln in text.splitlines() if ln.lstrip().startswith("-"))
    if src_speakers >= 2 and txt_speakers < 2:
        found.append("MISSING_SPEAKER")

    if (
        speaker
        and (speaker.get("confirmed") or speaker.get("source", "") != "text")
        and src_speakers < 2
        and "<hpage" not in source
    ):
        if wrong_gender(bare_text, str(speaker.get("gender", "unknown")).lower(), bare_source):
            found.append("GENDER")
    return found


def check_voice_issues(
    source: str,
    text: str,
    accent: dict[str, Any] | None,
    female_listener: bool,
) -> list[str]:
    found: list[str] = []
    words = sum(1 for w in text.split() if RE_ARABIC.search(w))
    if accent:
        locale = str(accent.get("locale", ""))
        markers = [str(x) for x in accent.get("markers", []) if str(x).strip()]
        forbidden = [str(x) for x in accent.get("forbidden", []) if str(x).strip()]
        is_eg = locale.endswith("EG")
        checked = strip_egyptian_face(text) if is_eg else text
        everyday, others = colloquial(locale)
        plain = checked.replace("بحاجة", " ").replace("حاجة إلى", " ").replace("حاجة الى", " ")
        has_marker = bool(markers) and has_word(checked, markers)
        region = locale.replace("_", "-").rsplit("-", 1)[-1]
        has_levantine_halla = region not in ("LB", "SY", "JO", "PS") and any(
            w in ("هلأ", "وهلأ", "فهلأ") for w in alpha_words(checked)
        )
        has_other = bool(markers) and (has_word(checked, others) or has_levantine_halla)
        proven = has_word(plain, everyday) and not has_other
        has_msa = has_word(checked, MSA_MARKERS)
        is_forbidden = has_word(checked, forbidden)
        missing = bool(markers) and not has_marker and not proven and (has_other or has_msa or words >= 10)
        if is_forbidden or missing:
            found.append("WRONG_DIALECT")

    lower = source.lower()
    if has_word(text, "مصري صعيدي شامي إسكندراني خليجي مغاربي".split()) and not any(
        w in lower for w in ("egypt", "saidi", "levant", "alexandria", "gulf", "maghreb", "damascus", "syria")
    ):
        found.append("DIALECT_LEAK")

    addressed = any(w in lower for w in ("you", "child", "spider"))
    if female_listener and addressed and (
        has_word(text, ["أيها"]) or "يا سيدي " in text or text.endswith("يا سيدي")
    ):
        found.append("LISTENER_GENDER")
    return found


def canonical_name(name: str) -> str:
    return "".join(c.lower() for c in name if c.isalnum())


def load_json(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8-sig"))


def parse_glossary_terms(glossary_data: Any) -> list[tuple[str, str]]:
    terms: list[tuple[str, str]] = []
    if isinstance(glossary_data, dict):
        for item in glossary_data.get("terms", []) or []:
            if isinstance(item, dict):
                t = str(item.get("term", "")).strip()
                tr = str(item.get("translation", "")).strip()
                if t and tr:
                    terms.append((t, tr))
        raw = str(glossary_data.get("raw", "") or "")
        for line in raw.splitlines():
            for sep in ("=", ":"):
                if sep in line:
                    t, tr = line.split(sep, 1)
                    t, tr = t.strip(), tr.strip()
                    if t and tr:
                        terms.append((t, tr))
                    break
    return terms


def find_speaker_from_key(
    key: str,
    characters: list[dict[str, Any]],
) -> dict[str, Any] | None:
    key_lower = key.lower()
    best_len = 0
    best_char: dict[str, Any] | None = None
    for ch in characters:
        candidates = [str(ch.get("name", ""))] + [str(a) for a in (ch.get("aliases") or [])]
        for raw in candidates:
            alias = raw.strip().lower()
            if len(alias) < 3:
                continue
            pat = r"(?<![a-z0-9])" + re.escape(alias) + r"(?![a-z0-9])"
            if re.search(pat, key_lower) and len(alias) > best_len:
                best_len = len(alias)
                best_char = ch
    return best_char


def resolve_dialect_id(
    row_dialect: str,
    character: dict[str, Any] | None,
    casting: dict[str, Any],
    context: str,
    accents: dict[str, dict[str, Any]],
) -> str:
    # 1. Explicit column value if valid or present
    if character:
        char_accent = str(character.get("accent", "") or "").strip()
        groups = [str(g).strip().lower() for g in (character.get("groups") or []) if str(g).strip()]
        place = str(character.get("place", "") or "").strip().lower()
    else:
        char_accent = ""
        groups = []
        place = ""

    group_map = {str(k).strip().lower(): str(v).strip() for k, v in (casting.get("group_accents") or {}).items()}
    place_map = {str(k).strip().lower(): str(v).strip() for k, v in (casting.get("place_accents") or {}).items()}
    priority = [s for s in (casting.get("priority") or []) if s in ("character", "group", "place")]
    for scope in ("character", "group", "place"):
        if scope not in priority:
            priority.append(scope)

    resolved = ""
    if character:
        for scope in priority:
            hit = ""
            if scope == "character":
                hit = char_accent
            elif scope == "group":
                for g in groups:
                    if g in group_map and group_map[g]:
                        hit = group_map[g]
                        break
            elif scope == "place":
                if place and place in place_map and place_map[place]:
                    hit = place_map[place]
            if hit:
                resolved = hit
                break

    if not resolved and row_dialect.strip():
        resolved = row_dialect.strip()
    if not resolved:
        default_id = str(casting.get("default_accent_id", "") or "").strip()
        if default_id:
            resolved = default_id
    if not resolved and "cat:items" in context and "modern_standard" in accents:
        resolved = "modern_standard"
    return resolved


def find_player(characters: list[dict[str, Any]], manifest: dict[str, Any]) -> dict[str, Any] | None:
    target = str(manifest.get("player_character", "") or "").strip()
    if target:
        tc = canonical_name(target)
        for c in characters:
            if canonical_name(str(c.get("name", ""))) == tc:
                return c
    for c in characters:
        role = str(c.get("role", "") or "").lower()
        groups = [str(g).lower() for g in (c.get("groups") or [])]
        if any(k in role for k in ("protagonist", "player", "hero", "main character")) or any(
            k in groups for k in ("player", "protagonist")
        ):
            return c
    return None


def validate_metadata(
    pack_dir: Path,
    accents: dict[str, dict[str, Any]],
) -> tuple[list[dict[str, Any]], dict[str, Any], list[tuple[str, str]], dict[str, Any], list[str]]:
    errors: list[str] = []
    characters: list[dict[str, Any]] = []
    casting: dict[str, Any] = {}
    glossary_terms: list[tuple[str, str]] = []
    manifest: dict[str, Any] = {}

    manifest_path = pack_dir / "manifest.json"
    if manifest_path.is_file():
        try:
            data = load_json(manifest_path)
            if not isinstance(data, dict):
                errors.append("manifest.json: root must be a JSON object")
            else:
                manifest = data
        except Exception as exc:
            errors.append(f"manifest.json: invalid JSON ({exc})")

    chars_path = pack_dir / "characters.json"
    if chars_path.is_file():
        try:
            data = load_json(chars_path)
            if not isinstance(data, list):
                errors.append("characters.json: root must be a JSON array")
            else:
                for idx, item in enumerate(data):
                    if not isinstance(item, dict) or not str(item.get("name", "")).strip():
                        errors.append(f"characters.json[{idx}]: missing non-empty 'name'")
                        continue
                    gender = str(item.get("gender", "unknown") or "unknown").lower()
                    if gender not in VALID_GENDERS:
                        errors.append(
                            f"characters.json[{idx}] ({item.get('name')}): invalid gender '{gender}' "
                            f"(use {sorted(VALID_GENDERS)})"
                        )
                    acc_id = str(item.get("accent", "") or "").strip()
                    if acc_id and accents and acc_id not in accents:
                        errors.append(
                            f"characters.json[{idx}] ({item.get('name')}): unknown dialect '{acc_id}'"
                        )
                    characters.append(item)
        except Exception as exc:
            errors.append(f"characters.json: invalid JSON ({exc})")

    glossary_path = pack_dir / "glossary.json"
    if glossary_path.is_file():
        try:
            data = load_json(glossary_path)
            if not isinstance(data, dict):
                errors.append("glossary.json: root must be a JSON object")
            else:
                glossary_terms = parse_glossary_terms(data)
        except Exception as exc:
            errors.append(f"glossary.json: invalid JSON ({exc})")

    casting_path = pack_dir / "casting.json"
    if casting_path.is_file():
        try:
            data = load_json(casting_path)
            if not isinstance(data, dict):
                errors.append("casting.json: root must be a JSON object")
            else:
                casting = data
                def_id = str(casting.get("default_accent_id", "") or "").strip()
                if def_id and accents and def_id not in accents:
                    errors.append(f"casting.json: unknown default_accent_id '{def_id}'")
                for field in ("group_accents", "place_accents"):
                    mapping = casting.get(field) or {}
                    if not isinstance(mapping, dict):
                        errors.append(f"casting.json: '{field}' must be an object")
                        continue
                    for k, v in mapping.items():
                        val = str(v or "").strip()
                        if val and accents and val not in accents:
                            errors.append(f"casting.json: {field}.{k} references unknown dialect '{val}'")
        except Exception as exc:
            errors.append(f"casting.json: invalid JSON ({exc})")

    return characters, casting, glossary_terms, manifest, errors


def load_dialects(pack_dir: Path) -> dict[str, dict[str, Any]]:
    accents: dict[str, dict[str, Any]] = {}
    d_dir = pack_dir / "dialects"
    if not d_dir.is_dir():
        return accents
    for p in sorted(d_dir.glob("*.json")):
        try:
            data = load_json(p)
            profile = data.get("profile", data) if isinstance(data, dict) else None
            if isinstance(profile, dict) and profile.get("id"):
                accents[str(profile["id"])] = profile
        except Exception:
            continue
    return accents


def main() -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")

    parser = argparse.ArgumentParser(description="Validate a Game Translation Lab Agent Pack.")
    parser.add_argument("path", help="Pack directory or single .tsv shard file")
    parser.add_argument("--json", action="store_true", help="Print JSON report")
    parser.add_argument("--max-errors", type=int, default=60, help="Max errors to print in text mode")
    args = parser.parse_args()

    target = Path(args.path).resolve()
    if target.is_file():
        tsv_files = [target]
        pack_dir = target.parent.parent if target.parent.name.lower() == "shards" else target.parent
    elif target.is_dir():
        pack_dir = target
        shards_dir = pack_dir / "shards"
        search_dir = shards_dir if shards_dir.is_dir() else pack_dir
        tsv_files = sorted(p for p in search_dir.iterdir() if p.is_file() and p.suffix.lower() == ".tsv")
    else:
        print(f"ERROR: path does not exist: {target}", file=sys.stderr)
        return 2

    if not tsv_files:
        print(f"ERROR: no .tsv shard files found under {target}", file=sys.stderr)
        return 2

    accents = load_dialects(pack_dir)
    characters, casting, glossary_terms, manifest, meta_errors = validate_metadata(pack_dir, accents)

    chars_by_canon: dict[str, dict[str, Any]] = {}
    allowed_names: set[str] = set()
    for ch in characters:
        name = str(ch.get("name", ""))
        chars_by_canon[canonical_name(name)] = ch
        for w in RE_WIKI_WORDS.findall(name):
            allowed_names.add(w.lower())
        for alias in ch.get("aliases") or []:
            chars_by_canon[canonical_name(str(alias))] = ch
            for w in RE_WIKI_WORDS.findall(str(alias)):
                allowed_names.add(w.lower())
    for _, tr in glossary_terms:
        for w in RE_WIKI_WORDS.findall(tr):
            allowed_names.add(w.lower())
        for tok in tr.split():
            cleaned = "".join(c for c in tok if c.isalnum()).lower()
            if cleaned:
                allowed_names.add(cleaned)

    player = find_player(characters, manifest)
    player_gender = str(player.get("gender", manifest.get("player_gender", "unknown"))).lower() if player else str(manifest.get("player_gender", "unknown")).lower()
    player_female = player_gender == "female"
    player_name = str(player.get("name", manifest.get("player_character", ""))) if player else str(manifest.get("player_character", ""))
    player_dialect_id = str(manifest.get("player_dialect", "") or "").strip()
    if player and not player_dialect_id:
        player_dialect_id = resolve_dialect_id("", player, casting, "", accents)
    player_accent = accents.get(player_dialect_id) if player_dialect_id else None

    translated = 0
    passed = 0
    failed = 0
    skipped = 0
    errors: list[dict[str, Any]] = []

    for err in meta_errors:
        errors.append({"file": "metadata", "row": 0, "id": None, "codes": ["METADATA"], "detail": err})

    for tsv_path in tsv_files:
        rel_name = tsv_path.name
        raw_text = tsv_path.read_text(encoding="utf-8-sig")
        for line_idx, raw_line in enumerate(raw_text.splitlines()):
            row_num = line_idx + 1
            trimmed = raw_line.rstrip("\r")
            if not trimmed.strip():
                continue
            if line_idx == 0:
                if trimmed != TSV_HEADER:
                    errors.append({
                        "file": rel_name,
                        "row": row_num,
                        "id": None,
                        "codes": ["TSV_FORMAT"],
                        "detail": f"Unexpected header (expected: {TSV_HEADER})",
                    })
                continue
            cols = trimmed.split("\t")
            if len(cols) == 6:
                skipped += 1
                continue
            if len(cols) != 7:
                errors.append({
                    "file": rel_name,
                    "row": row_num,
                    "id": cols[0].strip() if cols else None,
                    "codes": ["TSV_FORMAT"],
                    "detail": f"Expected 7 TSV columns, got {len(cols)}",
                })
                failed += 1
                continue

            entry_id = cols[0].strip()
            if not entry_id.isdigit():
                errors.append({
                    "file": rel_name,
                    "row": row_num,
                    "id": entry_id,
                    "codes": ["TSV_FORMAT"],
                    "detail": f"Non-integer entry id '{entry_id}'",
                })
                failed += 1
                continue

            entry_key = tsv_unescape(cols[1]).strip()
            speaker_name = tsv_unescape(cols[2]).strip()
            row_dialect = tsv_unescape(cols[3]).strip()
            context = tsv_unescape(cols[4])
            source = tsv_unescape(cols[5])
            translation = tsv_unescape(cols[6])

            if not translation.strip():
                skipped += 1
                continue

            translated += 1
            row_issues: list[str] = []

            if RE_TASHKEEL.search(translation):
                row_issues.append("TASHKEEL")
            if RE_PRESHAPED.search(translation):
                row_issues.append("PRESHAPED_ARABIC")

            character = chars_by_canon.get(canonical_name(speaker_name)) if speaker_name else None
            if character is None and entry_key:
                character = find_speaker_from_key(entry_key, characters)
                if character is not None and not speaker_name:
                    speaker_name = str(character.get("name", ""))
            dialect_id = resolve_dialect_id(row_dialect, character, casting, context, accents)
            accent = accents.get(dialect_id) if dialect_id else None

            lead, core_src, trail = split_wrapping(source)
            _, core_tr, _ = split_wrapping(translation)
            checked_tr = core_tr if core_tr.strip() else translation.strip()

            core_issues = check_core_issues(core_src, checked_tr, character, allowed_names)
            row_issues.extend(core_issues)

            if lead or trail:
                full_issues = check_core_issues(source, translation, character, allowed_names)
                if "PLACEHOLDERS" in full_issues and "PLACEHOLDERS" not in row_issues:
                    row_issues.append("PLACEHOLDERS")

            others_src = " ".join(p[1] for p in split_pages(core_src) if not p[0].startswith("<hpage"))
            others_tr = " ".join(p[1] for p in split_pages(checked_tr) if not p[0].startswith("<hpage"))
            hears_female = player_female and (not player_name or canonical_name(player_name) != canonical_name(speaker_name))
            row_issues.extend(check_voice_issues(others_src, others_tr, accent, hears_female))

            own_src = " ".join(p[1] for p in split_pages(core_src) if p[0].startswith("<hpage"))
            own_tr = " ".join(p[1] for p in split_pages(checked_tr) if p[0].startswith("<hpage"))
            for vi in check_voice_issues(own_src, own_tr, player_accent, False):
                if vi not in row_issues:
                    row_issues.append(vi)

            # Deduplicate preserving order
            deduped = list(dict.fromkeys(row_issues))
            if deduped:
                failed += 1
                errors.append({
                    "file": rel_name,
                    "row": row_num,
                    "id": int(entry_id),
                    "codes": deduped,
                    "detail": "; ".join(
                        ADVICE.get(code.split(":", 1)[0], code) for code in deduped
                    ),
                })
            else:
                passed += 1

    ok = failed == 0 and len(meta_errors) == 0
    if args.json:
        print(json.dumps({
            "ok": ok,
            "files": len(tsv_files),
            "translated": translated,
            "passed": passed,
            "failed": failed,
            "skipped": skipped,
            "metadata_errors": len(meta_errors),
            "errors": errors,
        }, ensure_ascii=False, indent=2))
    else:
        meta_status = "OK" if not meta_errors else f"{len(meta_errors)} error(s)"
        print(
            f"Agent Pack Validation: {'PASS' if ok else 'FAIL'} | "
            f"Files: {len(tsv_files)} | Translated: {translated} | "
            f"Passed: {passed} | Failed: {failed} | Skipped: {skipped} | "
            f"Metadata: {meta_status}"
        )
        for item in errors[: max(0, args.max_errors)]:
            loc = f"{item['file']}:{item['row']}"
            if item["id"] is not None:
                loc += f" (id={item['id']})"
            print(f"  - {loc}: [{', '.join(item['codes'])}] -> {item['detail']}")
        if len(errors) > args.max_errors:
            print(f"  ... and {len(errors) - args.max_errors} more error(s)")

    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())

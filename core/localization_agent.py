"""Context-aware LangChain Game Localization Agent with auto character discovery, harness eval loop, and HITL questions."""

from __future__ import annotations

import datetime
import json
import os
import re
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from typing import Any

from pydantic import BaseModel, Field

from .categorizer import classify_entry
from .entity_discovery import (
    extract_local_candidates,
    fetch_fandom_wiki_data,
    fetch_wikipedia_fallback,
    merge_entity_registries,
    migrate_agent_state,
)
from .project_store import ProjectStore
from .text_compact import (
    _HTML_TAG_RE,
    _VAR_RE,
    _strip_think_blocks,
    check_translation_quality,
    filter_glossary_for_batch,
    is_translatable,
    natural_sort_key,
    prepare_for_llm,
    restore_from_llm,
)

# Universal engine/UI structural words only (game-specific events/objects are discovered by the Agent!)
_NON_CHARACTER_WORDS = {
    "line", "intro", "outro", "boss", "bossfight", "room", "main", "menu", "world", "walk",
    "jump", "button", "key", "keys", "text", "part", "start", "end", "final", "left", "right",
    "upper", "lower", "middle", "midway", "back", "front", "open", "close", "side", "both",
    "unknown", "voice", "voiceover", "recording", "scene", "level", "area", "zone", "gate",
    "door", "wall", "floor", "roof", "music", "sound", "audio", "video", "movie", "entrance",
    "exit", "approach", "landing", "crash", "fight", "ride", "climb", "swim", "puzzle", "hint",
    "tip", "tutorial", "help", "info", "note", "notes", "letter", "book", "page", "card",
    "item", "tool", "skill", "ui", "hud", "gui", "sfx", "vo", "cs", "vl", "db", "sb", "cc",
    "no", "all", "one", "two", "three", "first", "second", "third", "new", "old", "big",
    "small", "dark", "light", "default", "player", "players", "enemy", "enemies", "narrator",
    "speaker", "announcer", "system", "title", "subtitle", "label", "prompt", "action",
    "event", "state", "status", "error", "warning", "confirm", "cancel", "yes", "ok", "okay",
    "done", "next", "prev", "skip", "pause", "resume", "quit", "save", "load", "options",
    "settings", "controls", "credits", "copyright", "generic", "dialogue", "complete",
}

_SAFE_EN_TOKENS = {
    "cc", "no_cc", "tv", "ai", "vr", "pc", "ui", "hd", "fps", "gps", "usb", "dvd",
    "cpu", "gpu", "ram", "api", "vip", "atm", "nintendo", "switch", "xbox", "playstation",
    "steam", "epic", "discord", "youtube", "twitter", "inc", "tm", "ok", "dj", "mc", "id",
}

_MALE_TITLE_CLUES = re.compile(r"\b(?:mr\.?|sir|king|prince|father|dad|papa|boy|man|brother|uncle|husband|son|grandpa)\b", re.IGNORECASE)
_FEMALE_TITLE_CLUES = re.compile(r"\b(?:mrs\.?|ms\.?|miss|lady|queen|princess|mother|mom|mama|girl|woman|sister|aunt|wife|daughter|grandma)\b", re.IGNORECASE)

# High-precision Arabic first-person self-reference words (exclude 'سعيد' proper name collision)
_AR_FEM_SELF = re.compile(r"(?:^|[\s،.!؟])(آسفة|عايزة|متأكدة|خايفة|تعبانة|جاهزة|مضطرة|رايحة|مبسوطة|زعلانة|حاسة|فاهمة|عارفة|شاكرة)(?=$|[\s،.!؟])")
_AR_MASC_SELF = re.compile(r"(?:^|[\s،.!؟])(آسف|عايز|متأكد|خايف|تعبان|جاهز|مضطر|رايح|مبسوط|زعلان|حاسس|فاهم|عارف|شاكر)(?=$|[\s،.!؟])")
_OTHER_PERSON_PREFIX = re.compile(r"(?:انت|إنت|انتي|إنتِ|انتَ|أنت|أنتِ|هو|هي|إنك|انك|إنها|انها|إنه|انه)\s*$")
_PROMPT_ECHO_RE = re.compile(
    r"(?:repair\s+round\s*\d|جولة\s+الإصلاح|critique\s+failed|fix\s+only\s+this|previous\s+draft|<<<\s*\d+\s*>>>|\[scene\s*:)",
    re.IGNORECASE,
)


class LineTranslationItem(BaseModel):
    """Strict Pydantic schema for one localized game string (eliminates marker/scene bleed)."""

    id: int = Field(description="Exact 1-based item id from the input JSON batch.")
    translation: str = Field(default="", description="ONLY the localized target string. Never include scene headers, ids, or notes.")
    ask_user: bool = Field(default=False, description="Set true ONLY if genuinely ambiguous.")
    question_ar: str = Field(default="", description="Short Arabic question for the user when ask_user is true.")


class BatchTranslationOutput(BaseModel):
    """Strict Pydantic container for a batch of localized items."""

    items: list[LineTranslationItem] = Field(default_factory=list)

_BLOCK_RE = re.compile(r"<<<\s*(\d+)\s*>>>([\s\S]*?)(?=<<<\s*\d+\s*>>>|$)")
_ASK_LINE_RE = re.compile(r"^\s*\?ASK\s*:\s*(.+)$", re.IGNORECASE | re.MULTILINE)
_DRAFT_LINE_RE = re.compile(r"^\s*DRAFT\s*:\s*([\s\S]*)$", re.IGNORECASE | re.MULTILINE)
_BRACKET_SPEAKER_RE = re.compile(r"\[([A-Z][A-Za-z0-9 .'-]{1,28})\]")
# Generic game-agnostic fallback regex (overridden dynamically by Agent-generated key_speaker_regex!)
_DEFAULT_KEY_SPEAKER_RE = re.compile(r"(?:^|_)(?P<name>[A-Z][a-zA-Z]{2,20})(?=_\d{2,4}::)", re.ASCII)


def _safe_compile_speaker_regex(pattern: str, sample_keys: list[str] | None = None) -> re.Pattern[str] | None:
    """Safely compile an agent-generated speaker regex and reject obviously broken patterns."""
    pat = (pattern or "").strip()
    if not pat or len(pat) > 220:
        return None
    try:
        rx = re.compile(pat, re.ASCII)
    except re.error:
        return None
    # Must match non-empty text via named group 'name' or capture group 1
    if "name" not in rx.groupindex and rx.groups < 1:
        return None
    # Reject degenerate regex that matches empty string
    if rx.search(""):
        return None
    # Optional sanity check against sample keys
    if sample_keys:
        hits = 0
        for k in sample_keys:
            m = rx.search(k)
            if m:
                val = (m.group("name") if "name" in rx.groupindex else m.group(1)) or ""
                if 2 <= len(val.strip()) <= 28:
                    hits += 1
        if hits == 0:
            return None
    return rx


def _fetch_wiki_game_summary(game_name: str, timeout: float = 5.0) -> str:
    """Optional zero-key Wikipedia REST/MediaWiki lookup for game character context (graceful offline fallback)."""
    import urllib.parse
    import urllib.request

    q = (game_name or "").strip()
    if not q or len(q) < 2:
        return ""
    try:
        params = urllib.parse.urlencode({
            "action": "query",
            "list": "search",
            "srsearch": f"{q} video game",
            "format": "json",
            "srlimit": 3,
        })
        req = urllib.request.Request(
            f"https://en.wikipedia.org/w/api.php?{params}",
            headers={"User-Agent": "GameLocalizationStudio/0.1 (local tool)"},
        )
        with urllib.request.urlopen(req, timeout=timeout) as r:
            sdata = json.loads(r.read().decode("utf-8"))
        hits = (sdata.get("query") or {}).get("search") or []
        if not hits:
            return ""
        q_tokens = set(re.findall(r"[a-z0-9]+", q.lower()))
        best_title = ""
        for h in hits:
            t = str(h.get("title") or "")
            t_tokens = set(re.findall(r"[a-z0-9]+", t.lower()))
            if q_tokens and len(q_tokens & t_tokens) >= max(1, (len(q_tokens) + 1) // 2):
                best_title = t
                break
        if not best_title:
            return ""
        enc = urllib.parse.quote(best_title.replace(" ", "_"))
        req2 = urllib.request.Request(
            f"https://en.wikipedia.org/api/rest_v1/page/summary/{enc}",
            headers={"User-Agent": "GameLocalizationStudio/0.1 (local tool)"},
        )
        with urllib.request.urlopen(req2, timeout=timeout) as r2:
            pdata = json.loads(r2.read().decode("utf-8"))
        extract = (pdata.get("extract") or "").strip()
        return f"Wikipedia ({best_title}): {extract[:1000]}" if extract else ""
    except Exception:
        return ""


# Shared constant prompt so BOTH the live agent AND the UI Prompt Inspector display the exact same text
_DISCOVERY_SYSTEM_PROMPT = (
    "You are a game-agnostic Localization Engineer Agent analyzing a video game's extracted dialogue keys, lines, and optional wiki dossier.\n"
    "YOUR RESPONSIBILITIES (use reasoning, NOT brittle rules):\n"
    "1. Infer the key naming pattern and write a SAFE Python regex (`key_speaker_regex`) with named group (?P<name>...) "
    "matching ONLY real speaker names in keys (NOT scenes, locations, props, or events). If keys don't encode speakers, set \"\".\n"
    "2. Identify TRUE characters seen in the samples/wiki, MERGE semantic aliases & spelling/spacing variants "
    "(e.g. 'Dr.Hakim' + 'Dr. Hakim', 'TowerVacuum' + 'Vacuum', nicknames/titles) into one canonical entry with `aliases: [...]`, "
    "and infer `gender` ('male'|'female'|'neutral'|'unknown'), `role`, `confidence`, and concise `arabic_name`.\n"
    "3. Classify non-character items (`events_or_objects_to_ignore`) as objects, rooms, locations, actions, UI terms, or stage directions.\n"
    "Return STRICT JSON ONLY:\n"
    '{"dialogue_pattern_note":"...","key_speaker_regex":"...","characters":[{"name":"...","aliases":["..."],"arabic_name":"...","gender":"unknown","role":"unknown","confidence":"low"}],"events_or_objects_to_ignore":[{"name":"...","kind":"location|event|object|ui"}]}'
)

AGENT_TOOL_SPECS: list[dict[str, Any]] = [
    {
        "name": "search_game_wiki",
        "category": "online",
        "label_ar": "البحث في مكتبة اللعبة (Fandom / Wikipedia)",
        "description_ar": "يبحث ديناميكياً في Fandom MediaWiki API (مع أولوية تصنيفات الجزء الفرعي) أو Wikipedia لجلب الشخصيات، الجنس، الأدوار، وقائمة الأماكن/الأحداث المستبعدة مع تحقق تطابق وكاش محلي 7 أيام.",
        "parameters": ["game_name: str"],
    },
    {
        "name": "sample_dialogue_lines",
        "category": "local",
        "label_ar": "قراءة عيّنات الحوارات والمفاتيح",
        "description_ar": "يقرأ أسطر حوارات حقيقية وموزّعة (Stratified) من ملفات اللعبة للتحقق من هوية المتحدث وجنسه ونبرته وهل الاسم شخصية حقيقية أم غرض/حدث.",
        "parameters": ["query: str", "limit: int = 8"],
    },
    {
        "name": "save_entity_decision",
        "category": "state",
        "label_ar": "حفظ قرار الكيان ودمج المرادفات (Aliases)",
        "description_ar": "يحفظ الشخصية (مع دمج الأسماء البديلة مثل TowerVacuum → Vacuum وDr.Hakim → Dr. Hakim) أو ينقلها إلى قائمة الأماكن/الأحداث المستبعدة.",
        "parameters": ["name: str", "kind: character|location|event|object|ui", "aliases: list[str]", "gender: str", "arabic_name: str"],
    },
    {
        "name": "check_tags_and_vars",
        "category": "safety",
        "label_ar": "حارس الوسوم والمتغيرات (Deterministic Invariant)",
        "description_ar": "يتحقق حتمياً من بقاء جميع المتغيرات ({0}, {name}, %.2f, [var!t]) وأقنعة HTML (§0§) وبادئات CC:/NO_CC: وعدم تسريب الترقيم أو نص الإصلاح.",
        "parameters": ["source: str", "translation: str"],
    },
    {
        "name": "review_harness_errors",
        "category": "safety",
        "label_ar": "مراجعة وإصلاح أخطاء الـ Harness قبل الإزعاج",
        "description_ar": "يراجع أخطاء الهارنس أولاً (يزيل أي ترويسات متسرّبة مثل [SCENE: ...]، ويعيد التقييم والتصحيح المهيكل بـ Pydantic Schema) ولا يُصعّد للمستخدم إلا الحالات الحقيقية المستعصية.",
        "parameters": ["item_id: int", "source: str", "draft: str", "issues: list[str]"],
    },
    {
        "name": "ask_user",
        "category": "hitl",
        "label_ar": "تصعيد سؤال للمستخدم (Human-in-the-Loop)",
        "description_ar": "عند وجود غموض حقيقي في المعنى أو الجنس أو تعارض تقني، يوقف التخمين ويضيف بطاقة سؤال واضحة بالعربية مع مسودة مقترحة داخل صندوق المستخدم.",
        "parameters": ["key: str", "question_ar: str", "draft: str"],
    },
]


def _build_repair_prompt_template() -> str:
    return (
        "Fix ONLY this localization item (Repair Round {rnd}/{max_repair_rounds}).\n"
        "CRITIQUE FAILED: [{critique}]\n"
        "- Specific guidance (e.g. translate leftover English, fix gender agreement, keep CC:/NO_CC:, remove bleed)\n"
        "Speaker: {speaker_hint}\n"
        "INPUT JSON ITEM:\n"
        '{"id": 1, "text": "{source}", "previous_draft": "{previous_draft}"}\n'
        'Return STRICT JSON matching the Pydantic schema: {"items":[{"id":1,"translation":"...","ask_user":false,"question_ar":""}]}.'
    )


def _langchain_available() -> bool:
    try:
        import langchain_core  # noqa: F401
        import langchain_openai  # noqa: F401
        return True
    except Exception:
        return False


def _scene_prefix(sheet_name: str, key: str) -> str:
    """Group keys like CS_Intro::Line_1 and CS_Intro::Line_2 into one scene."""
    if "::" in key:
        return f"{sheet_name}::{key.split('::', 1)[0]}"
    if "_" in key and len(key) > 12:
        parts = key.split("_")
        if len(parts) >= 3 and parts[-1].isdigit():
            return f"{sheet_name}::{'_'.join(parts[:-1])}"
    return sheet_name


def _normalize_gender_token(text: str) -> str:
    low = (text or "").strip().lower()
    if any(k in low for k in ("أنثى", "انثى", "مؤنث", "بنت", "طفلة", "امرأة", "سيدة", "female", "woman", "girl", "she")):
        return "female"
    if any(k in low for k in ("ذكر", "مذكر", "ولد", "رجل", "طفل", "male", "man", "boy", "he")):
        return "male"
    if any(k in low for k in ("محايد", "جمع", "آلي", "حيوان", "شيء", "neutral", "plural", "object", "other")):
        return "neutral"
    return "unknown"


def _gender_label_ar(gender: str) -> str:
    return {
        "male": "ذكر / male",
        "female": "أنثى / female",
        "neutral": "محايد أو جمع / neutral",
        "unknown": "غير محدد / unknown",
    }.get(gender, "غير محدد / unknown")


def _parse_user_character_notes(context_notes: str) -> dict[str, dict[str, str]]:
    """Parse lines like 'Cody=كودي (ذكر)' or 'May: ماي (أنثى)' into confirmed character specs."""
    out: dict[str, dict[str, str]] = {}
    for raw_line in (context_notes or "").splitlines():
        line = raw_line.strip()
        if not line:
            continue
        sep = "=" if "=" in line else (":" if ":" in line else None)
        if not sep:
            continue
        left, right = line.split(sep, 1)
        name = left.strip()
        if not name or len(name) > 32:
            continue
        g = _normalize_gender_token(right)
        ar_name = re.sub(r"\([^)]*\)", "", right).strip()
        ar_name = re.sub(r"\b(?:ذكر|أنثى|انثى|مذكر|مؤنث|طفلة|طفل|محايد|male|female|neutral)\b", "", ar_name, flags=re.IGNORECASE).strip(" -،,|")
        out[name.lower()] = {
            "name": name,
            "arabic_name": ar_name,
            "gender": g,
        }
    return out


def discover_characters(
    entries_with_sheet: list[tuple[str, dict[str, Any]]],
    existing_characters: dict[str, dict[str, Any]] | None = None,
    context_notes: str = "",
    key_speaker_regex: str = "",
    extra_ignore_words: set[str] | None = None,
) -> dict[str, dict[str, Any]]:
    """Discover characters generically from dialogue brackets & agent-supplied key regex (zero hardcoded names)."""
    ignore_words = set(_NON_CHARACTER_WORDS)
    if extra_ignore_words:
        ignore_words.update(w.strip().lower() for w in extra_ignore_words if w and w.strip())

    compiled_key_rx = _safe_compile_speaker_regex(key_speaker_regex) or _DEFAULT_KEY_SPEAKER_RE

    registry: dict[str, dict[str, Any]] = {}
    for k, v in (existing_characters or {}).items():
        if k.lower() in ignore_words:
            continue
        registry[k.lower()] = dict(v)

    user_specs = _parse_user_character_notes(context_notes)
    for key_low, spec in user_specs.items():
        rec = registry.get(key_low, {
            "name": spec["name"],
            "mentions": 0,
            "gender": "unknown",
            "confidence": "high",
            "arabic_name": "",
            "confirmed": False,
            "samples": [],
        })
        if spec["arabic_name"]:
            rec["arabic_name"] = spec["arabic_name"]
        if spec["gender"] != "unknown":
            rec["gender"] = spec["gender"]
            rec["confidence"] = "high"
            rec["confirmed"] = True
        registry[key_low] = rec

    raw_counts: dict[str, dict[str, Any]] = {}

    def _record(raw_name: str, sample_text: str, from_bracket: bool) -> None:
        clean = re.sub(r"\s+", " ", raw_name).strip(" -_:,.")
        clean_base = re.sub(r"\s+(?:Voiceover|Recording|VO)$", "", clean, flags=re.IGNORECASE).strip()
        if not clean_base or len(clean_base) < 2:
            return
        low = clean_base.lower()
        if low in ignore_words:
            return
        if all(w.lower() in ignore_words for w in clean_base.split()):
            return
        bucket = raw_counts.setdefault(low, {
            "name": clean_base,
            "mentions": 0,
            "bracket_hits": 0,
            "samples": [],
            "clue_text": [],
        })
        bucket["mentions"] += 1
        if from_bracket:
            bucket["bracket_hits"] += 1
        if sample_text and len(bucket["samples"]) < 3:
            s_short = sample_text.replace("\r\n", " ").replace("\n", " ")[:90]
            if s_short not in bucket["samples"]:
                bucket["samples"].append(s_short)
        if sample_text:
            bucket["clue_text"].append(sample_text)

    for _sname, entry in entries_with_sheet:
        key = str(entry.get("key") or "")
        src = str(entry.get("source") or "")
        # 1. Explicit dialogue speaker brackets like [Hero], [Unknown Voice]
        for m in _BRACKET_SPEAKER_RE.finditer(src):
            cand = m.group(1).strip()
            if "_" in cand or any(ch.isdigit() for ch in cand):
                continue
            _record(cand, src, from_bracket=True)
        # 2. Key-embedded speaker tokens using Agent-generated regex (or generic fallback)
        for m in compiled_key_rx.finditer(key):
            cand_k = (m.group("name") if "name" in compiled_key_rx.groupindex else m.group(1)) or ""
            if cand_k:
                _record(cand_k, src, from_bracket=False)

    # Merge discovered counts into persistent registry
    for low, info in raw_counts.items():
        # Ignore one-off stray key tokens unless seen in a [Bracket] speaker label
        if info["bracket_hits"] == 0 and info["mentions"] < 2:
            continue
        existing = registry.get(low)
        if existing and existing.get("confirmed"):
            existing["mentions"] = max(existing.get("mentions", 0), info["mentions"])
            if not existing.get("samples"):
                existing["samples"] = info["samples"]
            continue

        # Try light linguistic gender inference from name + explicit title words ONLY
        # (never guess silently on ambiguous names — mark unknown & ask the user!)
        name_text = info["name"]
        inferred = "unknown"
        confidence = "low"
        if _MALE_TITLE_CLUES.search(name_text):
            inferred = "male"
            confidence = "medium"
        elif _FEMALE_TITLE_CLUES.search(name_text):
            inferred = "female"
            confidence = "medium"

        # If user previously had an entry with confirmed=False, preserve its gender if set
        if existing and existing.get("gender") not in (None, "", "unknown"):
            inferred = existing["gender"]
            confidence = existing.get("confidence", "medium")

        registry[low] = {
            "name": existing["name"] if existing else info["name"],
            "mentions": info["mentions"],
            "gender": inferred,
            "confidence": confidence,
            "arabic_name": existing.get("arabic_name", "") if existing else "",
            "confirmed": False,
            "samples": info["samples"],
        }

    return registry


def _detect_speaker_hint(key: str, source: str, characters: dict[str, dict[str, Any]] | None = None) -> tuple[str, dict[str, Any] | None]:
    """Return (prompt_hint_string, matched_character_record)."""
    reg = characters or {}
    # 1. Explicit bracket speaker in CC lines takes highest priority
    m = _BRACKET_SPEAKER_RE.search(source)
    if m:
        sp_raw = re.sub(r"\s+(?:Voiceover|Recording|VO)$", "", m.group(1).strip(), flags=re.IGNORECASE).strip()
        rec = reg.get(sp_raw.lower())
        if rec:
            ar_part = f" / {rec['arabic_name']}" if rec.get("arabic_name") else ""
            return f"{rec['name']}{ar_part} ({_gender_label_ar(rec.get('gender', 'unknown'))})", rec
        return f"{sp_raw} (غير محدد / unknown)", None

    # 2. Check key tokens against discovered registry (respect match_mode to stop short-name collisions!)
    key_low = key.lower()
    for low, rec in reg.items():
        if rec.get("match_mode") == "strict_slot":
            continue
        if re.search(rf"(?:^|[_\-\s:]){re.escape(low)}(?:$|[_\-\s:])", key_low):
            ar_part = f" / {rec['arabic_name']}" if rec.get("arabic_name") else ""
            return f"{rec['name']}{ar_part} ({_gender_label_ar(rec.get('gender', 'unknown'))})", rec

    return "", None


def _parse_block_response(raw_text: str) -> dict[int, str]:
    cleaned = _strip_think_blocks(raw_text or "")
    out: dict[int, str] = {}
    for m in _BLOCK_RE.finditer(cleaned):
        idx = int(m.group(1))
        body = m.group(2).strip()
        if body:
            out[idx] = body
    return out


def _extract_ask(block_text: str) -> tuple[bool, str, str]:
    """Return (is_question, question_ar, optional_draft)."""
    m_ask = _ASK_LINE_RE.search(block_text or "")
    if not m_ask:
        return False, "", ""
    q = m_ask.group(1).strip()
    m_dr = _DRAFT_LINE_RE.search(block_text or "")
    draft = m_dr.group(1).strip() if m_dr else ""
    return True, q, draft


def _check_english_leftover(src: str, tr: str, speaker_names_low: set[str]) -> tuple[bool, str]:
    """Detect lazy untranslated English words left inside Arabic dialogue."""
    if not src or not tr:
        return True, "OK"
    # Unescape literal \n first so \nNO_CC: does not glue 'n' onto 'NO_CC'
    clean = tr.replace("\\n", "\n")
    clean = re.sub(r"(?:^|\s)(?:NO_CC|CC)\s*:", " ", clean)
    clean = re.sub(r"\b(?:NO_CC|CC)\b", "", clean)
    clean = _HTML_TAG_RE.sub("", clean)
    clean = _VAR_RE.sub("", clean)
    clean = re.sub(r"§\d+§", "", clean)
    # Remove known speaker brackets & words echoed inside source parentheses
    src_brackets = {m.group(1).strip().lower() for m in _BRACKET_SPEAKER_RE.finditer(src)}
    src_paren_words = {
        w.lower()
        for pm in re.finditer(r"\(([^)]+)\)", src)
        for w in re.findall(r"[A-Za-z]{3,}", pm.group(1))
    }
    for m in _BRACKET_SPEAKER_RE.finditer(clean):
        b_low = m.group(1).strip().lower()
        if b_low in speaker_names_low or b_low in src_brackets:
            clean = clean.replace(m.group(0), "")
    leftover = []
    for w in re.findall(r"[A-Za-z]{3,}", clean):
        wl = w.lower()
        if wl in _SAFE_EN_TOKENS or wl in speaker_names_low or wl in src_paren_words:
            continue
        if w.isupper() and len(w) <= 4:
            continue
        leftover.append(w)
    if leftover:
        return False, f"ENGLISH_LEFTOVER:{','.join(leftover[:3])}"
    return True, "OK"


def evaluate_translation_line(
    src_clean: str,
    tr_clean: str,
    expected_masks: list[str],
    speaker_rec: dict[str, Any] | None = None,
    speaker_names_low: set[str] | None = None,
) -> tuple[bool, list[str], int]:
    """Harness rubric evaluator: returns (passed, issues_list, score_0_to_100)."""
    issues: list[str] = []
    score = 100

    ok_base, base_reason = check_translation_quality(src_clean, tr_clean, expected_masks)
    if not ok_base:
        issues.append(base_reason)
        score -= 60 if base_reason in ("EMPTY", "LINE_BLEED", "MARKER_BLEED", "MISSING_CC_STRUCTURE", "VAR_MISMATCH") else 45

    # Only run soft-rubric checks if we actually have Arabic text to inspect
    if tr_clean.strip():
        if _PROMPT_ECHO_RE.search(tr_clean):
            issues.append("PROMPT_ECHO")
            score -= 60

        ok_en, en_reason = _check_english_leftover(src_clean, tr_clean, speaker_names_low or set())
        if not ok_en:
            issues.append(en_reason)
            score -= 25

        # Gender consistency check ONLY when speaker gender is confirmed/medium+ confidence
        if speaker_rec and speaker_rec.get("gender") in ("male", "female") and (
            speaker_rec.get("confirmed") or speaker_rec.get("confidence") in ("high", "medium")
        ):
            spoken = re.sub(r"\([^)]*\)", "", tr_clean.replace("\\n", " "))
            target_rx = _AR_FEM_SELF if speaker_rec["gender"] == "male" else _AR_MASC_SELF
            for gm in target_rx.finditer(spoken):
                prefix = spoken[max(0, gm.start() - 16) : gm.start() + 1]
                if _OTHER_PERSON_PREFIX.search(prefix):
                    continue
                issues.append(f"GENDER_MISMATCH:expected_{speaker_rec['gender']}")
                score -= 30
                break

        # Check multi-speaker dash preservation ('- ...\n- ...' in source should keep 2 dash lines)
        src_dashes = sum(1 for ln in src_clean.split("\\n") if ln.strip().startswith("-"))
        tr_dashes = sum(1 for ln in tr_clean.split("\\n") if ln.strip().startswith("-"))
        if src_dashes >= 2 and tr_dashes < 2 and len(src_clean) > 20:
            issues.append("MISSING_SECOND_SPEAKER_LINE")
            score -= 30

    score = max(0, min(100, score))
    return (len(issues) == 0), issues, score


def _check_entry_defect(src: str, tr: str) -> tuple[bool, str]:
    """Inspect an already-saved (source, translation) pair for structural defects."""
    if not tr.strip():
        return True, "EMPTY"
    prep = prepare_for_llm(src)
    tr_escaped = tr.replace("\r\n", "\\n").replace("\n", "\\n")
    ok, reason = check_translation_quality(prep.clean_text, tr_escaped, prep.masks)
    return (not ok), reason


def _parse_structured_batch_output(raw_text: str) -> tuple[dict[int, str], dict[int, tuple[str, str]]]:
    """Validate LLM output against BatchTranslationOutput Pydantic schema (with <<<N>>> fallback for legacy/mock replies)."""
    cleaned = _strip_think_blocks(raw_text or "")
    out_tr: dict[int, str] = {}
    out_ask: dict[int, tuple[str, str]] = {}

    # 1. Preferred: Strict Pydantic JSON validation
    s_idx, e_idx = cleaned.find("{"), cleaned.rfind("}")
    if s_idx != -1 and e_idx > s_idx:
        try:
            validated = BatchTranslationOutput.model_validate_json(cleaned[s_idx : e_idx + 1])
            for item in validated.items:
                if item.ask_user and item.question_ar.strip():
                    out_ask[item.id] = (item.question_ar.strip(), item.translation.strip())
                elif item.translation.strip():
                    out_tr[item.id] = item.translation.strip()
            if out_tr or out_ask:
                return out_tr, out_ask
        except Exception:
            pass

    # 2. Fallback: <<<N>>> block format (backward compatible with legacy/mock responses)
    parsed = _parse_block_response(cleaned)
    for k, v in parsed.items():
        is_q, q_t, q_d = _extract_ask(v)
        if is_q:
            out_ask[k] = (q_t, q_d)
        else:
            out_tr[k] = v
    return out_tr, out_ask


def _sanitize_harness_echo(text: str) -> str:
    """Strip accidentally echoed internal prompt headers like '[SCENE: ...]' before re-evaluating."""
    if not text:
        return ""
    lines = [
        ln for ln in text.replace("\r\n", "\n").split("\n")
        if not re.match(r"^\s*\[SCENE\s*:[^\]]*\]\s*$", ln, re.IGNORECASE)
    ]
    return "\n".join(lines).strip()


def _build_agent_system_prompt(
    style_prompt: str,
    game_name: str,
    context_notes: str,
    characters_block: str = "",
    target_language: str = "Arabic",
) -> str:
    parts = [
        f"You are an expert, context-aware Video Game Localization Agent for '{game_name}'.",
        f"Your job is NOT blind literal translation: read the whole scene, understand speaker gender, tone, humor, and idioms, and rewrite each line naturally in {target_language} as real spoken game dialogue (keep UI labels crisp).",
        "Never leave untranslated English words like 'slingshot' or 'cute' inside Arabic—adapt them naturally.",
        "",
        "STRICT TECHNICAL RULES:",
        "1. Return STRICT JSON matching the Pydantic schema: {\"items\":[{\"id\":1,\"translation\":\"...\",\"ask_user\":false,\"question_ar\":\"\"}]}. Never echo scene headers, input ids, or notes inside `translation`. Keep real newlines when the source has multiple lines (especially '- line1\\n- line2').",
        "2. NEVER alter or delete any masked HTML tag token (§0§, §1§, ...), code variable ({0}, {name}, %s, [var_id]), or subtitle prefix (CC: / NO_CC:). Keep BOTH CC: and NO_CC: lines whenever the source has both.",
        "3. Respect speaker gender strictly: if hint says أنثى/female, use feminine self-reference (آسفة، عايزة، متأكدة، خايفة، جاهزة). If ذكر/male, use masculine (آسف، عايز، متأكد، خايف، جاهز).",
        "4. Stay in ONE consistent Arabic register across the whole scene (do not mix Levantine, Egyptian, and formal MSA randomly in the same scene). Translate interjections like 'Ohhh no!' naturally too (e.g. لا يا إلهي!).",
        "5. No heavy Arabic tashkeel (diacritics). Natural tanween like أهلاً/شكراً/جداً is fine. No chatter outside <<<N>>> blocks.",
        "6. HUMAN-IN-THE-LOOP: If a line is genuinely ambiguous (unclear gender, untranslatable pun/reference, or technical placeholder conflict) and you are not confident, do NOT guess—write inside its block:",
        "   ?ASK: <سؤال قصير وواضح بالعربية للمستخدم>",
        "   DRAFT: <أفضل صياغة مبدئية مقترحة>",
    ]
    if style_prompt.strip():
        parts.extend(["", f"Style: {style_prompt.strip()}"])
    if characters_block.strip():
        parts.extend(["", f"Discovered Characters:\n{characters_block.strip()}"])
    if context_notes.strip():
        parts.extend(["", f"Game / Character Context Notes:\n{context_notes.strip()}"])
    return "\n".join(parts)


class _AgentJobState:
    def __init__(self, project_id: str, model: str, mode: str = "untranslated", workers: int = 1) -> None:
        self.project_id = project_id
        self.model = model
        self.mode = mode  # untranslated | defective_only
        self.workers = workers
        self.lock = threading.Lock()
        self.state = "running"  # running | paused | stopping | stopped | completed | error
        self.pause_event = threading.Event()
        self.pause_event.set()
        self.stop_flag = False
        self.thread: threading.Thread | None = None
        self.sheets_ref: dict[str, list[dict[str, Any]]] | None = None
        self.scenes_total = 0
        self.scenes_done = 0
        self.items_total = 0
        self.items_done = 0
        self.updated_entries = 0
        self.self_fixed = 0
        self.questions_added = 0
        self.characters_discovered = 0
        self.avg_score = 0.0
        self.error = ""
        self.recent_logs: list[str] = []

    def log(self, msg: str) -> None:
        stamp = datetime.datetime.now().strftime("%H:%M:%S")
        self.recent_logs.append(f"[{stamp}] {msg}")
        if len(self.recent_logs) > 25:
            self.recent_logs = self.recent_logs[-25:]

    def to_dict(self) -> dict[str, Any]:
        with self.lock:
            pct = round((self.items_done / self.items_total * 100.0), 1) if self.items_total else 0.0
            return {
                "project_id": self.project_id,
                "model": self.model,
                "mode": self.mode,
                "workers": self.workers,
                "state": self.state,
                "scenes_total": self.scenes_total,
                "scenes_done": self.scenes_done,
                "items_total": self.items_total,
                "items_done": self.items_done,
                "progress_pct": pct,
                "updated_entries": self.updated_entries,
                "self_fixed": self.self_fixed,
                "questions_added": self.questions_added,
                "characters_discovered": self.characters_discovered,
                "avg_score": self.avg_score,
                "error": self.error,
                "recent_logs": list(self.recent_logs),
            }


class LocalizationAgentManager:
    """Manages LangChain-powered, context-aware localization agent jobs, character registry, and HITL questions."""

    def __init__(self, store: ProjectStore) -> None:
        self.store = store
        self._lock = threading.Lock()
        self._wal_lock = threading.Lock()
        self._jobs: dict[str, _AgentJobState] = {}

    def _state_path(self, project_id: str) -> str:
        return os.path.join(self.store._pdir(project_id), "agent_state.json")

    def _wal_path(self, project_id: str) -> str:
        return os.path.join(self.store._pdir(project_id), "agent_wal.jsonl")

    def _append_wal(self, project_id: str, records: list[dict[str, str]]) -> None:
        """O(1) crash-safe append-only journal for completed translations before periodic sheets.json compaction."""
        if not records:
            return
        wp = self._wal_path(project_id)
        with self._wal_lock:
            os.makedirs(self.store._pdir(project_id), exist_ok=True)
            with open(wp, "a", encoding="utf-8") as f:
                for rec in records:
                    f.write(json.dumps(rec, ensure_ascii=False) + "\n")
                f.flush()
                os.fsync(f.fileno())

    def _replay_wal(self, project_id: str, sheets: dict[str, list[dict[str, Any]]]) -> int:
        """Replay any uncompacted WAL entries into sheets (crash recovery)."""
        wp = self._wal_path(project_id)
        with self._wal_lock:
            if not os.path.isfile(wp):
                return 0
            index: dict[tuple[str, str], dict[str, Any]] = {}
            for sname, entries in sheets.items():
                for e in entries:
                    index[(sname, str(e.get("key", "")))] = e
            applied = 0
            try:
                with open(wp, "r", encoding="utf-8") as f:
                    for line in f:
                        line = line.strip()
                        if not line:
                            continue
                        try:
                            rec = json.loads(line)
                        except ValueError:
                            continue
                        if not isinstance(rec, dict):
                            continue
                        target = index.get((str(rec.get("sheet", "")), str(rec.get("key", ""))))
                        if target is not None and rec.get("translation"):
                            target["translation"] = str(rec["translation"])
                            applied += 1
            except OSError:
                return 0
            return applied

    def _clear_wal(self, project_id: str) -> None:
        wp = self._wal_path(project_id)
        with self._wal_lock:
            if os.path.isfile(wp):
                try:
                    os.remove(wp)
                except OSError:
                    pass

    def update_agent_state(self, project_id: str, mutator: Any) -> dict[str, Any]:
        """Atomic read-modify-write for agent_state.json under self._lock (prevents lost updates)."""
        p = self._state_path(project_id)
        with self._lock:
            if os.path.isfile(p):
                try:
                    with open(p, "r", encoding="utf-8") as f:
                        data = json.load(f)
                except (OSError, ValueError):
                    data = {}
            else:
                data = {}
            data.setdefault("pending_questions", [])
            data.setdefault("context_notes", "")
            data.setdefault("characters", {})
            data.setdefault("last_eval", None)
            mutator(data)
            os.makedirs(self.store._pdir(project_id), exist_ok=True)
            tmp = f"{p}.{os.getpid()}.{threading.get_ident()}.tmp"
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump(data, f, ensure_ascii=False, indent=2)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, p)
            return data

    def load_agent_state(self, project_id: str) -> dict[str, Any]:
        p = self._state_path(project_id)
        with self._lock:
            if not os.path.isfile(p):
                return {"pending_questions": [], "context_notes": "", "characters": {}, "last_eval": None}
            try:
                with open(p, "r", encoding="utf-8") as f:
                    data = json.load(f)
                data.setdefault("pending_questions", [])
                data.setdefault("context_notes", "")
                data.setdefault("characters", {})
                data.setdefault("last_eval", None)
                return data
            except (OSError, ValueError):
                return {"pending_questions": [], "context_notes": "", "characters": {}, "last_eval": None}

    def save_agent_state(self, project_id: str, data: dict[str, Any]) -> dict[str, Any]:
        p = self._state_path(project_id)
        with self._lock:
            os.makedirs(self.store._pdir(project_id), exist_ok=True)
            tmp = f"{p}.{os.getpid()}.{threading.get_ident()}.tmp"
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump(data, f, ensure_ascii=False, indent=2)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, p)
        return data

    def add_question(
        self,
        project_id: str,
        sheet: str,
        key: str,
        source: str,
        question_ar: str,
        reason_code: str,
        draft: str = "",
        context: str = "",
        character_key: str = "",
    ) -> None:
        def _mutate(st: dict[str, Any]) -> None:
            questions: list[dict[str, Any]] = st["pending_questions"]
            for existing in questions:
                if existing.get("sheet") == sheet and existing.get("key") == key and existing.get("reason_code") == reason_code:
                    existing["question_ar"] = question_ar
                    existing["draft"] = draft
                    return
            questions.append(
                {
                    "id": f"q-{uuid.uuid4().hex[:8]}",
                    "sheet": sheet,
                    "key": key,
                    "source": source,
                    "context": context,
                    "question_ar": question_ar,
                    "reason_code": reason_code,
                    "draft": draft,
                    "character_key": character_key,
                    "created_at": datetime.datetime.now().isoformat(timespec="seconds"),
                }
            )

        self.update_agent_state(project_id, _mutate)

    def answer_question(self, project_id: str, question_id: str, translation: str, dismiss: bool = False) -> dict[str, Any]:
        st = self.load_agent_state(project_id)
        questions: list[dict[str, Any]] = st["pending_questions"]
        target = next((q for q in questions if q.get("id") == question_id), None)
        if target is None:
            raise FileNotFoundError("السؤال غير موجود أو تمت الإجابة عليه بالفعل.")

        updated_sheet = False
        if not dismiss:
            val = (translation or "").strip()
            if not val:
                raise ValueError("يرجى كتابة الإجابة المعتمدة أو اختيار تجاهل السؤال.")

            if target.get("reason_code") == "CHARACTER_GENDER":
                ck = (target.get("character_key") or target.get("key") or "").strip().lower()
                chars: dict[str, dict[str, Any]] = st.setdefault("characters", {})
                rec = chars.get(ck, {"name": target.get("key", ck), "mentions": 1, "samples": []})
                g = _normalize_gender_token(val)
                ar_name = val.split("|", 1)[0].strip() if "|" in val else ""
                if ar_name and _normalize_gender_token(ar_name) == "unknown":
                    rec["arabic_name"] = ar_name
                if g != "unknown":
                    rec["gender"] = g
                rec["confidence"] = "high"
                rec["confirmed"] = True
                chars[ck] = rec
            else:
                # Patch active job's in-memory sheets_ref too so compaction NEVER reverts user answers!
                with self._lock:
                    active_job = self._jobs.get(project_id)
                if active_job is not None and active_job.sheets_ref is not None and active_job.state in ("running", "paused", "stopping"):
                    with active_job.lock:
                        entries = active_job.sheets_ref.get(target["sheet"], [])
                        for e in entries:
                            if e.get("key") == target["key"]:
                                e["translation"] = val
                                updated_sheet = True
                                break
                        if updated_sheet:
                            self.store.save_sheets(project_id, active_job.sheets_ref)
                    if updated_sheet:
                        self._append_wal(project_id, [{"sheet": target["sheet"], "key": target["key"], "translation": val}])
                else:
                    sheets = self.store.load_sheets(project_id)
                    entries = sheets.get(target["sheet"], [])
                    for e in entries:
                        if e.get("key") == target["key"]:
                            e["translation"] = val
                            updated_sheet = True
                            break
                    if updated_sheet:
                        self.store.save_sheets(project_id, sheets)

        st["pending_questions"] = [q for q in questions if q.get("id") != question_id]
        if dismiss and target.get("reason_code") == "CHARACTER_GENDER":
            ck = (target.get("character_key") or target.get("key") or "").strip().lower()
            if ck:
                de = set(st.get("dismissed_entities") or [])
                de.add(ck)
                st["dismissed_entities"] = sorted(de)
                # Move dismissed false-positive character into places_or_events
                chars = st.get("characters") or {}
                removed = chars.pop(ck, None)
                if removed:
                    st.setdefault("places_or_events", {})[ck] = {
                        "name": removed.get("name", ck),
                        "kind": "event",
                        "source": "user",
                        "confidence": "high",
                        "confirmed": True,
                    }
        self.save_agent_state(project_id, st)
        return {
            "ok": True,
            "updated_sheet": updated_sheet,
            "remaining_questions": len(st["pending_questions"]),
            "pending_questions": st["pending_questions"],
            "characters": st.get("characters", {}),
            "places_or_events": st.get("places_or_events", {}),
        }

    def scan_defective_entries(self, project_id: str, categories: list[str] | None = None) -> dict[str, Any]:
        sheets = self.store.load_sheets(project_id)
        wanted = set(categories) if categories else None
        counts: dict[str, int] = {}
        samples: list[dict[str, Any]] = []
        for sname, entries in sorted(sheets.items()):
            for e in entries:
                src = str(e.get("source") or "")
                tr = str(e.get("translation") or "")
                if not src.strip() or not is_translatable(src):
                    continue
                if wanted is not None:
                    cat = classify_entry(sname, str(e.get("key", "")), src, str(e.get("context", "")))
                    if cat not in wanted:
                        continue
                if not tr.strip():
                    continue
                is_bad, reason = _check_entry_defect(src, tr)
                if is_bad:
                    counts[reason] = counts.get(reason, 0) + 1
                    if len(samples) < 20:
                        samples.append({"sheet": sname, "key": e.get("key", ""), "reason": reason, "source": src[:120], "translation": tr[:120]})
        return {"total_defective": sum(counts.values()), "by_reason": counts, "samples": samples}

    def get_status(self, project_id: str) -> dict[str, Any]:
        with self._lock:
            job = self._jobs.get(project_id)
            job_dict = job.to_dict() if job else {"project_id": project_id, "state": "idle", "recent_logs": []}
        st = self.load_agent_state(project_id)
        job_dict["pending_questions"] = st.get("pending_questions", [])
        job_dict["pending_questions_count"] = len(job_dict["pending_questions"])
        job_dict["context_notes"] = st.get("context_notes", "")
        st = migrate_agent_state(self.load_agent_state(project_id))
        job_dict["pending_questions"] = st.get("pending_questions", [])
        job_dict["pending_questions_count"] = len(job_dict["pending_questions"])
        job_dict["context_notes"] = st.get("context_notes", "")
        job_dict["characters"] = st.get("characters", {})
        job_dict["places_or_events"] = st.get("places_or_events", {})
        job_dict["discovery_profile"] = st.get("discovery_profile")
        job_dict["last_eval"] = st.get("last_eval")
        job_dict["langchain_available"] = _langchain_available()
        # Attach compact Game Library summary for the UI Harness view
        lib_chars = st.get("characters", {})
        lib_places = st.get("places_or_events", {})
        job_dict["library_summary"] = {
            "characters_total": len(lib_chars),
            "characters_confirmed": sum(1 for c in lib_chars.values() if c.get("confirmed")),
            "characters_from_wiki": sum(1 for c in lib_chars.values() if c.get("source") in ("fandom", "wikipedia")),
            "characters_unknown_gender": sum(1 for c in lib_chars.values() if c.get("gender", "unknown") == "unknown"),
            "places_total": len(lib_places),
            "pending_questions": len(job_dict["pending_questions"]),
        }
        return job_dict

    def get_agent_inspector(
        self,
        project_id: str,
        style_preset: str = "natural_ar",
        target_language: str = "Arabic",
    ) -> dict[str, Any]:
        """Expose the exact live tools, system prompt, discovery prompt, and repair template to the Studio UI."""
        from .ai_translator import STYLE_PRESETS

        proj = self.store.load_project(project_id)
        game_name = str(proj.get("game_name") or "Game")
        st = migrate_agent_state(self.load_agent_state(project_id))
        characters = st.get("characters", {})
        context_notes = st.get("context_notes", "")
        style_prompt = STYLE_PRESETS.get(style_preset, STYLE_PRESETS["natural_ar"])["prompt"]

        static_char_lines = [
            f"- {rec['name']}{' -> ' + rec['arabic_name'] if rec.get('arabic_name') else ''}: {_gender_label_ar(rec.get('gender', 'unknown'))}"
            for _low, rec in sorted(characters.items(), key=lambda kv: -kv[1].get("mentions", 0))[:40]
        ]
        live_sys_prompt = _build_agent_system_prompt(
            style_prompt=style_prompt,
            game_name=game_name,
            context_notes=context_notes,
            characters_block="\n".join(static_char_lines),
            target_language=target_language,
        )
        return {
            "project_id": project_id,
            "game_name": game_name,
            "style_preset": style_preset,
            "langchain_available": _langchain_available(),
            "tools": AGENT_TOOL_SPECS,
            "translation_system_prompt": live_sys_prompt,
            "discovery_system_prompt": _DISCOVERY_SYSTEM_PROMPT,
            "repair_prompt_template": _build_repair_prompt_template(),
        }

    def discover_game_profile(
        self,
        project_id: str,
        base_url: str,
        api_key: str,
        model: str,
        use_web_lookup: bool = True,
        disable_thinking: bool = False,
        categories: list[str] | None = None,
    ) -> dict[str, Any]:
        """4-stage game-agnostic discovery: Local stats -> Fandom API -> Wikipedia fallback -> LLM reconciliation."""
        if not _langchain_available():
            raise RuntimeError("مكتبة LangChain غير مثبتة. نفّذ: pip install langchain-core langchain-openai")
        if not model.strip():
            raise ValueError("يرجى اختيار أو كتابة اسم النموذج أولاً.")

        from langchain_core.messages import HumanMessage, SystemMessage

        proj = self.store.load_project(project_id)
        game_name = str(proj.get("game_name") or "Game")
        sheets = self.store.load_sheets(project_id)
        if not sheets:
            raise ValueError("لا توجد نصوص مستخرجة للمشروع.")

        wanted = set(categories) if categories else None
        all_entries: list[tuple[str, dict[str, Any]]] = []
        for sname in sorted(sheets):
            for e in sheets[sname]:
                k = str(e.get("key") or "")
                src = str(e.get("source") or "")
                if not src.strip() or not is_translatable(src):
                    continue
                if wanted is not None and classify_entry(sname, k, src, str(e.get("context", ""))) not in wanted:
                    continue
                all_entries.append((sname, e))

        # Stage A: 100% offline format-agnostic extraction (brackets, colons, metadata, UI ratio)
        local_res = extract_local_candidates(all_entries)
        local_candidates = local_res["candidates"]
        corpus_tokens = local_res["corpus_tokens"]

        # Stage B & C: Fandom MediaWiki (dynamic slug + categories + infobox genders + cache) -> Wikipedia fallback
        wiki_data: dict[str, Any] | None = None
        if use_web_lookup:
            cache_path = os.path.join(self.store._pdir(project_id), "wiki_cache.json")
            wiki_data = fetch_fandom_wiki_data(game_name, corpus_tokens, cache_path=cache_path)
            if not wiki_data or len(wiki_data.get("characters") or {}) < 2:
                wiki_fb = fetch_wikipedia_fallback(game_name)
                if wiki_fb and (not wiki_data or not (wiki_data.get("characters") or {})):
                    wiki_data = wiki_fb

        # Stage D: Stratified sample + compact wiki dossier -> LangChain LLM reconciliation
        def _stratified(lst: list[tuple[str, dict[str, Any]]], k: int) -> list[tuple[str, dict[str, Any]]]:
            if len(lst) <= k:
                return lst
            step = (len(lst) - 1) / max(1, k - 1)
            return [lst[int(round(i * step))] for i in range(k)]

        bracket_all = [(s, e) for s, e in all_entries if _BRACKET_SPEAKER_RE.search(str(e.get("source") or ""))]
        other_all = [(s, e) for s, e in all_entries if not _BRACKET_SPEAKER_RE.search(str(e.get("source") or ""))]
        sample_pairs = (_stratified(bracket_all, 16) + _stratified(other_all, 16))[:32]
        sample_keys = [str(e.get("key") or "") for _, e in sample_pairs]

        dossier_lines: list[str] = []
        if wiki_data:
            dossier_lines.append(f"WIKI SOURCE: {wiki_data.get('provider')} ({wiki_data.get('url')}) overlap={wiki_data.get('overlap_hits')}")
            if wiki_data.get("summary"):
                dossier_lines.append(f"SUMMARY: {wiki_data['summary'][:650]}")
            wc = wiki_data.get("characters") or {}
            if wc:
                dossier_lines.append("VERIFIED WIKI CHARACTERS: " + ", ".join(
                    f"{v['name']}({v['gender']})" for v in list(wc.values())[:25]
                ))
            wp = wiki_data.get("places_or_events") or []
            if wp:
                dossier_lines.append("VERIFIED WIKI LOCATIONS/EVENTS: " + ", ".join(p["name"] for p in wp[:25]))

        sys_p = _DISCOVERY_SYSTEM_PROMPT
        no_think = "/no_think\n" if disable_thinking else ""
        sample_lines = [
            f"- KEY: {str(e.get('key') or '')} | TEXT: {str(e.get('source') or '').replace(chr(10), ' ')[:75]}"
            for _, e in sample_pairs
        ]
        user_p = (
            f"{no_think}GAME: {game_name}\n"
            + ("\n".join(dossier_lines) + "\n\n" if dossier_lines else "")
            + "SAMPLE KEYS & DIALOGUE LINES:\n"
            + "\n".join(sample_lines)
        )

        llm = self._make_llm(base_url, api_key, model, temperature=0.1)
        resp = llm.invoke([SystemMessage(content=sys_p), HumanMessage(content=user_p)])
        raw = _strip_think_blocks(resp.content if isinstance(resp.content, str) else str(resp.content))
        start, end = raw.find("{"), raw.rfind("}")
        parsed: dict[str, Any] = {}
        if start != -1 and end > start:
            try:
                parsed = json.loads(raw[start : end + 1])
            except ValueError:
                parsed = {}

        raw_rx = str(parsed.get("key_speaker_regex") or "").strip()
        valid_rx = _safe_compile_speaker_regex(raw_rx, sample_keys=sample_keys)
        accepted_rx = raw_rx if valid_rx is not None else ""

        st = migrate_agent_state(self.load_agent_state(project_id))
        discovered, places = merge_entity_registries(
            local_candidates=local_candidates,
            wiki_data=wiki_data,
            llm_result=parsed,
            existing_characters=st.get("characters", {}),
            existing_places=st.get("places_or_events", {}),
            dismissed_entities=set(st.get("dismissed_entities") or []),
        )

        # AI-driven semantic alias merging (e.g. 'TowerVacuum' -> 'Vacuum' when LLM reports aliases)
        for item in (parsed.get("characters") or []):
            if not isinstance(item, dict):
                continue
            canon_name = str(item.get("name") or "").strip().lower()
            target_rec = discovered.get(canon_name)
            if not target_rec:
                continue
            for alias in (item.get("aliases") or []):
                al_clean = str(alias).strip()
                al_low = al_clean.lower()
                if not al_low or al_low == canon_name:
                    continue
                if al_clean not in target_rec.setdefault("aliases", []):
                    target_rec["aliases"].append(al_clean)
                dup = discovered.pop(al_low, None)
                if dup and not dup.get("confirmed"):
                    target_rec["mentions"] = max(int(target_rec.get("mentions", 0)), int(dup.get("mentions", 0)))
                    if target_rec.get("gender", "unknown") == "unknown" and dup.get("gender", "unknown") != "unknown":
                        target_rec["gender"] = dup["gender"]
                    if not target_rec.get("arabic_name") and dup.get("arabic_name"):
                        target_rec["arabic_name"] = dup["arabic_name"]

        # Also apply any user context_notes specs with highest precedence
        user_specs = _parse_user_character_notes(st.get("context_notes", ""))
        for kl, spec in user_specs.items():
            rec = discovered.get(kl, {
                "name": spec["name"], "aliases": [], "arabic_name": "", "gender": "unknown",
                "role": "unknown", "source": "user", "confidence": "high",
                "match_mode": "strict_slot" if len(kl) <= 3 else "word_boundary",
                "mentions": 1, "confirmed": False, "samples": [],
            })
            if spec["arabic_name"]:
                rec["arabic_name"] = spec["arabic_name"]
            if spec["gender"] != "unknown":
                rec["gender"] = spec["gender"]
                rec["confidence"] = "high"
                rec["confirmed"] = True
                rec["source"] = "user"
            discovered[kl] = rec

        profile = {
            "key_speaker_regex": accepted_rx,
            "raw_regex_accepted": bool(accepted_rx),
            "dialogue_pattern_note": str(parsed.get("dialogue_pattern_note") or "").strip(),
            "events_or_objects_to_ignore": sorted(p["name"] for p in places.values())[:80],
            "wiki_used": bool(wiki_data),
            "wiki_source": {
                "provider": wiki_data.get("provider", "none") if wiki_data else "none",
                "url": wiki_data.get("url", "") if wiki_data else "",
                "title": wiki_data.get("title", "") if wiki_data else "",
                "overlap_hits": wiki_data.get("overlap_hits", 0) if wiki_data else 0,
                "char_categories": wiki_data.get("char_categories", []) if wiki_data else [],
                "excl_categories": wiki_data.get("excl_categories", []) if wiki_data else [],
                "all_character_titles_count": len(wiki_data.get("all_character_titles") or []) if wiki_data else 0,
            },
            "updated_at": datetime.datetime.now().isoformat(timespec="seconds"),
        }
        st["discovery_profile"] = profile
        st["characters"] = discovered
        st["places_or_events"] = places
        st["pending_questions"] = [
            q for q in st.get("pending_questions", [])
            if not (q.get("reason_code") == "CHARACTER_GENDER" and (q.get("character_key") or "").lower() in places)
        ]
        self.save_agent_state(project_id, st)

        # Low-noise HITL: only ask about top 10 unknown-gender characters with >= 5 mentions!
        unclear = sorted(
            [
                rec for rec in discovered.values()
                if not rec.get("confirmed")
                and rec.get("gender", "unknown") == "unknown"
                and int(rec.get("mentions", 0)) >= 5
                and rec["name"].lower() not in set(st.get("dismissed_entities") or [])
            ],
            key=lambda r: -int(r.get("mentions", 0)),
        )
        for rec in unclear[:10]:
            sample_line = (rec.get("samples") or [""])[0]
            self.add_question(
                project_id,
                sheet="Characters",
                key=rec["name"],
                source=sample_line or f"Character: {rec['name']}",
                question_ar=f"اكتشف الوكيل شخصية «{rec['name']}» ({rec.get('mentions', 0)} ظهور) وجنسها غير واضح. اكتب: الاسم العربي | ذكر أو أنثى أو محايد",
                reason_code="CHARACTER_GENDER",
                draft=f"{rec.get('arabic_name') or rec['name']} | ",
                context="Entity Discovery",
                character_key=rec["name"].lower(),
            )

        st_after = self.load_agent_state(project_id)
        return {
            "ok": True,
            "discovery_profile": profile,
            "characters": discovered,
            "characters_count": len(discovered),
            "places_or_events": places,
            "ignored_events_count": len(places),
            "unclear_gender_count": len(unclear),
            "pending_questions": st_after.get("pending_questions", []),
        }

    def control(self, project_id: str, action: str) -> dict[str, Any]:
        with self._lock:
            job = self._jobs.get(project_id)
            if job is None:
                raise ValueError("لا توجد مهمة وكيل جارية لهذا المشروع.")
        if action == "pause":
            with job.lock:
                if job.state == "running":
                    job.pause_event.clear()
                    job.state = "paused"
                    job.log("تم إيقاف الوكيل مؤقتاً.")
                elif job.state == "paused":
                    job.pause_event.set()
                    job.state = "running"
                    job.log("تم استئناف عمل الوكيل.")
        elif action == "stop":
            with job.lock:
                job.stop_flag = True
                job.pause_event.set()
                if job.state in ("running", "paused"):
                    job.state = "stopping"
                job.log("جاري إيقاف الوكيل بأمان بعد انتهاء الطلب الحالي...")
        else:
            raise ValueError(f"إجراء غير معروف: {action}")
        return self.get_status(project_id)

    def _make_llm(self, base_url: str, api_key: str, model: str, temperature: float = 0.25) -> Any:
        from langchain_openai import ChatOpenAI

        clean_base = base_url.strip().rstrip("/")
        extra_headers: dict[str, str] = {}
        if "openrouter.ai" in clean_base.lower():
            extra_headers["HTTP-Referer"] = "http://localhost:8765"
            extra_headers["X-Title"] = "Game Localization Studio Agent"
        return ChatOpenAI(
            base_url=clean_base,
            api_key=api_key.strip() or "lm-studio",
            model=model.strip(),
            temperature=temperature,
            timeout=180.0,
            max_retries=1,
            default_headers=extra_headers or None,
        )

    @staticmethod
    def _pack_token_budget_batches(
        scene_groups: dict[str, list[tuple[str, dict[str, Any]]]],
        max_lines: int = 24,
        max_chars: int = 1800,
    ) -> list[tuple[str, list[tuple[str, dict[str, Any]]]]]:
        """Pack scenes into balanced token-budget batches so micro-scenes share one KV-cached request."""
        batches: list[tuple[str, list[tuple[str, dict[str, Any]]]]] = []
        cur_items: list[tuple[str, dict[str, Any]]] = []
        cur_scenes: list[str] = []
        cur_chars = 0

        def _flush() -> None:
            nonlocal cur_items, cur_scenes, cur_chars
            if not cur_items:
                return
            if len(cur_scenes) == 1:
                label = cur_scenes[0]
            else:
                label = f"{cur_scenes[0]} (+{len(cur_scenes) - 1} مشهد)"
            batches.append((label, cur_items))
            cur_items = []
            cur_scenes = []
            cur_chars = 0

        for sp in sorted(scene_groups, key=natural_sort_key):
            items = scene_groups[sp]
            for sname, entry in items:
                est_chars = len(str(entry.get("source") or "")) + 48
                if cur_items and (len(cur_items) >= max_lines or (cur_chars + est_chars) > max_chars):
                    _flush()
                cur_items.append((sname, entry))
                if not cur_scenes or cur_scenes[-1] != sp:
                    cur_scenes.append(sp)
                cur_chars += est_chars
            # If the current batch already has a full normal scene (>= 8 lines) and we crossed a scene boundary, flush cleanly
            if len(cur_items) >= max(8, max_lines // 2):
                _flush()
        _flush()
        return batches

    def _run_scene_harness(
        self,
        llm: Any,
        llm_fix: Any,
        game_name: str,
        scene_name: str,
        chunk_items: list[tuple[str, dict[str, Any]]],
        prev_ctx: list[str],
        characters: dict[str, dict[str, Any]],
        style_prompt: str,
        context_notes: str,
        glossary: str,
        target_language: str = "Arabic",
        disable_thinking: bool = False,
        max_repair_rounds: int = 2,
        stop_check: Any = None,
        sys_prompt_override: str = "",
    ) -> dict[str, Any]:
        """Core reusable Agent Harness: DRAFT -> EVALUATE -> REPAIR (up to max_repair_rounds) -> ESCALATE."""
        from langchain_core.messages import HumanMessage, SystemMessage

        t0 = time.monotonic()
        no_think = "/no_think\n" if disable_thinking else ""
        speaker_names_low = set(characters.keys())
        prepared = [prepare_for_llm(str(e.get("source") or "")) for _, e in chunk_items]
        raw_sources = [str(e.get("source") or "") for _, e in chunk_items]
        glossary_slice = filter_glossary_for_batch(glossary, raw_sources)

        # Static System Prompt for KV/Prompt Cache reuse when provided; fallback builds per-scene sheet
        if sys_prompt_override:
            sys_prompt = sys_prompt_override
        else:
            scene_char_lines: list[str] = []
            hay_scene = ("\n".join(f"{e.get('key','')} {e.get('source','')}" for _, e in chunk_items)).lower()
            for low, rec in sorted(characters.items(), key=lambda kv: -kv[1].get("mentions", 0)):
                if re.search(rf"(?:^|[_\-\s:\[]){re.escape(low)}(?:$|[_\-\s:\]])", hay_scene):
                    ar_p = f" -> {rec['arabic_name']}" if rec.get("arabic_name") else ""
                    scene_char_lines.append(f"- {rec['name']}{ar_p}: {_gender_label_ar(rec.get('gender', 'unknown'))}")
            sys_prompt = _build_agent_system_prompt(
                style_prompt,
                game_name,
                context_notes,
                characters_block="\n".join(scene_char_lines),
                target_language=target_language,
            )

        # Dynamic per-batch content as clean JSON items (eliminates standalone [SCENE:] echo bleed!)
        user_lines: list[str] = [f"BATCH: {scene_name}"]
        if prev_ctx:
            user_lines.append("PREVIOUS DIALOGUE (read-only context):")
            user_lines.extend(prev_ctx[-3:])
            user_lines.append("")
        if glossary_slice:
            user_lines.append("GLOSSARY:")
            user_lines.append(glossary_slice)
            user_lines.append("")

        hints: list[tuple[str, dict[str, Any] | None]] = []
        json_items: list[dict[str, Any]] = []
        for idx, ((sname, entry), prep) in enumerate(zip(chunk_items, prepared), start=1):
            sp_here = _scene_prefix(sname, str(entry.get("key", "")))
            hint_str, char_rec = _detect_speaker_hint(str(entry.get("key", "")), str(entry.get("source", "")), characters)
            hints.append((hint_str, char_rec))
            block_body = prep.clean_text.replace("\\n", "\n")
            item_obj: dict[str, Any] = {
                "id": idx,
                "scene": sp_here,
                "text": block_body,
            }
            if hint_str:
                item_obj["speaker"] = hint_str
            if re.search(r"(?:^|\n)\s*CC\s*:", block_body) or re.search(r"(?:^|\n)\s*NO_CC\s*:", block_body):
                item_obj["keep_prefixes"] = True
            json_items.append(item_obj)

        user_lines.append("INPUT JSON ITEMS (return matching Pydantic JSON {'items':[...]}):")
        user_lines.append(json.dumps({"items": json_items}, ensure_ascii=False))

        user_prompt = no_think + "\n".join(user_lines)
        resp = llm.invoke([SystemMessage(content=sys_prompt), HumanMessage(content=user_prompt)])
        raw_reply = resp.content if isinstance(resp.content, str) else str(resp.content)
        parsed, parsed_asks = _parse_structured_batch_output(raw_reply)

        results: list[dict[str, Any]] = []
        initial_passed = 0
        final_passed = 0
        self_fixed = 0
        questions = 0
        defects_by_reason: dict[str, int] = {}

        for idx, ((sname, entry), prep, (hint_str, char_rec)) in enumerate(zip(chunk_items, prepared, hints), start=1):
            if stop_check and stop_check():
                break
            src_raw = str(entry.get("source") or "")
            key = str(entry.get("key") or "")

            # Voluntary agent question (from Pydantic ask_user=True or legacy ?ASK:)
            if idx in parsed_asks:
                q_text, q_draft = parsed_asks[idx]
                questions += 1
                results.append({
                    "sheet": sname, "key": key, "source": src_raw,
                    "status": "question", "reason": "AGENT_ASKED",
                    "question_ar": q_text, "draft": q_draft,
                    "initial_score": 0, "final_score": 0, "rounds": 0, "translation": "",
                })
                continue

            # Harness review sanitization: strip any leaked '[SCENE: ...]' lines before scoring!
            block_val = _sanitize_harness_echo(parsed.get(idx, ""))
            cand_escaped = block_val.replace("\r\n", "\\n").replace("\n", "\\n")
            ok0, issues0, score0 = evaluate_translation_line(
                prep.clean_text, cand_escaped, prep.masks, char_rec, speaker_names_low
            )
            if ok0:
                initial_passed += 1
                final_passed += 1
                tr_out = restore_from_llm(cand_escaped, prep, strip_diacritics=True)
                results.append({
                    "sheet": sname, "key": key, "source": src_raw,
                    "status": "accepted", "reason": "OK", "issues": [],
                    "initial_score": score0, "final_score": score0, "rounds": 0, "translation": tr_out,
                })
                continue

            for iss in issues0:
                defects_by_reason[iss] = defects_by_reason.get(iss, 0) + 1

            # Multi-round self-correction loop
            cur_ok, cur_issues, cur_score = ok0, issues0, score0
            cur_block, cur_escaped = block_val, cand_escaped
            rounds_used = 0
            asked_during_repair = False
            q_text_rep = ""

            for rnd in range(1, max_repair_rounds + 1):
                if stop_check and stop_check():
                    break
                rounds_used = rnd
                critique = "; ".join(cur_issues)
                fix_guidance = []
                if any("ENGLISH_LEFTOVER" in x for x in cur_issues):
                    fix_guidance.append("Translate/adapt ALL remaining English words naturally into Arabic.")
                if any("GENDER_MISMATCH" in x for x in cur_issues):
                    fix_guidance.append(f"Fix speaker gender agreement strictly ({hint_str}).")
                if "MISSING_CC_STRUCTURE" in cur_issues:
                    fix_guidance.append("Include BOTH 'CC:' and 'NO_CC:' lines exactly like the source.")
                if "MISSING_SECOND_SPEAKER_LINE" in cur_issues:
                    fix_guidance.append("Translate ALL dialogue lines (keep both '- ' lines on separate lines).")
                if "LINE_BLEED" in cur_issues or "MARKER_BLEED" in cur_issues:
                    fix_guidance.append("Remove any extra line numbers like '30|' or '<<<N>>>' and translate ONLY this single item.")

                repair_item: dict[str, Any] = {
                    "id": 1,
                    "text": prep.clean_text.replace("\\n", "\n"),
                }
                if hint_str:
                    repair_item["speaker"] = hint_str
                if cur_block:
                    repair_item["previous_draft"] = cur_block
                fix_prompt = (
                    f"{no_think}Fix ONLY this localization item (Repair Round {rnd}/{max_repair_rounds}).\n"
                    f"CRITIQUE FAILED: [{critique}]\n"
                    + ("\n".join(f"- {g}" for g in fix_guidance) + "\n" if fix_guidance else "")
                    + f"INPUT JSON ITEM:\n{json.dumps(repair_item, ensure_ascii=False)}\n"
                    + 'Return STRICT JSON matching the Pydantic schema: {"items":[{"id":1,"translation":"...","ask_user":false,"question_ar":""}]}. '
                    + "If genuinely unsure, set ask_user=true and write a short Arabic question in question_ar."
                )
                try:
                    fix_resp = llm_fix.invoke([SystemMessage(content=sys_prompt), HumanMessage(content=fix_prompt)])
                    fix_raw = fix_resp.content if isinstance(fix_resp.content, str) else str(fix_resp.content)
                    fix_tr_map, fix_asks_map = _parse_structured_batch_output(fix_raw)
                    if 1 in fix_asks_map or fix_asks_map:
                        q_t2, q_d2 = fix_asks_map[1] if 1 in fix_asks_map else next(iter(fix_asks_map.values()))
                        asked_during_repair = True
                        q_text_rep = q_t2
                        cur_block = _sanitize_harness_echo(q_d2) or cur_block
                        break
                    if 1 in fix_tr_map:
                        fix_block = fix_tr_map[1]
                    elif fix_tr_map:
                        fix_block = next(iter(fix_tr_map.values()))
                    else:
                        stripped_fix = _strip_think_blocks(fix_raw).strip()
                        # Never let a malformed raw JSON wrapper clobber a cleaner draft
                        if '"items"' in stripped_fix and '"translation"' in stripped_fix:
                            fix_block = cur_block
                        else:
                            fix_block = stripped_fix
                    fix_block = _sanitize_harness_echo(fix_block)
                    is_q2, q_t2, q_d2 = _extract_ask(fix_block)
                    if is_q2:
                        asked_during_repair = True
                        q_text_rep = q_t2
                        cur_block = _sanitize_harness_echo(q_d2) or cur_block
                        break
                    fix_escaped = fix_block.replace("\r\n", "\\n").replace("\n", "\\n")
                    ok_r, issues_r, score_r = evaluate_translation_line(
                        prep.clean_text, fix_escaped, prep.masks, char_rec, speaker_names_low
                    )
                    cur_block, cur_escaped = fix_block, fix_escaped
                    cur_ok, cur_issues, cur_score = ok_r, issues_r, score_r
                    if cur_ok:
                        break
                except Exception:
                    break

            if cur_ok:
                final_passed += 1
                self_fixed += 1
                tr_out = restore_from_llm(cur_escaped, prep, strip_diacritics=True)
                results.append({
                    "sheet": sname, "key": key, "source": src_raw,
                    "status": "self_fixed", "reason": "OK", "initial_issues": issues0,
                    "initial_score": score0, "final_score": cur_score, "rounds": rounds_used, "translation": tr_out,
                })
            else:
                questions += 1
                reason_str = ", ".join(cur_issues)
                q_msg = (
                    q_text_rep
                    if asked_during_repair
                    else f"تعذّر اعتماد هذا السطر بعد {rounds_used} محاولة إصلاح ({reason_str}). يرجى مراجعته واعتماد الصياغة الصحيحة."
                )
                results.append({
                    "sheet": sname, "key": key, "source": src_raw,
                    "status": "question", "reason": reason_str, "initial_issues": issues0,
                    "question_ar": q_msg, "draft": cur_block,
                    "initial_score": score0, "final_score": cur_score, "rounds": rounds_used, "translation": "",
                })

        scores = [r["final_score"] for r in results if r["status"] != "question" or r["final_score"] > 0]
        return {
            "scene": scene_name,
            "total": len(chunk_items),
            "initial_passed": initial_passed,
            "final_passed": final_passed,
            "self_fixed": self_fixed,
            "questions": questions,
            "avg_score": round(sum(scores) / len(scores), 1) if scores else 0.0,
            "defects_by_reason": defects_by_reason,
            "elapsed_s": round(time.monotonic() - t0, 2),
            "results": results,
        }

    def start(
        self,
        project_id: str,
        base_url: str,
        api_key: str,
        model: str,
        mode: str = "untranslated",  # untranslated | defective_only
        scene_batch_size: int = 12,
        max_entries: int = 0,
        style_preset: str = "natural_ar",
        context_notes: str = "",
        glossary: str = "",
        categories: list[str] | None = None,
        disable_thinking: bool = False,
        target_language: str = "Arabic",
        workers: int = 4,
    ) -> dict[str, Any]:
        if not _langchain_available():
            raise RuntimeError("مكتبة LangChain غير مثبتة. نفّذ: pip install langchain-core langchain-openai")
        if not model.strip():
            raise ValueError("يرجى اختيار أو كتابة اسم النموذج أولاً.")
        scene_batch_size = max(1, min(30, int(scene_batch_size or 12)))
        max_entries = max(0, int(max_entries or 0))
        workers = max(1, min(8, int(workers or 1)))
        if mode not in ("untranslated", "defective_only"):
            mode = "untranslated"

        st = self.load_agent_state(project_id)
        if context_notes is not None:
            st["context_notes"] = context_notes.strip()
            self.save_agent_state(project_id, st)

        with self._lock:
            prev = self._jobs.get(project_id)
            if prev is not None and prev.thread is not None and prev.thread.is_alive():
                if prev.state in ("running", "paused"):
                    raise ValueError("هناك مهمة وكيل ترجمة جارية بالفعل لهذا المشروع.")
                prev.thread.join(timeout=3.0)
                if prev.thread.is_alive():
                    raise ValueError("الوكيل السابق ما زال يتوقف، حاول بعد لحظات.")

            job = _AgentJobState(project_id, model.strip(), mode=mode, workers=workers)
            t = threading.Thread(
                target=self._run_agent,
                args=(
                    job,
                    base_url,
                    api_key,
                    model.strip(),
                    mode,
                    scene_batch_size,
                    max_entries,
                    style_preset,
                    context_notes.strip(),
                    glossary.strip(),
                    set(categories) if categories else None,
                    disable_thinking,
                    target_language.strip() or "Arabic",
                    workers,
                ),
                daemon=True,
                name=f"loc-agent-{project_id}",
            )
            job.thread = t
            self._jobs[project_id] = job
            t.start()
        return self.get_status(project_id)

    def _run_agent(
        self,
        job: _AgentJobState,
        base_url: str,
        api_key: str,
        model: str,
        mode: str,
        scene_batch_size: int,
        max_entries: int,
        style_preset: str,
        context_notes: str,
        glossary: str,
        wanted_categories: set[str] | None,
        disable_thinking: bool,
        target_language: str,
        workers: int = 1,
    ) -> None:
        from .ai_translator import STYLE_PRESETS

        try:
            proj = self.store.load_project(job.project_id)
            game_name = proj.get("game_name", "Game")
            sheets = self.store.load_sheets(job.project_id)
            if not sheets:
                raise ValueError("لا توجد نصوص مستخرجة للمشروع.")
            with job.lock:
                job.sheets_ref = sheets

            # Replay any leftover WAL entries from a prior crash/hard-stop
            replayed = self._replay_wal(job.project_id, sheets)
            if replayed > 0:
                self.store.save_sheets(job.project_id, sheets)
                self._clear_wal(job.project_id)
                with job.lock:
                    job.log(f"تم استرجاع {replayed} ترجمة من سجل الحفظ السريع (WAL).")

            # 1. Group entries by scene in natural chronological order
            scene_groups: dict[str, list[tuple[str, dict[str, Any]]]] = {}
            all_by_scene: dict[str, list[dict[str, Any]]] = {}
            target_entries_for_discovery: list[tuple[str, dict[str, Any]]] = []
            collected = 0

            for sheet_name in sorted(sheets):
                entries = sorted(sheets[sheet_name], key=lambda e: natural_sort_key(str(e.get("key", ""))))
                for e in entries:
                    k = str(e.get("key", ""))
                    src = str(e.get("source") or "")
                    tr = str(e.get("translation") or "")
                    sp = _scene_prefix(sheet_name, k)
                    all_by_scene.setdefault(sp, []).append(e)
                    if not src.strip() or not is_translatable(src):
                        continue
                    if wanted_categories is not None:
                        cat = classify_entry(sheet_name, k, src, str(e.get("context", "")))
                        if cat not in wanted_categories:
                            continue
                    if mode == "untranslated":
                        if tr.strip():
                            continue
                    else:
                        if not tr.strip():
                            continue
                        is_bad, _ = _check_entry_defect(src, tr)
                        if not is_bad:
                            continue
                    if max_entries > 0 and collected >= max_entries:
                        break
                    collected += 1
                    scene_groups.setdefault(sp, []).append((sheet_name, e))
                    target_entries_for_discovery.append((sheet_name, e))
                if max_entries > 0 and collected >= max_entries:
                    break

            if not scene_groups:
                with job.lock:
                    job.state = "completed"
                    job.log(
                        "لا توجد سطور معيبة تحتاج إصلاحاً!"
                        if mode == "defective_only"
                        else "كل النصوص المستهدفة مترجمة بالفعل!"
                    )
                return

            # 2. Automatic Character Discovery (reusing agent-generated regex & ignore list if available!)
            agent_state = self.load_agent_state(job.project_id)
            disc_profile = agent_state.get("discovery_profile") or {}
            characters = discover_characters(
                target_entries_for_discovery,
                existing_characters=agent_state.get("characters", {}),
                context_notes=context_notes,
                key_speaker_regex=str(disc_profile.get("key_speaker_regex") or ""),
                extra_ignore_words=set(disc_profile.get("events_or_objects_to_ignore") or []),
            )
            agent_state["characters"] = characters
            self.save_agent_state(job.project_id, agent_state)

            unclear_chars = [
                rec for rec in characters.values()
                if not rec.get("confirmed") and rec.get("gender", "unknown") == "unknown"
            ]
            for rec in unclear_chars[:12]:
                sample_line = (rec.get("samples") or [""])[0]
                self.add_question(
                    job.project_id,
                    sheet="Characters",
                    key=rec["name"],
                    source=sample_line or f"Character: {rec['name']}",
                    question_ar=f"اكتشف الوكيل شخصية «{rec['name']}» ({rec.get('mentions', 1)} ظهور) وجنسها غير واضح. اكتب: الاسم العربي | ذكر أو أنثى أو محايد",
                    reason_code="CHARACTER_GENDER",
                    draft=f"{rec.get('arabic_name') or rec['name']} | ",
                    context="Character Discovery",
                    character_key=rec["name"].lower(),
                )

            with job.lock:
                job.characters_discovered = len(characters)
                if unclear_chars:
                    job.questions_added += min(len(unclear_chars), 12)
                    job.log(
                        f"اكتشاف تلقائي لـ {len(characters)} شخصية ({len(unclear_chars)} منها جنسها غير واضح — أُضيفت لأسئلة المستخدم)."
                    )

            # Token-budget dynamic batching: packs micro-scenes together to kill per-request overhead
            max_lines = max(12, min(28, scene_batch_size * 2)) if scene_batch_size <= 12 else min(30, scene_batch_size)
            chunks = self._pack_token_budget_batches(scene_groups, max_lines=max_lines, max_chars=1800)

            # Build ONE 100% static SystemMessage for KV/Prompt Cache reuse across ALL threads & batches!
            static_char_lines = [
                f"- {rec['name']}{' -> ' + rec['arabic_name'] if rec.get('arabic_name') else ''}: {_gender_label_ar(rec.get('gender', 'unknown'))}"
                for _low, rec in sorted(characters.items(), key=lambda kv: -kv[1].get("mentions", 0))[:40]
            ]
            style_prompt = STYLE_PRESETS.get(style_preset, STYLE_PRESETS["natural_ar"])["prompt"]
            static_sys_prompt = _build_agent_system_prompt(
                style_prompt,
                game_name,
                context_notes,
                characters_block="\n".join(static_char_lines),
                target_language=target_language,
            )

            active_workers = max(1, min(workers, len(chunks)))
            with job.lock:
                job.workers = active_workers
                job.scenes_total = len(chunks)
                job.items_total = collected
                job.log(
                    f"بدأ وكيل LangChain ({model}) — {collected} بنداً في {len(chunks)} دفعة ديناميكية "
                    f"({len(scene_groups)} مشهد · {active_workers} ثريد · KV-Cache ثابت · WAL فعّال)."
                )

            llm = self._make_llm(base_url, api_key, model, temperature=0.25)
            llm_fix = self._make_llm(base_url, api_key, model, temperature=0.1)

            total_init_pass = [0]
            total_final_pass = [0]
            total_score_sum = [0.0]
            total_score_cnt = [0]
            all_defects: dict[str, int] = {}
            next_chunk_idx = [0]
            dirty_since_flush = [0]
            last_flush_ts = [time.monotonic()]

            def _maybe_flush_locked(force: bool = False) -> None:
                if dirty_since_flush[0] <= 0:
                    return
                now = time.monotonic()
                if force or dirty_since_flush[0] >= 10 or (now - last_flush_ts[0]) >= 15.0:
                    self.store.save_sheets(job.project_id, sheets)
                    self._clear_wal(job.project_id)
                    job.log(f"حفظ دوري (compaction) إلى sheets.json بعد {dirty_since_flush[0]} دفعة.")
                    dirty_since_flush[0] = 0
                    last_flush_ts[0] = now

            def _worker_loop(worker_num: int) -> None:
                while True:
                    if job.stop_flag:
                        break
                    job.pause_event.wait()
                    with job.lock:
                        if job.stop_flag or next_chunk_idx[0] >= len(chunks):
                            break
                        chunk_idx = next_chunk_idx[0] + 1
                        sp, chunk_items = chunks[next_chunk_idx[0]]
                        next_chunk_idx[0] += 1
                        first_scene = _scene_prefix(chunk_items[0][0], str(chunk_items[0][1].get("key", "")))
                        prev_ctx: list[str] = []
                        for e_prev in all_by_scene.get(first_scene, []):
                            tr_p = str(e_prev.get("translation") or "").strip()
                            src_p = str(e_prev.get("source") or "").strip()
                            if tr_p and src_p:
                                prev_ctx.append(f"- {src_p[:70]} => {tr_p[:70]}")
                        job.log(f"ثريد {worker_num} · دفعة {chunk_idx}/{len(chunks)}: {sp} ({len(chunk_items)} سطر)...")

                    rep = self._run_scene_harness(
                        llm=llm,
                        llm_fix=llm_fix,
                        game_name=game_name,
                        scene_name=sp,
                        chunk_items=chunk_items,
                        prev_ctx=prev_ctx,
                        characters=characters,
                        style_prompt=style_prompt,
                        context_notes=context_notes,
                        glossary=glossary,
                        target_language=target_language,
                        disable_thinking=disable_thinking,
                        max_repair_rounds=1,
                        stop_check=lambda: job.stop_flag,
                        sys_prompt_override=static_sys_prompt,
                    )

                    pending_qs: list[tuple[str, dict[str, Any]]] = []
                    wal_records: list[dict[str, str]] = []
                    with job.lock:
                        total_init_pass[0] += rep["initial_passed"]
                        total_final_pass[0] += rep["final_passed"]
                        for k_r, v_r in rep["defects_by_reason"].items():
                            all_defects[k_r] = all_defects.get(k_r, 0) + v_r

                        for r, (sname, entry) in zip(rep["results"], chunk_items):
                            if r["status"] in ("accepted", "self_fixed"):
                                entry["translation"] = r["translation"]
                                wal_records.append({"sheet": sname, "key": str(entry.get("key", "")), "translation": r["translation"]})
                                total_score_sum[0] += r["final_score"]
                                total_score_cnt[0] += 1
                                job.updated_entries += 1
                                if r["status"] == "self_fixed":
                                    job.self_fixed += 1
                                job.items_done += 1
                            else:
                                pending_qs.append((sname, r))
                                job.questions_added += 1
                                job.items_done += 1

                        job.scenes_done += 1
                        job.avg_score = round(total_score_sum[0] / total_score_cnt[0], 1) if total_score_cnt[0] else 0.0
                        job.log(
                            f"ثريد {worker_num} · أنهى دفعة {chunk_idx}/{len(chunks)} "
                            f"({rep['final_passed']}/{rep['total']} مقبول · {rep['elapsed_s']}s)."
                        )

                    # O(1) crash-safe WAL write outside job lock, then periodic atomic compaction
                    if wal_records:
                        self._append_wal(job.project_id, wal_records)
                        with job.lock:
                            dirty_since_flush[0] += 1
                            _maybe_flush_locked(force=False)

                    for sname, r in pending_qs:
                        self.add_question(
                            job.project_id,
                            sname,
                            r["key"],
                            r["source"],
                            r["question_ar"],
                            r["reason"],
                            draft=r.get("draft", ""),
                            context=sp,
                        )

            try:
                with ThreadPoolExecutor(max_workers=active_workers) as pool:
                    futures = [pool.submit(_worker_loop, w + 1) for w in range(active_workers)]
                    for fut in futures:
                        fut.result()
            finally:
                # Always compact any remaining WAL entries cleanly even if a worker raised
                with job.lock:
                    _maybe_flush_locked(force=True)

            # Persist run evaluation summary
            st_final = self.load_agent_state(job.project_id)
            st_final["last_eval"] = {
                "timestamp": datetime.datetime.now().isoformat(timespec="seconds"),
                "model": model,
                "mode": mode,
                "workers": active_workers,
                "items_processed": job.items_done,
                "initial_pass_rate": round(total_init_pass[0] / max(1, job.items_done) * 100.0, 1),
                "final_pass_rate": round(total_final_pass[0] / max(1, job.items_done) * 100.0, 1),
                "self_fixed": job.self_fixed,
                "questions_added": job.questions_added,
                "avg_score": job.avg_score,
                "defects_by_reason": all_defects,
                "characters_discovered": len(characters),
                "characters_needing_gender": len(unclear_chars),
            }
            self.save_agent_state(job.project_id, st_final)

            with job.lock:
                if job.stop_flag:
                    job.state = "stopped"
                    job.log(f"توقف الوكيل بأمان — حُفظ {job.updated_entries} سطراً و{job.questions_added} سؤال للمستخدم.")
                else:
                    job.state = "completed"
                    job.log(
                        f"اكتمل الوكيل! حُدّث {job.updated_entries} سطراً · "
                        f"معدل الجودة: {job.avg_score}/100 · إصلاح ذاتي: {job.self_fixed} · أسئلة: {job.questions_added}."
                    )
        except Exception as exc:
            with job.lock:
                job.state = "error"
                job.error = str(exc)
                job.log(f"خطأ في الوكيل: {exc}")

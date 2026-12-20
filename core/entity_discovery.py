"""Game-agnostic multi-source entity discovery: local stats + Fandom MediaWiki + Wikipedia + LLM reconciliation."""

from __future__ import annotations

import datetime
import json
import os
import re
import time
import urllib.parse
import urllib.request
from typing import Any

# Universal engine/UI words only — never hardcode game-specific character/level names!
UNIVERSAL_NON_CHARACTER_WORDS = {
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
    "laughs", "laughing", "sigh", "sighs", "sighing", "gasps", "gasping", "scream", "screams",
    "screaming", "crying", "whispering", "yelling", "panting", "groaning", "grunting", "chuckles",
}

COMMON_SHORT_OR_AMBIGUOUS_WORDS = {
    "may", "will", "art", "max", "hope", "grace", "joy", "sky", "ash", "mark", "bill", "rob",
    "bob", "ben", "sam", "lee", "jay", "ray", "kim", "pat", "sue", "ann", "eve", "ada", "leo",
    "ace", "van", "don", "guy", "red", "blue", "dot", "kit", "mac", "ted", "tom", "tim", "dan",
}

_CHAR_CAT_RE = re.compile(
    r"\b(?:characters?|npcs?|protagonists?|antagonists?|boss(?:es)?|companions?|party(?:\s+members)?|"
    r"playable|cast|merchants?|vendors?|deities|spirits?|allies|villains?)\b",
    re.IGNORECASE,
)
_EXCL_CAT_RE = re.compile(
    r"\b(?:locations?|areas?|zones?|regions?|worlds?|levels?|chapters?|acts?|quests?|missions?|"
    r"events?|items?|objects?|tools?|weapons?|skills?|abilities|collectibles?|achievements?|"
    r"trophies|soundtrack|mechanics|minigames?|puzzles?|settings?|places?)\b",
    re.IGNORECASE,
)

_BRACKET_SPEAKER_RE = re.compile(r"\[([A-Z][A-Za-z0-9 .'-]{1,28})\]")
_COLON_SPEAKER_RE = re.compile(r"^\s*([A-Z][A-Za-z .'-]{1,24})\s*:\s+\S")
_KEY_TOKEN_SPLIT_RE = re.compile(r"[/\\:._\-\[\]]+")

_INFOBOX_GENDER_RE = re.compile(r"\|\s*(?:gender|sex|pronouns?)\s*=\s*([^\n\|{}<]+)", re.IGNORECASE)
_INFOBOX_ROLE_RE = re.compile(r"\|\s*(?:role|type|occupation|affiliation)\s*=\s*([^\n\|{}<]+)", re.IGNORECASE)

_UA = {"User-Agent": "GameLocalizationStudio/0.1 (local localization tool)"}
_WIKI_CACHE_TTL_S = 7 * 24 * 3600


def _http_get_json(url: str, timeout: float = 6.0) -> dict[str, Any] | None:
    try:
        req = urllib.request.Request(url, headers=_UA)
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return json.loads(r.read().decode("utf-8", errors="replace"))
    except Exception:
        return None


def _normalize_gender(raw: str) -> str:
    low = (raw or "").strip().lower()
    if any(t in low for t in ("female", "woman", "girl", "she/her", "أنثى", "انثى", "مؤنث")):
        return "female"
    if any(t in low for t in ("male", "man", "boy", "he/him", "ذكر", "مذكر")):
        return "male"
    if any(t in low for t in ("neutral", "non-binary", "nonbinary", "they/them", "plural", "object", "machine", "none", "محايد", "جمع")):
        return "neutral"
    return "unknown"


def _candidate_slugs(game_name: str) -> list[str]:
    clean = re.sub(r"[^a-zA-Z0-9\s]", "", (game_name or "").lower()).strip()
    if not clean:
        return []
    words = clean.split()
    slugs: list[str] = []
    compact = "".join(words)
    hyphen = "-".join(words)
    for s in (compact, hyphen):
        if s and s not in slugs:
            slugs.append(s)
    # Strip trailing common edition words
    stripped = re.sub(r"\b(?:the|game|edition|remastered|definitive|goty|enhanced|hd|pc)\b", "", clean).strip()
    sw = stripped.split()
    if sw:
        sc = "".join(sw)
        sh = "-".join(sw)
        for s in (sc, sh):
            if s and s not in slugs:
                slugs.append(s)
    return slugs[:4]


def _split_camel(text: str) -> str:
    return re.sub(r"([a-z0-9])([A-Z])", r"\1 \2", text or "")


def _token_overlap(a: str, b: str) -> float:
    sa = _split_camel(a)
    sb = _split_camel(b)
    ta = set(re.findall(r"[a-z0-9]+", sa.lower()))
    tb = set(re.findall(r"[a-z0-9]+", sb.lower()))
    if not ta or not tb:
        return 0.0
    tok_score = len(ta & tb) / max(1, min(len(ta), len(tb)))
    # Also handle fused names like 'ItTakesTwo' vs 'It Takes Two Wiki'
    ca = re.sub(r"[^a-z0-9]", "", (a or "").lower())
    cb = re.sub(r"[^a-z0-9]", "", (b or "").lower())
    if ca and cb and len(ca) >= 4 and (ca in cb or cb in ca):
        return max(tok_score, 1.0)
    return tok_score


def canonical_entity_key(name: str) -> str:
    """Collapse spacing/punctuation variants (e.g. 'Dr.Hakim' == 'Dr. Hakim', 'MoonBaboon' == 'Moon Baboon')."""
    return re.sub(r"[^a-z0-9]", "", (name or "").lower())


def match_mode_for_name(name: str) -> str:
    clean = (name or "").strip().lower()
    if len(clean) <= 3 or clean in COMMON_SHORT_OR_AMBIGUOUS_WORDS:
        return "strict_slot"
    return "word_boundary"


def _merge_character_variant(target: dict[str, Any], variant: dict[str, Any]) -> None:
    """Fold an alias/spacing variant into the canonical character record without losing info."""
    vname = str(variant.get("name") or "").strip()
    if vname and vname.lower() != str(target.get("name") or "").lower():
        aliases = list(target.get("aliases") or [])
        if vname not in aliases:
            aliases.append(vname)
        target["aliases"] = aliases
    target["mentions"] = max(int(target.get("mentions", 0)), int(variant.get("mentions", 0)))
    if not target.get("arabic_name") and variant.get("arabic_name"):
        target["arabic_name"] = variant["arabic_name"]
    if target.get("gender", "unknown") == "unknown" and variant.get("gender", "unknown") != "unknown":
        target["gender"] = variant["gender"]
        target["confidence"] = variant.get("confidence", target.get("confidence", "medium"))
    if variant.get("confirmed"):
        target["confirmed"] = True
    if not target.get("samples") and variant.get("samples"):
        target["samples"] = variant["samples"]


def _dedupe_character_dict(raw_chars: dict[str, dict[str, Any]]) -> dict[str, dict[str, Any]]:
    """Deduplicate character dict entries that differ only by spaces/dots/punctuation."""
    by_canon: dict[str, tuple[str, dict[str, Any]]] = {}
    for k, rec in raw_chars.items():
        if not isinstance(rec, dict):
            continue
        ck = canonical_entity_key(rec.get("name", k))
        if not ck:
            continue
        if ck not in by_canon:
            by_canon[ck] = (k.lower(), dict(rec))
            continue
        cur_k, cur_rec = by_canon[ck]
        # Prefer confirmed/wiki/spaced display names as the canonical key
        prefer_new = (
            (bool(rec.get("confirmed")) and not bool(cur_rec.get("confirmed")))
            or (rec.get("source") in ("fandom", "wikipedia") and cur_rec.get("source") not in ("fandom", "wikipedia") and not cur_rec.get("confirmed"))
            or (" " in str(rec.get("name", "")) and " " not in str(cur_rec.get("name", "")) and rec.get("confirmed") == cur_rec.get("confirmed"))
        )
        if prefer_new:
            new_rec = dict(rec)
            _merge_character_variant(new_rec, cur_rec)
            by_canon[ck] = (k.lower(), new_rec)
        else:
            _merge_character_variant(cur_rec, rec)
    return {k: rec for k, rec in by_canon.values()}


def migrate_agent_state(state: dict[str, Any]) -> dict[str, Any]:
    """Ensure new additive schema keys exist, lazily migrating legacy events_or_objects_to_ignore lists."""
    state.setdefault("pending_questions", [])
    state.setdefault("context_notes", "")
    state.setdefault("characters", {})
    state.setdefault("places_or_events", {})
    state.setdefault("dismissed_entities", [])
    state.setdefault("last_eval", None)

    dp = state.get("discovery_profile") or {}
    if isinstance(dp, dict):
        legacy_ign = dp.get("events_or_objects_to_ignore") or []
        pe: dict[str, dict[str, Any]] = state["places_or_events"]
        for w in legacy_ign:
            wl = str(w).strip().lower()
            if wl and wl not in pe:
                pe[wl] = {
                    "name": str(w).strip(),
                    "kind": "unknown",
                    "source": "llm",
                    "confidence": "medium",
                    "confirmed": False,
                }
    # Normalize & deduplicate spacing/punctuation character variants (e.g. 'Dr.Hakim' -> 'Dr. Hakim')
    for k, rec in list(state["characters"].items()):
        if isinstance(rec, dict):
            rec.setdefault("source", "heuristic")
            rec.setdefault("role", "unknown")
            rec.setdefault("aliases", [])
            rec.setdefault("match_mode", match_mode_for_name(rec.get("name", k)))
    state["characters"] = _dedupe_character_dict(state["characters"])
    # Drop duplicate pending CHARACTER_GENDER questions whose canonical entity already has a known/confirmed gender
    known_canon = {
        canonical_entity_key(rec.get("name", k))
        for k, rec in state["characters"].items()
        if rec.get("confirmed") or rec.get("gender", "unknown") != "unknown"
    }
    state["pending_questions"] = [
        q for q in state["pending_questions"]
        if not (
            q.get("reason_code") == "CHARACTER_GENDER"
            and canonical_entity_key(q.get("character_key") or q.get("key") or "") in known_canon
        )
    ]
    return state


def extract_local_candidates(
    entries_with_sheet: list[tuple[str, dict[str, Any]]],
    ui_sheets_ratio_threshold: float = 0.7,
) -> dict[str, Any]:
    """Stage A: 100% offline format-agnostic speaker & entity extraction (brackets, colons, metadata)."""
    candidates: dict[str, dict[str, Any]] = {}
    corpus_tokens: set[str] = set()

    def _add(raw_name: str, sample: str, from_explicit_slot: bool, sheet_name: str, is_ui: bool) -> None:
        clean = re.sub(r"\s+", " ", raw_name).strip(" -_:,.")
        clean_base = re.sub(r"\s+(?:Voiceover|Recording|VO)$", "", clean, flags=re.IGNORECASE).strip()
        if not clean_base or len(clean_base) < 2 or len(clean_base) > 28:
            return
        if "_" in clean_base or any(ch.isdigit() for ch in clean_base):
            return
        low = clean_base.lower()
        if low in UNIVERSAL_NON_CHARACTER_WORDS:
            return
        if all(w.lower() in UNIVERSAL_NON_CHARACTER_WORDS for w in clean_base.split()):
            return
        b = candidates.setdefault(low, {
            "name": clean_base,
            "mentions": 0,
            "explicit_hits": 0,
            "ui_hits": 0,
            "samples": [],
            "sheets": set(),
        })
        b["mentions"] += 1
        if from_explicit_slot:
            b["explicit_hits"] += 1
        if is_ui:
            b["ui_hits"] += 1
        b["sheets"].add(sheet_name)
        if sample and len(b["samples"]) < 3:
            s_short = sample.replace("\r\n", " ").replace("\n", " ")[:95]
            if s_short not in b["samples"]:
                b["samples"].append(s_short)

    for sname, entry in entries_with_sheet:
        key = str(entry.get("key") or "")
        src = str(entry.get("source") or "")
        ctx = str(entry.get("context") or "")
        # Track lowercase word tokens from keys+text for wiki cross-verification
        for tok in re.findall(r"[A-Za-z][A-Za-z0-9]{2,}", f"{key} {src[:160]}"):
            corpus_tokens.add(tok.lower())

        is_ui = any(w in sname.lower() or w in key.lower() for w in ("menu", "options", "settings", "credits", "ui", "hud"))

        # 1. Explicit metadata speaker if adapter provides one
        sp_meta = str(entry.get("speaker") or "").strip()
        if sp_meta:
            _add(sp_meta, src, True, sname, is_ui)

        # 2. Explicit bracket speaker tag [Name]
        for m in _BRACKET_SPEAKER_RE.finditer(src):
            cand = m.group(1).strip()
            # Skip obvious parenthetical stage-direction style labels ending in -ing
            if cand.lower().endswith("ing") and " " not in cand:
                continue
            _add(cand, src, True, sname, is_ui)

        # 3. Leading VN/script style "Name: dialogue" (ignore CC / NO_CC / HTTP)
        m_col = _COLON_SPEAKER_RE.match(src)
        if m_col:
            cand_c = m_col.group(1).strip()
            if cand_c.lower() not in ("cc", "no_cc", "http", "https", "note", "tip", "warning"):
                _add(cand_c, src, True, sname, is_ui)

    # Filter out tokens appearing predominantly in UI sheets
    filtered: dict[str, dict[str, Any]] = {}
    for low, b in candidates.items():
        if b["mentions"] > 0 and (b["ui_hits"] / b["mentions"]) >= ui_sheets_ratio_threshold:
            continue
        b["sheets"] = sorted(b["sheets"])
        filtered[low] = b

    return {"candidates": filtered, "corpus_tokens": corpus_tokens}


def _count_overlap_with_corpus(names: list[str], corpus_tokens: set[str]) -> int:
    hits = 0
    for nm in names:
        toks = [t.lower() for t in re.findall(r"[A-Za-z][A-Za-z0-9]{2,}", nm)]
        if toks and all(t in corpus_tokens for t in toks):
            hits += 1
    return hits


def fetch_fandom_wiki_data(
    game_name: str,
    corpus_tokens: set[str],
    cache_path: str = "",
    timeout: float = 6.0,
) -> dict[str, Any] | None:
    """Stage B: Discover Fandom MediaWiki slug dynamically, crawl categories, fetch infobox genders, verify overlap."""
    if cache_path and os.path.isfile(cache_path):
        try:
            with open(cache_path, "r", encoding="utf-8") as f:
                cached = json.load(f)
            if (
                cached.get("game_name", "").lower() == game_name.lower()
                and (time.time() - cached.get("cached_ts", 0)) < _WIKI_CACHE_TTL_S
            ):
                return cached.get("data")
        except (OSError, ValueError):
            pass

    chosen_slug = ""
    chosen_sitename = ""
    for slug in _candidate_slugs(game_name):
        info_url = f"https://{slug}.fandom.com/api.php?" + urllib.parse.urlencode({
            "action": "query", "meta": "siteinfo", "siprop": "general", "format": "json"
        })
        res = _http_get_json(info_url, timeout=timeout)
        if not res:
            continue
        sitename = str(((res.get("query") or {}).get("general") or {}).get("sitename") or "")
        if sitename and _token_overlap(game_name, sitename) >= 0.5:
            chosen_slug = slug
            chosen_sitename = sitename
            break

    if not chosen_slug:
        return None

    api_base = f"https://{chosen_slug}.fandom.com/api.php"
    # Dynamically inspect wiki categories & prioritize sequel/subtitle-specific ones (e.g. 'Silksong')
    cat_res = _http_get_json(api_base + "?" + urllib.parse.urlencode({
        "action": "query", "list": "allcategories", "aclimit": 150, "format": "json"
    }), timeout=timeout)
    all_cats = [c.get("*", "") for c in ((cat_res or {}).get("query") or {}).get("allcategories", [])]

    sub_tokens = [
        t.lower() for t in re.findall(r"[A-Za-z0-9]{3,}", _split_camel(game_name))
        if t.lower() not in {"the", "and", "for", "game", "edition", "remastered", "definitive"}
    ]
    # Prefer the later/specific words of a title (e.g. 'silksong' over 'hollow'/'knight')
    def _cat_priority(cat_name: str) -> tuple[int, str]:
        cl = cat_name.lower()
        # Check if category explicitly names the specific subtitle token (last word first)
        for idx, tok in enumerate(reversed(sub_tokens)):
            if tok in cl:
                return (idx, cl)
        return (len(sub_tokens) + 1, cl)

    char_cats = sorted([c for c in all_cats if _CHAR_CAT_RE.search(c)], key=_cat_priority)[:4]
    excl_cats = sorted(
        [c for c in all_cats if _EXCL_CAT_RE.search(c) and not _CHAR_CAT_RE.search(c)],
        key=_cat_priority,
    )[:5]
    if not char_cats:
        char_cats = ["Characters", "NPCs"]
    if not excl_cats:
        excl_cats = ["Locations", "Chapters"]

    char_titles: list[str] = []
    seen_c: set[str] = set()
    for cat in char_cats:
        cm_res = _http_get_json(api_base + "?" + urllib.parse.urlencode({
            "action": "query", "list": "categorymembers", "cmtitle": f"Category:{cat}",
            "cmlimit": 80, "cmtype": "page", "format": "json"
        }), timeout=timeout)
        for m in ((cm_res or {}).get("query") or {}).get("categorymembers", []):
            t = str(m.get("title") or "").strip()
            if t and ":" not in t and t.lower() not in seen_c:
                seen_c.add(t.lower())
                char_titles.append(t)

    excl_titles: list[str] = []
    seen_e: set[str] = set()
    for cat in excl_cats:
        cm_res = _http_get_json(api_base + "?" + urllib.parse.urlencode({
            "action": "query", "list": "categorymembers", "cmtitle": f"Category:{cat}",
            "cmlimit": 80, "cmtype": "page", "format": "json"
        }), timeout=timeout)
        for m in ((cm_res or {}).get("query") or {}).get("categorymembers", []):
            t = str(m.get("title") or "").strip()
            if t and ":" not in t and t.lower() not in seen_e and t.lower() not in seen_c:
                seen_e.add(t.lower())
                excl_titles.append(t)

    # Cross-verification guard: prevent wrong wiki/sequel poisoning!
    overlap = _count_overlap_with_corpus(char_titles[:60] + excl_titles[:40], corpus_tokens)
    if overlap < 2 and len(char_titles) >= 3:
        return None

    # Fetch infobox gender/role ONLY for characters that actually appear in this game's text (batched by 20!)
    matched_titles = [
        t for t in char_titles
        if _count_overlap_with_corpus([t], corpus_tokens) > 0
    ][:40]

    char_details: dict[str, dict[str, Any]] = {}
    for i in range(0, len(matched_titles), 20):
        batch = matched_titles[i : i + 20]
        rev_res = _http_get_json(api_base + "?" + urllib.parse.urlencode({
            "action": "query", "prop": "revisions|categories", "rvprop": "content",
            "rvsection": 0, "cllimit": 20, "titles": "|".join(batch), "format": "json"
        }), timeout=timeout)
        pages = ((rev_res or {}).get("query") or {}).get("pages") or {}
        for _pid, pinfo in pages.items():
            title = str(pinfo.get("title") or "").strip()
            if not title:
                continue
            revs = pinfo.get("revisions") or []
            wikitext = str(revs[0].get("*", "")) if revs else ""
            cats_txt = " ".join(c.get("title", "") for c in (pinfo.get("categories") or []))
            gender = "unknown"
            role = "unknown"
            mg = _INFOBOX_GENDER_RE.search(wikitext)
            if mg:
                gender = _normalize_gender(mg.group(1))
            if gender == "unknown":
                if re.search(r"\bfemale characters?\b", cats_txt, re.IGNORECASE):
                    gender = "female"
                elif re.search(r"\bmale characters?\b", cats_txt, re.IGNORECASE):
                    gender = "male"
            mr = _INFOBOX_ROLE_RE.search(wikitext)
            if mr:
                role = re.sub(r"[\[\]{}]", "", mr.group(1)).strip()[:40]
            char_details[title.lower()] = {
                "name": title,
                "gender": gender,
                "role": role,
                "source": "fandom",
                "confidence": "high" if gender != "unknown" else "medium",
            }

    data = {
        "provider": "fandom",
        "url": f"https://{chosen_slug}.fandom.com",
        "title": chosen_sitename or chosen_slug,
        "overlap_hits": overlap,
        "char_categories": char_cats,
        "excl_categories": excl_cats,
        "all_character_titles": char_titles[:200],
        "characters": char_details,
        "places_or_events": [
            {"name": t, "kind": "location", "source": "fandom", "confidence": "high", "confirmed": False}
            for t in excl_titles[:150]
        ],
        "fetched_at": datetime.datetime.now().isoformat(timespec="seconds"),
    }

    if cache_path:
        try:
            os.makedirs(os.path.dirname(cache_path), exist_ok=True)
            tmp = f"{cache_path}.tmp"
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump({"game_name": game_name, "cached_ts": time.time(), "data": data}, f, ensure_ascii=False, indent=2)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, cache_path)
        except OSError:
            pass
    return data


def fetch_wikipedia_fallback(game_name: str, timeout: float = 5.0) -> dict[str, Any] | None:
    """Stage C: Verified Wikipedia summary fallback when Fandom is unavailable."""
    q = (game_name or "").strip()
    if len(q) < 2:
        return None
    sres = _http_get_json("https://en.wikipedia.org/w/api.php?" + urllib.parse.urlencode({
        "action": "query", "list": "search", "srsearch": f"{q} video game",
        "format": "json", "srlimit": 4,
    }), timeout=timeout)
    hits = ((sres or {}).get("query") or {}).get("search") or []
    best_title = ""
    for h in hits:
        t = str(h.get("title") or "")
        if _token_overlap(q, t) >= 0.5:
            best_title = t
            break
    if not best_title:
        return None
    enc = urllib.parse.quote(best_title.replace(" ", "_"))
    pres = _http_get_json(f"https://en.wikipedia.org/api/rest_v1/page/summary/{enc}", timeout=timeout)
    extract = str((pres or {}).get("extract") or "").strip()
    if not extract:
        return None
    return {
        "provider": "wikipedia",
        "url": f"https://en.wikipedia.org/wiki/{enc}",
        "title": best_title,
        "summary": extract[:1000],
        "overlap_hits": 1,
        "characters": {},
        "places_or_events": [],
        "fetched_at": datetime.datetime.now().isoformat(timespec="seconds"),
    }


def merge_entity_registries(
    local_candidates: dict[str, dict[str, Any]],
    wiki_data: dict[str, Any] | None,
    llm_result: dict[str, Any] | None,
    existing_characters: dict[str, dict[str, Any]] | None = None,
    existing_places: dict[str, dict[str, Any]] | None = None,
    dismissed_entities: set[str] | None = None,
) -> tuple[dict[str, dict[str, Any]], dict[str, dict[str, Any]]]:
    """Precedence: user confirmed > wiki exclusion > llm exclusion > universal stopword > wiki char > llm char > local."""
    dismissed = {d.lower() for d in (dismissed_entities or set())}
    places: dict[str, dict[str, Any]] = {
        k.lower(): dict(v) for k, v in (existing_places or {}).items()
    }
    chars: dict[str, dict[str, Any]] = {
        k.lower(): dict(v) for k, v in (existing_characters or {}).items()
    }

    # 1. Wiki exclusions
    if wiki_data:
        for pe in (wiki_data.get("places_or_events") or []):
            nm = str(pe.get("name") or "").strip()
            low = nm.lower()
            if not low or (low in chars and chars[low].get("confirmed")):
                continue
            places[low] = {
                "name": nm,
                "kind": pe.get("kind", "location"),
                "source": wiki_data.get("provider", "fandom"),
                "confidence": "high",
                "confirmed": False,
            }
            chars.pop(low, None)

    # 2. LLM exclusions
    if llm_result:
        for raw_ex in (llm_result.get("events_or_objects_to_ignore") or []):
            if isinstance(raw_ex, dict):
                nm = str(raw_ex.get("name") or "").strip()
                kind = str(raw_ex.get("kind") or "event").strip()
            else:
                nm = str(raw_ex).strip()
                kind = "event"
            low = nm.lower()
            if not low or (low in chars and chars[low].get("confirmed")):
                continue
            places.setdefault(low, {
                "name": nm, "kind": kind, "source": "llm", "confidence": "medium", "confirmed": False,
            })
            chars.pop(low, None)

    excluded_lows = set(places.keys()) | UNIVERSAL_NON_CHARACTER_WORDS

    # 3. Wiki characters (matched in actual game text!)
    if wiki_data:
        for low, wd in (wiki_data.get("characters") or {}).items():
            if low in excluded_lows or low in dismissed:
                continue
            existing = chars.get(low)
            if existing and existing.get("confirmed"):
                continue
            loc = local_candidates.get(low, {})
            chars[low] = {
                "name": wd["name"],
                "aliases": existing.get("aliases", []) if existing else [],
                "arabic_name": existing.get("arabic_name", "") if existing else "",
                "gender": wd.get("gender", "unknown"),
                "role": wd.get("role", "unknown"),
                "source": wiki_data.get("provider", "fandom"),
                "confidence": wd.get("confidence", "high"),
                "match_mode": match_mode_for_name(wd["name"]),
                "mentions": max(int(loc.get("mentions", 0)), int((existing or {}).get("mentions", 0)), 1),
                "confirmed": False,
                "samples": loc.get("samples", []) or (existing or {}).get("samples", []),
            }

    # 4. LLM characters
    if llm_result:
        for item in (llm_result.get("characters") or []):
            if not isinstance(item, dict):
                continue
            nm = str(item.get("name") or "").strip()
            low = nm.lower()
            if not low or low in excluded_lows or low in dismissed:
                continue
            existing = chars.get(low)
            if existing and existing.get("confirmed"):
                continue
            loc = local_candidates.get(low, {})
            g_llm = _normalize_gender(str(item.get("gender") or ""))
            if existing:
                if existing.get("gender", "unknown") == "unknown" and g_llm != "unknown":
                    existing["gender"] = g_llm
                    existing["confidence"] = str(item.get("confidence") or "medium")
                ar_cand = str(item.get("arabic_name") or "").strip()
                if ar_cand in ("-", "—", "?", "N/A", "n/a", "none"):
                    ar_cand = ""
                if not existing.get("arabic_name") and ar_cand:
                    existing["arabic_name"] = ar_cand
                continue
            ar_new = str(item.get("arabic_name") or "").strip()
            if ar_new in ("-", "—", "?", "N/A", "n/a", "none"):
                ar_new = ""
            chars[low] = {
                "name": nm,
                "aliases": [],
                "arabic_name": ar_new,
                "gender": g_llm,
                "role": str(item.get("role") or "unknown"),
                "source": "llm",
                "confidence": str(item.get("confidence") or "medium"),
                "match_mode": match_mode_for_name(nm),
                "mentions": int(loc.get("mentions", 1)),
                "confirmed": False,
                "samples": loc.get("samples", []),
            }

    # 5. Strong local explicit candidates (require >= 2 mentions to avoid noise!)
    for low, loc in local_candidates.items():
        if low in excluded_lows or low in dismissed or low in chars:
            continue
        if loc.get("explicit_hits", 0) >= 2:
            chars[low] = {
                "name": loc["name"],
                "aliases": [],
                "arabic_name": "",
                "gender": "unknown",
                "role": "unknown",
                "source": "heuristic",
                "confidence": "low",
                "match_mode": match_mode_for_name(loc["name"]),
                "mentions": int(loc.get("mentions", 0)),
                "confirmed": False,
                "samples": loc.get("samples", []),
            }

    chars = _dedupe_character_dict(chars)
    return chars, places

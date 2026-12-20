"""Smart entry categorization across Unreal, Unity, RPG Maker, Ren'Py, and generic games."""

from __future__ import annotations

import re
from typing import Any

CATEGORY_DEFS: list[dict[str, Any]] = [
    {"id": "dialogue", "label_ar": "المحادثات والقصة", "default_selected": True},
    {"id": "gameplay", "label_ar": "الأدوات والمهمات واللور", "default_selected": True},
    {"id": "menus", "label_ar": "القوائم والإعدادات", "default_selected": False},
    {"id": "controls", "label_ar": "أزرار التحكم والـ HUD", "default_selected": False},
    {"id": "online", "label_ar": "الشبكة والأونلاين والنظام", "default_selected": False},
]

_GUID_RE = re.compile(r"^[0-9A-F]{32}$", re.IGNORECASE)

# Explicit namespace/sheet checks (case-insensitive)
_ONLINE_NS_PREFIXES = ("eaonline", "lobby", "lobyb", "eula", "online", "gameinvite", "uhazeps4onlinesystem")
_MENUS_NS_PREFIXES = (
    "uhazegamesettings",
    "optionsmenu",
    "mainmenu",
    "pausemenu",
    "chapterselect",
    "minigameselect",
    "messagedialog",
    "settings",
    "graphics",
    "audiooptions",
    "ui",
    "menu",
)
_CONTROLS_NS_PREFIXES = ("longkeyboardkeys", "shortkeyboardkeys", "keyboard", "gamepad", "controller", "input")
_DIALOGUE_NS_PREFIXES = ("cs_", "vo_", "ls_", "ev_", "dlg_", "sub_", "dialog", "cutscene", "conversation")
_GAMEPLAY_SHEETS = {
    "tools",
    "quests",
    "journal",
    "lore",
    "inspect",
    "items",
    "skills",
    "weapons",
    "armors",
    "actors",
    "classes",
    "enemies",
    "minigames",
    "chessminigame",
}
_MENU_SHEETS = {"ui", "system", "options", "settings", "menus", "menu"}
_ONLINE_SHEETS = {"nuts_sage", "online", "eula", "network"}


def classify_entry(sheet_name: str, key: str, source: str, context: str = "") -> str:
    """Classify a localization entry into one of CATEGORY_DEFS ids."""
    sheet_low = (sheet_name or "").strip().lower()
    key_str = str(key or "").strip()
    ctx_low = (context or "").strip().lower()
    src = str(source or "").strip()

    # 1. Sheet-level overrides for well-known multi-sheet games (Silksong / RPG Maker / It Takes Two)
    if sheet_low in _ONLINE_SHEETS:
        return "online"
    if sheet_low in _MENU_SHEETS:
        return "menus"
    if sheet_low.startswith("map") and ctx_low in ("command_401", "command_405", "choice_102"):
        return "dialogue"
    if sheet_low in _GAMEPLAY_SHEETS:
        return "gameplay"

    # 2. Namespace::SubKey classification (Unreal Engine .locres / structured keys)
    if "::" in key_str:
        ns, _ = key_str.split("::", 1)
        ns_low = ns.strip().lower()

        if any(ns_low.startswith(p) for p in _ONLINE_NS_PREFIXES):
            return "online"
        if any(ns_low.startswith(p) for p in _CONTROLS_NS_PREFIXES):
            return "controls"
        if any(ns_low.startswith(p) for p in _MENUS_NS_PREFIXES):
            return "menus"
        if any(ns_low.startswith(p) for p in _DIALOGUE_NS_PREFIXES) or "_vo_" in ns_low or "_cs_" in ns_low:
            return "dialogue"
        if any(k in ns_low for k in ("minigame", "boss", "pickup", "quest", "lore", "item", "tool", "journal")):
            return "gameplay"
        # Remaining named gameplay namespaces (e.g. ClockworkBird, Melee, Spider, CourtyardTrain)
        word_count = len(src.split())
        if word_count <= 3 and not src.endswith((".", "!", "?", "…")):
            return "controls"
        return "gameplay"

    # 3. Empty-namespace 32-hex GUID keys (common in Unreal Engine HUD/controls/stray lines)
    if _GUID_RE.match(key_str):
        word_count = len(src.split())
        if word_count <= 4 and not src.endswith((".", "!", "?", "…")):
            return "controls"
        if any(t in src.lower() for t in ("ea friend", "ea account", "steam", "playstation", "xbox", "online lobby")):
            return "online"
        if word_count >= 5 or src.endswith(("!", "?", ".")):
            return "dialogue"
        return "controls"

    # 4. Named flat keys (e.g. HostSteamDescription, PressAnyButton_Playstation)
    k_low = key_str.lower()
    if any(t in k_low for t in ("steam", "online", "ea_", "eula", "ps4", "ps5", "xbox", "lobby", "friend")):
        return "online"
    if any(t in k_low for t in ("menu", "setting", "option", "graphics", "audio", "resolution", "fps", "volume")):
        return "menus"
    if any(t in k_low for t in ("pressanybutton", "keybind", "button", "gamepad", "keyboard", "controls")):
        return "controls"
    if any(t in k_low for t in ("inv_name", "tool", "item", "quest", "lore", "journal", "desc")):
        return "gameplay"

    # 5. Fallback for Silksong-style area sheets & Ren'Py dialogue
    if ctx_low in ("dialogue", "command_401", "command_405", "choice_102"):
        return "dialogue"
    if len(src.split()) >= 5 or src.startswith("-") or "—" in src:
        return "dialogue"
    return "menus"


def summarize_categories(sheets: dict[str, list[dict[str, Any]]]) -> list[dict[str, Any]]:
    """Return ordered category summary counts (total, translated, progress_pct) for a project's sheets."""
    counts: dict[str, list[int]] = {c["id"]: [0, 0] for c in CATEGORY_DEFS}
    for sheet_name, entries in sheets.items():
        for entry in entries:
            cat = classify_entry(
                sheet_name,
                str(entry.get("key", "")),
                str(entry.get("source", "")),
                str(entry.get("context", "")),
            )
            counts[cat][0] += 1
            if str(entry.get("translation", "")).strip():
                counts[cat][1] += 1

    out: list[dict[str, Any]] = []
    for c in CATEGORY_DEFS:
        cid = c["id"]
        total, tr = counts[cid]
        out.append(
            {
                "id": cid,
                "label_ar": c["label_ar"],
                "default_selected": c["default_selected"],
                "total": total,
                "translated": tr,
                "progress_pct": round((tr / total * 100.0), 1) if total else 0.0,
            }
        )
    return out


def filter_sheets_by_categories(
    sheets: dict[str, list[dict[str, Any]]],
    categories: list[str] | set[str] | None,
) -> dict[str, list[dict[str, Any]]]:
    """Return a copy of sheets containing only entries matching categories (empty/None = all)."""
    if not categories:
        return sheets
    wanted = set(categories)
    out: dict[str, list[dict[str, Any]]] = {}
    for sheet_name, entries in sheets.items():
        kept = [
            e
            for e in entries
            if classify_entry(
                sheet_name,
                str(e.get("key", "")),
                str(e.get("source", "")),
                str(e.get("context", "")),
            )
            in wanted
        ]
        if kept:
            out[sheet_name] = kept
    return out


def clear_categories_translations(
    sheets: dict[str, list[dict[str, Any]]],
    categories_to_clear: list[str] | set[str],
) -> int:
    """Clear entry['translation'] in place for all entries belonging to categories_to_clear."""
    wanted = set(categories_to_clear)
    if not wanted:
        return 0
    cleared = 0
    for sheet_name, entries in sheets.items():
        for entry in entries:
            if not str(entry.get("translation", "")).strip():
                continue
            cat = classify_entry(
                sheet_name,
                str(entry.get("key", "")),
                str(entry.get("source", "")),
                str(entry.get("context", "")),
            )
            if cat in wanted:
                entry["translation"] = ""
                cleared += 1
    return cleared

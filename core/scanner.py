"""Cross-drive PC game discovery and quick engine classification."""

from __future__ import annotations

import json
import os
import re
import string
import xml.etree.ElementTree as ET
from typing import Any

from adapters import detect_engine, scan_directory
from core.engine_registry import get_engine
from core.models import ScanResult
from profiles import find_unity_profile


def _safe_listdir(path: str) -> list[str]:
    try:
        return os.listdir(path)
    except OSError:
        return []


def _existing_drives() -> list[str]:
    return [f"{d}:\\" for d in string.ascii_uppercase if os.path.isdir(f"{d}:\\")]


def _read_steam_libraries() -> list[str]:
    libs: list[str] = []
    vdf_candidates = [
        r"C:\Program Files (x86)\Steam\steamapps\libraryfolders.vdf",
        r"C:\Program Files\Steam\steamapps\libraryfolders.vdf",
    ]
    for root in _existing_drives():
        vdf_candidates.append(os.path.join(root, "SteamLibrary", "steamapps", "libraryfolders.vdf"))
        vdf_candidates.append(os.path.join(root, "Steam", "steamapps", "libraryfolders.vdf"))

    seen: set[str] = set()
    for vdf in vdf_candidates:
        if not os.path.isfile(vdf):
            continue
        try:
            txt = open(vdf, "r", encoding="utf-8", errors="ignore").read()
            for m in re.findall(r'"path"\s+"([^"]+)"', txt):
                p = os.path.join(m.replace("\\\\", "\\"), "steamapps", "common")
                norm = os.path.normcase(os.path.abspath(p))
                if os.path.isdir(p) and norm not in seen:
                    seen.add(norm)
                    libs.append(p)
        except OSError:
            pass
        common = os.path.join(os.path.dirname(vdf), "common")
        norm_c = os.path.normcase(os.path.abspath(common))
        if os.path.isdir(common) and norm_c not in seen:
            seen.add(norm_c)
            libs.append(common)
    return libs


def _looks_like_game_dir(root: str) -> bool:
    entries = _safe_listdir(root)
    if not entries:
        return False
    low = {e.lower() for e in entries}
    if "microsoftgame.config" in low or "project.godot" in low or "renpy" in low or "engine" in low:
        return True
    if any(e.endswith((".exe", ".pck")) for e in low):
        return True
    if any(e.endswith("_data") and os.path.isdir(os.path.join(root, e)) for e in entries):
        return True
    if os.path.isfile(os.path.join(root, "data", "MapInfos.json")) or os.path.isfile(
        os.path.join(root, "www", "data", "MapInfos.json")
    ):
        return True
    return False


def read_xbox_metadata(game_dir: str) -> tuple[str, str]:
    """Return (display_name, version) from MicrosoftGame.Config if present."""
    mgc = os.path.join(game_dir, "MicrosoftGame.Config")
    if not os.path.isfile(mgc):
        return "", ""
    try:
        tree = ET.parse(mgc)
        ident = tree.getroot().find("Identity")
        if ident is not None:
            return ident.attrib.get("DefaultDisplayName", ""), ident.attrib.get("Version", "")
    except (OSError, ET.ParseError):
        pass
    return "", ""


def discover_installed_games() -> list[dict[str, Any]]:
    """Discover installed games across Steam, Xbox Game Pass, GOG, and Epic Games."""
    raw: list[tuple[str, str, str]] = []
    seen_dirs: set[str] = set()

    def add(name: str, store: str, path: str) -> None:
        if not os.path.isdir(path):
            return
        norm = os.path.normcase(os.path.abspath(path))
        if norm in seen_dirs:
            return
        if not _looks_like_game_dir(path):
            return
        seen_dirs.add(norm)
        raw.append((name, store, path))

    drives = _existing_drives()

    # 1. Xbox Game Pass / GDK
    for root in drives:
        xb = os.path.join(root, "XboxGames")
        for entry in _safe_listdir(xb):
            if entry.lower() == "gamesave":
                continue
            p = os.path.join(xb, entry)
            content = os.path.join(p, "Content")
            add(entry, "Xbox Game Pass", content if os.path.isdir(content) else p)

    # 2. Steam libraries
    for common in _read_steam_libraries():
        for entry in _safe_listdir(common):
            add(entry, "Steam", os.path.join(common, entry))

    # 3. GOG Games
    for root in drives:
        gog = os.path.join(root, "GOG Games")
        for entry in _safe_listdir(gog):
            add(entry, "GOG", os.path.join(gog, entry))

    # 3b. EA App / Origin Games
    for root in drives:
        for ea_dir in ("EAGames", "EA Games"):
            ea = os.path.join(root, ea_dir)
            for entry in _safe_listdir(ea):
                add(entry, "EA App", os.path.join(ea, entry))

    # 4. Epic Games manifests
    epic_dir = r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests"
    for fn in _safe_listdir(epic_dir):
        if not fn.endswith(".item"):
            continue
        try:
            item = json.load(open(os.path.join(epic_dir, fn), encoding="utf-8", errors="ignore"))
            if item.get("InstallLocation") and item.get("DisplayName"):
                add(item["DisplayName"], "Epic Games", item["InstallLocation"])
        except (OSError, ValueError):
            pass

    results: list[dict[str, Any]] = []
    for name, store, path in raw:
        xb_name, xb_ver = read_xbox_metadata(path)
        display_name = xb_name or name
        adapter, detail = detect_engine(path)
        engine_id = adapter.engine_id if adapter else "custom"
        profile_name = None
        if engine_id == "unity":
            prof = find_unity_profile(path)
            if prof:
                profile_name = prof.name
        info = get_engine(engine_id)
        results.append(
            {
                "name": display_name,
                "store": store,
                "path": path,
                "version": xb_ver,
                "engine_id": engine_id,
                "engine_detail": detail,
                "profile_name": profile_name,
                "ease_score": info.ease_score,
                "ease_label_ar": info.ease_label_ar,
                "ease_tier": info.ease_tier,
                "engine_name_ar": info.name_ar,
                "summary_ar": info.summary_ar,
                "supports_new_language": info.supports_new_language,
            }
        )

    results.sort(key=lambda g: (-g["ease_score"], g["name"].lower()))
    return results


def scan_game_folder(path: str, name: str = "", store: str = "Manual") -> ScanResult:
    abs_path = os.path.abspath(path)
    if not os.path.isdir(abs_path):
        raise FileNotFoundError(f"المجلد غير موجود: {abs_path}")

    # Auto-resolve Xbox Game Pass root directory to its Content\ subdirectory
    content_dir = os.path.join(abs_path, "Content")
    if os.path.isdir(content_dir):
        if os.path.isfile(os.path.join(content_dir, "MicrosoftGame.Config")):
            abs_path = content_dir
        else:
            root_adapter, _ = detect_engine(abs_path)
            content_adapter, _ = detect_engine(content_dir)
            if root_adapter is None and content_adapter is not None:
                abs_path = content_dir

    xb_name, xb_ver = read_xbox_metadata(abs_path)
    if xb_ver and store == "Manual":
        store = "Xbox Game Pass"
    if not name:
        name = xb_name or os.path.basename(abs_path.rstrip("\\/"))
        if name.lower() == "content":
            name = os.path.basename(os.path.dirname(abs_path.rstrip("\\/")))
    return scan_directory(abs_path, name=name, store=store, version=xb_ver)

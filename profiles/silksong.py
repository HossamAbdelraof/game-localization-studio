"""Reference Unity game profile for Hollow Knight: Silksong."""

from __future__ import annotations

import os
import re
import xml.etree.ElementTree as ET
from typing import Any

from core.arabic_shaper import process_arabic_text
from core.font_engine import generate_sdf_atlas, patch_unity_tmp_bundle
from core.models import CandidateFile, LanguageSlot
from core.unity_io import (
    BCryptAESCipher,
    SerializedFileV22,
    build_text_asset,
    parse_text_asset_safe,
)
from core.validator import extract_tags

SILKSONG_AES_KEY = b"UKu52ePUBwetZ9wNX88o54dnfKRu0T1l"

_LANG_LABELS = {
    "EN": "English",
    "RU": "Русский (Russian)",
    "FR": "Français (French)",
    "DE": "Deutsch (German)",
    "ES": "Español (Spanish)",
    "IT": "Italiano (Italian)",
    "PT": "Português (Portuguese)",
    "JA": "日本語 (Japanese)",
    "KO": "한국어 (Korean)",
    "ZH": "中文 (Chinese)",
}

_FONT_BUNDLE_HINTS = {
    "RU": "fonts_assets_russian.bundle",
    "KO": "fonts_assets_korean.bundle",
    "JA": "fonts_assets_japanese.bundle",
    "ZH": "fonts_assets_chinese.bundle",
    "EN": "fonts_assets_english.bundle",
}

_FONT_LANG_PREFIX = {
    "RU": "russian",
    "KO": "korean",
    "JA": "japanese",
    "ZH": "chinese",
}

_NARROW_SHEETS = {"Tools", "Shop", "UI", "Quests"}
_SHEET_NAME_RE = re.compile(r"^([A-Z]{2})_(.+)$")


def _find_data_dir(game_dir: str) -> str | None:
    try:
        entries = os.listdir(game_dir)
    except OSError:
        return None
    for entry in entries:
        full = os.path.join(game_dir, entry)
        if entry.endswith("_Data") and os.path.isdir(full):
            return entry
    return None


class SilksongProfile:
    id = "silksong"
    name = "Hollow Knight: Silksong (AES-256 XML)"

    def __init__(self) -> None:
        self._cipher = BCryptAESCipher(SILKSONG_AES_KEY)

    def matches(self, game_dir: str) -> bool:
        data_name = _find_data_dir(game_dir)
        if not data_name:
            return False
        managed = os.path.join(game_dir, data_name, "Managed")
        if os.path.isfile(os.path.join(managed, "TeamCherry.Localization.dll")):
            return True
        return data_name == "Hollow Knight Silksong_Data" and os.path.isfile(
            os.path.join(game_dir, data_name, "resources.assets")
        )

    def _resources_path(self, game_dir: str) -> tuple[str, str]:
        data_name = _find_data_dir(game_dir)
        if not data_name:
            raise FileNotFoundError("تعذر العثور على مجلد *_Data للعبة.")
        rel = f"{data_name}/resources.assets"
        return os.path.join(game_dir, data_name, "resources.assets"), rel

    def scan(self, game_dir: str) -> tuple[list[LanguageSlot], list[CandidateFile], list[str]]:
        ra_path, ra_rel = self._resources_path(game_dir)
        data_name = ra_rel.split("/")[0]
        candidates: list[CandidateFile] = []
        notes: list[str] = [
            "تم التعرف على ملف التعريف الخاص بلعبة Hollow Knight: Silksong (نصوص XML مشفّرة بـ AES-256-ECB داخل resources.assets).",
            "يمكن استبدال خانة لغة معزولة الخط مثل RU لحماية اللغة الإنجليزية 100% دون أي مودات.",
        ]

        if os.path.isfile(ra_path):
            candidates.append(
                CandidateFile(path=ra_rel, kind="text", format="Unity TextAsset (AES XML)", size_bytes=os.path.getsize(ra_path))
            )

        aa_dir = os.path.join(game_dir, data_name, "StreamingAssets", "aa", "StandaloneWindows64")
        present_bundles: set[str] = set()
        if os.path.isdir(aa_dir):
            for fn in sorted(os.listdir(aa_dir)):
                if fn.startswith("fonts") and fn.endswith(".bundle"):
                    present_bundles.add(fn.lower())
                    full = os.path.join(aa_dir, fn)
                    candidates.append(
                        CandidateFile(
                            path=f"{data_name}/StreamingAssets/aa/StandaloneWindows64/{fn}",
                            kind="font",
                            format="UnityFS Bundle",
                            size_bytes=os.path.getsize(full),
                        )
                    )

        lang_sheets: dict[str, list[str]] = {}
        entry_counts: dict[str, int] = {}
        if os.path.isfile(ra_path):
            with open(ra_path, "rb") as f:
                sf = SerializedFileV22(f.read())
            for obj in sf.objects:
                if obj.class_id != 49:
                    continue
                parsed = parse_text_asset_safe(obj.raw_data)
                if not parsed:
                    continue
                name, script = parsed
                m = _SHEET_NAME_RE.match(name)
                if not m:
                    continue
                lang, sheet = m.group(1), m.group(2)
                if lang not in _LANG_LABELS:
                    continue
                lang_sheets.setdefault(lang, []).append(sheet)
                # Count EN entries accurately once; skip decrypting every single language during scan for speed
                if lang == "EN":
                    try:
                        xml_text = self._cipher.decrypt_b64_text(script)
                        root = ET.fromstring(xml_text)
                        entry_counts["EN"] = entry_counts.get("EN", 0) + len(root.findall("entry"))
                    except Exception:
                        pass

        en_count = entry_counts.get("EN", 0)
        languages: list[LanguageSlot] = []
        order = ["EN", "RU"] + [c for c in sorted(lang_sheets) if c not in ("EN", "RU")]
        for code in order:
            if code not in lang_sheets:
                continue
            bundle_name = _FONT_BUNDLE_HINTS.get(code, "")
            isolated = bool(bundle_name and bundle_name.lower() in present_bundles and code != "EN")
            languages.append(
                LanguageSlot(
                    code=code,
                    label=_LANG_LABELS.get(code, code),
                    entry_count=en_count if code == "EN" else 0,
                    file_count=len(lang_sheets[code]),
                    has_isolated_font=isolated,
                    font_info=bundle_name if bundle_name.lower() in present_bundles else "خط مشترك",
                    recommended=(code == "RU" and isolated),
                    files=[ra_rel],
                )
            )
        return languages, candidates, notes

    def _font_bundle_rel(self, game_dir: str, target_lang: str) -> str | None:
        bundle_name = _FONT_BUNDLE_HINTS.get(target_lang.upper())
        if not bundle_name or target_lang.upper() == "EN":
            return None
        data_name = _find_data_dir(game_dir)
        if not data_name:
            return None
        rel = f"{data_name}/StreamingAssets/aa/StandaloneWindows64/{bundle_name}"
        full = os.path.join(game_dir, *rel.split("/"))
        return rel if os.path.isfile(full) else None

    def get_target_files(self, game_dir: str, target_lang: str = "RU", patch_font: bool = False) -> list[str]:
        _, ra_rel = self._resources_path(game_dir)
        files = [ra_rel]
        if patch_font:
            fb_rel = self._font_bundle_rel(game_dir, target_lang)
            if fb_rel:
                files.append(fb_rel)
        return files

    def extract(self, game_dir: str, source_lang: str = "EN") -> dict[str, list[dict[str, Any]]]:
        ra_path, _ = self._resources_path(game_dir)
        with open(ra_path, "rb") as f:
            sf = SerializedFileV22(f.read())
        prefix = f"{source_lang}_"
        sheets: dict[str, list[dict[str, Any]]] = {}

        for obj in sf.objects:
            if obj.class_id != 49:
                continue
            parsed = parse_text_asset_safe(obj.raw_data)
            if not parsed:
                continue
            name, script = parsed
            if not name.startswith(prefix):
                continue
            sheet_name = name[len(prefix) :]
            xml_text = self._cipher.decrypt_b64_text(script)
            root = ET.fromstring(xml_text)
            entries: list[dict[str, Any]] = []
            for el in root.findall("entry"):
                k = el.attrib.get("name", "")
                v = el.text if el.text is not None else ""
                entries.append(
                    {
                        "key": k,
                        "source": v,
                        "translation": "",
                        "tags": extract_tags(v),
                        "context": sheet_name,
                    }
                )
            sheets[sheet_name] = entries

        return dict(sorted(sheets.items()))

    def patch(
        self,
        game_dir: str,
        source_lang: str,
        target_lang: str,
        sheets: dict[str, list[dict[str, Any]]],
        options: dict[str, Any],
    ) -> dict[str, Any]:
        ra_path, ra_rel = self._resources_path(game_dir)
        enable_shaping = bool(options.get("enable_shaping", True))
        max_chars = int(options.get("max_chars", 38))
        align_right = bool(options.get("align_right", False))
        selected_sheets = set(options.get("sheets") or [])

        # Build fast lookup map sheet -> key -> translation
        tr_lookup: dict[str, dict[str, str]] = {}
        for sheet_name, entries in sheets.items():
            if selected_sheets and sheet_name not in selected_sheets:
                continue
            tr_lookup[sheet_name] = {
                e["key"]: str(e.get("translation", ""))
                for e in entries
                if str(e.get("translation", "")).strip()
            }

        with open(ra_path, "rb") as f:
            sf = SerializedFileV22(f.read())
        src_prefix = f"{source_lang}_"
        tgt_prefix = f"{target_lang}_"

        src_xml_by_sheet: dict[str, str] = {}
        tgt_pid_by_sheet: dict[str, tuple[int, str]] = {}

        for obj in sf.objects:
            if obj.class_id != 49:
                continue
            parsed = parse_text_asset_safe(obj.raw_data)
            if not parsed:
                continue
            name, script = parsed
            if name.startswith(src_prefix):
                src_xml_by_sheet[name[len(src_prefix) :]] = script
            elif name.startswith(tgt_prefix):
                tgt_pid_by_sheet[name[len(tgt_prefix) :]] = (obj.path_id, name)

        replacements: dict[int, bytes] = {}
        patched_sheets = 0
        patched_entries = 0
        fallback_entries = 0

        for sheet_name, enc_src in src_xml_by_sheet.items():
            if sheet_name not in tgt_pid_by_sheet:
                continue
            if selected_sheets and sheet_name not in selected_sheets:
                continue
            pid, tgt_name = tgt_pid_by_sheet[sheet_name]
            xml_text = self._cipher.decrypt_b64_text(enc_src)
            root = ET.fromstring(xml_text)
            sheet_tr = tr_lookup.get(sheet_name, {})

            sheet_max = min(max_chars, 24) if sheet_name in _NARROW_SHEETS else max_chars
            sheet_align = align_right or (sheet_name in ("Tools", "Shop"))

            for el in root.findall("entry"):
                key = el.attrib.get("name", "")
                src_val = el.text if el.text is not None else ""
                if key in sheet_tr:
                    raw_tr = sheet_tr[key]
                    el.text = process_arabic_text(
                        raw_tr,
                        max_chars=sheet_max,
                        align_right=sheet_align,
                        line_break="<br>",
                        enable_shaping=enable_shaping,
                    )
                    patched_entries += 1
                else:
                    el.text = src_val
                    fallback_entries += 1

            new_xml = ET.tostring(root, encoding="unicode")
            new_b64 = self._cipher.encrypt_b64_text(new_xml)
            replacements[pid] = build_text_asset(tgt_name, new_b64)
            patched_sheets += 1

        rebuilt = sf.rebuild(replacements)
        with open(ra_path, "wb") as f:
            f.write(rebuilt)

        modified_files = [ra_rel]
        font_patched = False

        if options.get("patch_font") and options.get("font_path"):
            fb_rel = self._font_bundle_rel(game_dir, target_lang)
            lang_prefix = _FONT_LANG_PREFIX.get(target_lang.upper())
            if fb_rel and lang_prefix:
                font_path = str(options["font_path"])
                render_size = int(options.get("font_render_size", 90))
                bold_dilate = float(options.get("font_bold_dilate", 1.4))
                body_atlas, body_glyphs, _ = generate_sdf_atlas(
                    font_path=font_path, render_size=render_size, bold_dilate_4x=bold_dilate
                )
                title_atlas, title_glyphs, _ = generate_sdf_atlas(
                    font_path=font_path, render_size=render_size, bold_dilate_4x=bold_dilate + 1.0
                )
                fb_full = os.path.join(game_dir, *fb_rel.split("/"))
                with open(fb_full, "rb") as f:
                    fb_bytes = f.read()
                patched_bundle = patch_unity_tmp_bundle(
                    fb_bytes, body_atlas, body_glyphs, title_atlas, title_glyphs, lang_prefix=lang_prefix
                )
                with open(fb_full, "wb") as f:
                    f.write(patched_bundle)
                modified_files.append(fb_rel)
                font_patched = True
                note_ar = f"تم حقن الخط العربي ({os.path.basename(font_path)}) بنجاح داخل {os.path.basename(fb_rel)}."
            else:
                note_ar = f"لا توجد حزمة خط معزولة للغة {target_lang}؛ تم حقن النصوص فقط."
        else:
            note_ar = "ملاحظة: فعّل خيار «تضمين حقن الخط العربي» لتظهر الحروف العربية متصلة داخل Silksong."

        return {
            "modified_files": modified_files,
            "patched_sheets": patched_sheets,
            "patched_entries": patched_entries,
            "fallback_entries": fallback_entries,
            "font_patched": font_patched,
            "note_ar": note_ar,
        }

"""Unity adapter supporting registered game profiles and generic unencrypted assets."""

from __future__ import annotations

import os
import re
from typing import Any

from core.arabic_shaper import process_arabic_text
from core.models import CandidateFile, LanguageSlot, ScanResult
from core.unity_io import SerializedFileV22, build_text_asset, parse_text_asset_safe
from core.validator import extract_tags
from profiles import find_unity_profile

from .base import BaseEngineAdapter
from .loose_text_adapter import LooseTextAdapter, _flatten_json

import json
import xml.etree.ElementTree as ET


def _find_data_dir(game_dir: str) -> str | None:
    try:
        for entry in os.listdir(game_dir):
            if entry.endswith("_Data") and os.path.isdir(os.path.join(game_dir, entry)):
                return entry
    except OSError:
        pass
    return None


def _read_unity_version(data_dir_abs: str) -> str:
    ggm = os.path.join(data_dir_abs, "globalgamemanagers")
    if not os.path.isfile(ggm):
        return ""
    try:
        with open(ggm, "rb") as f:
            head = f.read(256)
        m = re.search(rb"(?:20\d\d|6000)\.\d+\.\d+[a-z0-9]+", head)
        if m:
            return m.group(0).decode("ascii", "ignore")
    except OSError:
        pass
    return ""


class UnityAdapter(BaseEngineAdapter):
    engine_id = "unity"

    def detect(self, game_dir: str) -> tuple[bool, str]:
        try:
            entries = os.listdir(game_dir)
        except OSError:
            return False, ""
        data_name = _find_data_dir(game_dir)
        if "UnityPlayer.dll" not in entries and not data_name:
            return False, ""

        backend = "IL2CPP" if "GameAssembly.dll" in entries else ("Mono" if data_name and os.path.isdir(os.path.join(game_dir, data_name, "Managed")) else "")
        ver = _read_unity_version(os.path.join(game_dir, data_name)) if data_name else ""
        parts = ["Unity"]
        if backend:
            parts.append(f"({backend})")
        if ver:
            parts.append(ver)
        return True, " ".join(parts)

    def scan(self, game_dir: str, name: str, store: str, version: str) -> ScanResult:
        _, detail = self.detect(game_dir)
        profile = find_unity_profile(game_dir)
        if profile is not None:
            languages, candidates, notes = profile.scan(game_dir)
            return ScanResult(
                game_name=name,
                game_path=game_dir,
                store=store,
                version=version,
                engine_id=self.engine_id,
                engine_detail=detail,
                profile_id=profile.id,
                profile_name=profile.name,
                can_add_new_language=False,
                new_language_note_ar="قائمة اللغات ثابتة في كود اللعبة؛ يُنصح باستبدال خانة لغة معزولة الخط مثل RU.",
                languages=languages,
                candidates=candidates[:60],
                notes_ar=notes,
            )

        # Generic Unity scan
        data_name = _find_data_dir(game_dir)
        candidates: list[CandidateFile] = []
        notes: list[str] = []
        languages: list[LanguageSlot] = []

        if data_name:
            dd = os.path.join(game_dir, data_name)
            ra_path = os.path.join(dd, "resources.assets")
            ra_rel = f"{data_name}/resources.assets"
            if os.path.isfile(ra_path):
                candidates.append(
                    CandidateFile(path=ra_rel, kind="text", format="Unity Assets", size_bytes=os.path.getsize(ra_path))
                )
                try:
                    with open(ra_path, "rb") as f:
                        sf = SerializedFileV22(f.read())
                    text_assets: list[str] = []
                    for obj in sf.objects:
                        if obj.class_id != 49:
                            continue
                        parsed = parse_text_asset_safe(obj.raw_data)
                        if not parsed:
                            continue
                        tname, tscript = parsed
                        stripped = tscript.lstrip()
                        if any(k in tname.lower() for k in ("lang", "loc", "text", "string", "dialog", "i2")) or stripped.startswith(("{", "<")):
                            text_assets.append(tname)
                    if text_assets:
                        languages.append(
                            LanguageSlot(
                                code="assets",
                                label=f"TextAssets ({len(text_assets)})",
                                file_count=len(text_assets),
                                recommended=True,
                                files=[ra_rel],
                            )
                        )
                        notes.append(f"تم رصد {len(text_assets)} ملف TextAsset داخل resources.assets.")
                except Exception:
                    notes.append("ملف resources.assets بإصدار مختلف أو مضغوط؛ قد يحتاج ملف تعريف (Profile) خاص.")

            # Check StreamingAssets for loose fonts/bundles/text
            sa = os.path.join(dd, "StreamingAssets")
            if os.path.isdir(sa):
                loose = LooseTextAdapter()
                loose_scan = loose.scan(sa, name, store, version)
                for c in loose_scan.candidates:
                    candidates.append(
                        CandidateFile(
                            path=f"{data_name}/StreamingAssets/{c.path}",
                            kind=c.kind,
                            format=c.format,
                            size_bytes=c.size_bytes,
                        )
                    )
                for dp, _, fns in os.walk(sa):
                    for fn in sorted(fns):
                        low = fn.lower()
                        if ("font" in low and low.endswith(".bundle")) or low == "catalog.bin":
                            full = os.path.join(dp, fn)
                            rel = os.path.relpath(full, game_dir).replace("\\", "/")
                            candidates.append(
                                CandidateFile(
                                    path=rel,
                                    kind="font" if "font" in low else "metadata",
                                    format="UnityFS" if low.endswith(".bundle") else "Catalog",
                                    size_bytes=os.path.getsize(full),
                                )
                            )
                        if len(candidates) >= 60:
                            break

        if not notes:
            notes.append("تم اكتشاف لعبة Unity. إذا كانت النصوص مشفّرة أو داخل Addressables، أضف ملف تعريف خاصاً داخل profiles/.")
        notes.append("تذكّر تفعيل التشكيل العربي والعكس البصري مع TextMeshPro القياسي.")

        return ScanResult(
            game_name=name,
            game_path=game_dir,
            store=store,
            version=version,
            engine_id=self.engine_id,
            engine_detail=detail,
            can_add_new_language=False,
            new_language_note_ar="غالباً تحتاج ألعاب Unity إلى استبدال خانة لغة موجودة بدلاً من إضافة لغة جديدة.",
            languages=languages,
            candidates=candidates[:60],
            notes_ar=notes,
        )

    def extract(
        self, game_dir: str, source_lang: str, scan_result: ScanResult
    ) -> dict[str, list[dict[str, Any]]]:
        profile = find_unity_profile(game_dir)
        if profile is not None:
            return profile.extract(game_dir, source_lang)

        data_name = _find_data_dir(game_dir)
        if not data_name:
            raise ValueError("تعذر العثور على مجلد *_Data للعبة.")
        ra_path = os.path.join(game_dir, data_name, "resources.assets")
        if not os.path.isfile(ra_path):
            raise ValueError("تعذر العثور على resources.assets.")

        with open(ra_path, "rb") as f:
            sf = SerializedFileV22(f.read())
        sheets: dict[str, list[dict[str, Any]]] = {}
        for obj in sf.objects:
            if obj.class_id != 49:
                continue
            parsed = parse_text_asset_safe(obj.raw_data)
            if not parsed:
                continue
            tname, tscript = parsed
            stripped = tscript.lstrip()
            entries: list[dict[str, Any]] = []
            try:
                if stripped.startswith("{"):
                    flat = _flatten_json(json.loads(stripped))
                    entries = [
                        {"key": k, "source": v, "translation": "", "tags": extract_tags(v), "context": tname}
                        for k, v in flat.items()
                    ]
                elif stripped.startswith("<"):
                    root = ET.fromstring(stripped)
                    for el in root.iter():
                        if len(el) == 0 and el.text:
                            k = el.attrib.get("name") or el.attrib.get("id") or el.tag
                            entries.append(
                                {"key": k, "source": el.text, "translation": "", "tags": extract_tags(el.text), "context": tname}
                            )
            except Exception:
                continue
            if entries:
                sheets[tname] = entries
        return dict(sorted(sheets.items()))

    def get_target_files(
        self,
        game_dir: str,
        target_lang: str,
        create_new_lang: bool,
        new_lang_code: str,
        scan_result: ScanResult,
        patch_font: bool = False,
        font_path: str = "",
    ) -> list[str]:
        profile = find_unity_profile(game_dir)
        if profile is not None:
            return profile.get_target_files(game_dir, target_lang=target_lang, patch_font=patch_font)
        data_name = _find_data_dir(game_dir)
        return [f"{data_name}/resources.assets"] if data_name else []

    def patch(
        self,
        game_dir: str,
        source_lang: str,
        target_lang: str,
        create_new_lang: bool,
        new_lang_code: str,
        sheets: dict[str, list[dict[str, Any]]],
        options: dict[str, Any],
        scan_result: ScanResult,
    ) -> dict[str, Any]:
        profile = find_unity_profile(game_dir)
        if profile is not None:
            return profile.patch(game_dir, source_lang, target_lang, sheets, options)

        data_name = _find_data_dir(game_dir)
        if not data_name:
            raise ValueError("تعذر العثور على مجلد *_Data للعبة.")
        ra_rel = f"{data_name}/resources.assets"
        ra_path = os.path.join(game_dir, data_name, "resources.assets")

        enable_shaping = bool(options.get("enable_shaping", True))
        max_chars = int(options.get("max_chars", 38))
        align_right = bool(options.get("align_right", False))
        selected_sheets = set(options.get("sheets") or [])

        with open(ra_path, "rb") as f:
            sf = SerializedFileV22(f.read())
        replacements: dict[int, bytes] = {}
        patched_entries = 0

        for obj in sf.objects:
            if obj.class_id != 49:
                continue
            parsed = parse_text_asset_safe(obj.raw_data)
            if not parsed:
                continue
            tname, tscript = parsed
            if tname not in sheets or (selected_sheets and tname not in selected_sheets):
                continue
            updates = {
                e["key"]: process_arabic_text(
                    str(e["translation"]),
                    max_chars=max_chars,
                    align_right=align_right,
                    line_break="<br>",
                    enable_shaping=enable_shaping,
                )
                for e in sheets[tname]
                if str(e.get("translation", "")).strip()
            }
            if not updates:
                continue
            stripped = tscript.lstrip()
            if stripped.startswith("{"):
                from .loose_text_adapter import _apply_flat_json

                new_obj = _apply_flat_json(json.loads(stripped), updates)
                replacements[obj.path_id] = build_text_asset(tname, json.dumps(new_obj, ensure_ascii=False, indent=2))
                patched_entries += len(updates)
            elif stripped.startswith("<"):
                root = ET.fromstring(stripped)
                for el in root.iter():
                    if len(el) == 0 and el.text:
                        k = el.attrib.get("name") or el.attrib.get("id") or el.tag
                        if k in updates:
                            el.text = updates[k]
                            patched_entries += 1
                replacements[obj.path_id] = build_text_asset(tname, ET.tostring(root, encoding="unicode"))

        if replacements:
            with open(ra_path, "wb") as f:
                f.write(sf.rebuild(replacements))

        return {
            "modified_files": [ra_rel] if replacements else [],
            "patched_sheets": len(replacements),
            "patched_entries": patched_entries,
            "fallback_entries": 0,
        }

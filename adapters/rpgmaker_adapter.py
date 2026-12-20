"""RPG Maker MV/MZ JSON localization adapter."""

from __future__ import annotations

import json
import os
import re
import shutil
from typing import Any

from core.arabic_shaper import process_arabic_text
from core.models import CandidateFile, LanguageSlot, ScanResult
from core.validator import extract_tags

from .base import BaseEngineAdapter

_DB_FILES = ("System.json", "Actors.json", "Classes.json", "Items.json", "Skills.json", "Weapons.json", "Armors.json", "Enemies.json")


def _find_data_subdir(game_dir: str) -> str | None:
    if os.path.isfile(os.path.join(game_dir, "data", "MapInfos.json")):
        return "data"
    if os.path.isfile(os.path.join(game_dir, "www", "data", "MapInfos.json")):
        return "www/data"
    return None


def _extract_event_commands(ev_list: list[dict[str, Any]], prefix: str) -> list[dict[str, Any]]:
    entries: list[dict[str, Any]] = []
    for idx, cmd in enumerate(ev_list):
        code = cmd.get("code")
        params = cmd.get("parameters") or []
        if code in (401, 405) and params and isinstance(params[0], str) and params[0].strip():
            entries.append(
                {
                    "key": f"{prefix}.cmd_{idx}",
                    "source": params[0],
                    "translation": "",
                    "tags": extract_tags(params[0]),
                    "context": f"command_{code}",
                }
            )
        elif code == 102 and params and isinstance(params[0], list):
            for c_idx, choice in enumerate(params[0]):
                if isinstance(choice, str) and choice.strip():
                    entries.append(
                        {
                            "key": f"{prefix}.cmd_{idx}.choice_{c_idx}",
                            "source": choice,
                            "translation": "",
                            "tags": extract_tags(choice),
                            "context": "choice_102",
                        }
                    )
    return entries


def _patch_event_commands(ev_list: list[dict[str, Any]], prefix: str, updates: dict[str, str]) -> int:
    count = 0
    for idx, cmd in enumerate(ev_list):
        code = cmd.get("code")
        params = cmd.get("parameters") or []
        if code in (401, 405) and params and isinstance(params[0], str):
            key = f"{prefix}.cmd_{idx}"
            if key in updates:
                params[0] = updates[key]
                count += 1
        elif code == 102 and params and isinstance(params[0], list):
            for c_idx in range(len(params[0])):
                key = f"{prefix}.cmd_{idx}.choice_{c_idx}"
                if key in updates:
                    params[0][c_idx] = updates[key]
                    count += 1
    return count


class RPGMakerAdapter(BaseEngineAdapter):
    engine_id = "rpgmaker"

    def detect(self, game_dir: str) -> tuple[bool, str]:
        sub = _find_data_subdir(game_dir)
        if not sub:
            return False, ""
        kind = "RPG Maker MV" if sub.startswith("www") else "RPG Maker MZ/MV"
        return True, kind

    def scan(self, game_dir: str, name: str, store: str, version: str) -> ScanResult:
        sub = _find_data_subdir(game_dir) or "data"
        data_abs = os.path.join(game_dir, *sub.split("/"))
        files: list[str] = []
        candidates: list[CandidateFile] = []

        for fn in sorted(os.listdir(data_abs)):
            if not fn.endswith(".json"):
                continue
            if fn in _DB_FILES or fn == "CommonEvents.json" or (fn.startswith("Map") and fn != "MapInfos.json"):
                rel = f"{sub}/{fn}"
                files.append(rel)
                candidates.append(
                    CandidateFile(path=rel, kind="text", format="JSON", size_bytes=os.path.getsize(os.path.join(data_abs, fn)))
                )

        languages = [
            LanguageSlot(
                code="default",
                label="ملفات بيانات اللعبة (JSON)",
                entry_count=0,
                file_count=len(files),
                has_isolated_font=False,
                font_info="www/fonts أو fonts",
                recommended=True,
                files=files,
            )
        ]
        notes = [
            f"تم اكتشاف {len(files)} ملف JSON داخل {sub}/.",
            "يُفضّل تفعيل التشكيل العربي والعكس البصري ما لم تكن اللعبة تحتوي إضافة BiDi.",
        ]
        kind = "RPG Maker MV" if sub.startswith("www") else "RPG Maker MZ/MV"
        return ScanResult(
            game_name=name,
            game_path=game_dir,
            store=store,
            version=version,
            engine_id=self.engine_id,
            engine_detail=kind,
            can_add_new_language=False,
            new_language_note_ar="RPG Maker لا يدعم خانات لغة متعددة افتراضياً؛ يتم التعديل على ملفات data/ بعد النسخ الاحتياطي.",
            languages=languages,
            candidates=candidates[:60],
            notes_ar=notes,
        )

    def extract(
        self, game_dir: str, source_lang: str, scan_result: ScanResult
    ) -> dict[str, list[dict[str, Any]]]:
        files = scan_result.languages[0].files if scan_result.languages else []
        sheets: dict[str, list[dict[str, Any]]] = {}

        for rel in files:
            full = os.path.join(game_dir, *rel.split("/"))
            if not os.path.isfile(full):
                continue
            fn = os.path.basename(rel)
            sheet_name = os.path.splitext(fn)[0]
            with open(full, "r", encoding="utf-8-sig") as f:
                data = json.load(f)
            entries: list[dict[str, Any]] = []

            if fn == "System.json" and isinstance(data, dict):
                if data.get("gameTitle"):
                    entries.append(
                        {"key": "gameTitle", "source": data["gameTitle"], "translation": "", "tags": [], "context": "title"}
                    )
                terms = data.get("terms") or {}
                for section in ("basic", "commands", "params"):
                    arr = terms.get(section) or []
                    for i, v in enumerate(arr):
                        if isinstance(v, str) and v.strip():
                            entries.append(
                                {"key": f"terms.{section}.{i}", "source": v, "translation": "", "tags": extract_tags(v), "context": section}
                            )
                msgs = terms.get("messages") or {}
                for k, v in msgs.items():
                    if isinstance(v, str) and v.strip():
                        entries.append(
                            {"key": f"terms.messages.{k}", "source": v, "translation": "", "tags": extract_tags(v), "context": "messages"}
                        )
            elif fn in _DB_FILES and isinstance(data, list):
                for item in data:
                    if not isinstance(item, dict):
                        continue
                    item_id = item.get("id")
                    for field in ("name", "nickname", "profile", "description", "message1", "message2", "message3", "message4"):
                        val = item.get(field)
                        if isinstance(val, str) and val.strip():
                            entries.append(
                                {"key": f"id_{item_id}.{field}", "source": val, "translation": "", "tags": extract_tags(val), "context": field}
                            )
            elif fn == "CommonEvents.json" and isinstance(data, list):
                for item in data:
                    if not isinstance(item, dict):
                        continue
                    ev_id = item.get("id")
                    entries.extend(_extract_event_commands(item.get("list") or [], f"ce_{ev_id}"))
            elif fn.startswith("Map") and isinstance(data, dict):
                if isinstance(data.get("displayName"), str) and data["displayName"].strip():
                    entries.append(
                        {"key": "displayName", "source": data["displayName"], "translation": "", "tags": [], "context": "map_name"}
                    )
                for ev in data.get("events") or []:
                    if not isinstance(ev, dict):
                        continue
                    ev_id = ev.get("id")
                    for p_idx, page in enumerate(ev.get("pages") or []):
                        if isinstance(page, dict):
                            entries.extend(_extract_event_commands(page.get("list") or [], f"ev_{ev_id}.p_{p_idx}"))

            if entries:
                sheets[sheet_name] = entries
        return dict(sorted(sheets.items()))

    def _fonts_subdir(self, game_dir: str) -> str:
        if os.path.isdir(os.path.join(game_dir, "www")):
            return "www/fonts"
        return "fonts"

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
        files = list(scan_result.languages[0].files) if scan_result.languages else []
        if patch_font and font_path:
            fdir = self._fonts_subdir(game_dir)
            files.append(f"{fdir}/arabic_studio.ttf")
            files.append(f"{fdir}/gamefont.css")
        return files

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
        enable_shaping = bool(options.get("enable_shaping", True))
        max_chars = int(options.get("max_chars", 38))
        align_right = bool(options.get("align_right", False))
        selected_sheets = set(options.get("sheets") or [])

        files = scan_result.languages[0].files if scan_result.languages else []
        modified: list[str] = []
        total_patched = 0

        for rel in files:
            fn = os.path.basename(rel)
            sheet_name = os.path.splitext(fn)[0]
            if selected_sheets and sheet_name not in selected_sheets:
                continue
            entries = sheets.get(sheet_name, [])
            updates = {
                e["key"]: process_arabic_text(
                    str(e["translation"]),
                    max_chars=max_chars,
                    align_right=align_right,
                    line_break="\n",
                    enable_shaping=enable_shaping,
                )
                for e in entries
                if str(e.get("translation", "")).strip()
            }
            if not updates:
                continue

            full = os.path.join(game_dir, *rel.split("/"))
            with open(full, "r", encoding="utf-8-sig") as f:
                data = json.load(f)
            patched_here = 0

            if fn == "System.json" and isinstance(data, dict):
                if "gameTitle" in updates:
                    data["gameTitle"] = updates["gameTitle"]
                    patched_here += 1
                terms = data.get("terms") or {}
                for section in ("basic", "commands", "params"):
                    arr = terms.get(section) or []
                    for i in range(len(arr)):
                        k = f"terms.{section}.{i}"
                        if k in updates:
                            arr[i] = updates[k]
                            patched_here += 1
                msgs = terms.get("messages") or {}
                for mk in list(msgs.keys()):
                    k = f"terms.messages.{mk}"
                    if k in updates:
                        msgs[mk] = updates[k]
                        patched_here += 1
            elif fn in _DB_FILES and isinstance(data, list):
                for item in data:
                    if not isinstance(item, dict):
                        continue
                    item_id = item.get("id")
                    for field in ("name", "nickname", "profile", "description", "message1", "message2", "message3", "message4"):
                        k = f"id_{item_id}.{field}"
                        if k in updates:
                            item[field] = updates[k]
                            patched_here += 1
            elif fn == "CommonEvents.json" and isinstance(data, list):
                for item in data:
                    if isinstance(item, dict):
                        patched_here += _patch_event_commands(item.get("list") or [], f"ce_{item.get('id')}", updates)
            elif fn.startswith("Map") and isinstance(data, dict):
                if "displayName" in updates:
                    data["displayName"] = updates["displayName"]
                    patched_here += 1
                for ev in data.get("events") or []:
                    if not isinstance(ev, dict):
                        continue
                    ev_id = ev.get("id")
                    for p_idx, page in enumerate(ev.get("pages") or []):
                        if isinstance(page, dict):
                            patched_here += _patch_event_commands(page.get("list") or [], f"ev_{ev_id}.p_{p_idx}", updates)

            if patched_here > 0:
                with open(full, "w", encoding="utf-8") as f:
                    json.dump(data, f, ensure_ascii=False, indent=2)
                modified.append(rel)
                total_patched += patched_here

        font_patched = False
        note_ar = ""
        if options.get("patch_font") and options.get("font_path"):
            font_path = str(options["font_path"])
            fdir = self._fonts_subdir(game_dir)
            font_rel = f"{fdir}/arabic_studio.ttf"
            font_dst = os.path.join(game_dir, *font_rel.split("/"))
            os.makedirs(os.path.dirname(font_dst), exist_ok=True)
            shutil.copy2(font_path, font_dst)

            css_rel = f"{fdir}/gamefont.css"
            css_dst = os.path.join(game_dir, *css_rel.split("/"))
            if os.path.isfile(css_dst):
                with open(css_dst, "r", encoding="utf-8-sig", errors="replace") as f:
                    css_text = f.read()
                if re.search(r"url\s*\([^)]*\)", css_text):
                    css_out = re.sub(r"url\s*\([^)]*\)", 'url("arabic_studio.ttf")', css_text, count=1)
                else:
                    css_out = css_text + '\n@font-face {\n    font-family: GameFont;\n    src: url("arabic_studio.ttf");\n}\n'
            else:
                css_out = '@font-face {\n    font-family: GameFont;\n    src: url("arabic_studio.ttf");\n}\n'
            with open(css_dst, "w", encoding="utf-8") as f:
                f.write(css_out)

            modified.extend([font_rel, css_rel])
            font_patched = True
            note_ar = f"تم نسخ الخط {os.path.basename(font_path)} وتحديث {css_rel}."

        return {
            "modified_files": modified,
            "patched_sheets": len(modified),
            "patched_entries": total_patched,
            "fallback_entries": 0,
            "font_patched": font_patched,
            "note_ar": note_ar,
        }

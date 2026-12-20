"""Generic adapter for games with loose JSON/CSV/XML/PO/INI/LANG localization files."""

from __future__ import annotations

import configparser
import csv
import io
import json
import os
import re
import shutil
import xml.etree.ElementTree as ET
from typing import Any

from core.arabic_shaper import process_arabic_text
from core.exchange import _parse_po_bytes, _po_escape
from core.models import CandidateFile, LanguageSlot, ScanResult
from core.validator import extract_tags

from .base import BaseEngineAdapter

_LOC_EXTS = (".json", ".csv", ".xml", ".po", ".ini", ".lang")
_LOC_DIR_HINTS = {"lang", "langs", "language", "languages", "loc", "locale", "locales", "localization", "localisation", "i18n", "text", "texts", "strings", "translations"}
_IGNORE_DIRS = {".git", "node_modules", "__pycache__", "backup", "cache", "logs", "saved", "shaders", "audio", "music", "sounds", "video", "videos", "textures", "models"}
_LANG_CODE_RE = re.compile(r"^(en|ar|ru|fr|de|es|it|pt|ja|ko|zh|tr|pl|nl|uk|sv|da|fi|no|cs|hu|ro|el|he|fa|english|arabic|russian|french|german|spanish|italian|portuguese|japanese|korean|chinese)(?:[-_][A-Za-z0-9]{2,4})?$", re.IGNORECASE)


def _infer_lang_from_rel(rel_path: str) -> str | None:
    parts = rel_path.replace("\\", "/").split("/")
    stem = os.path.splitext(parts[-1])[0]
    if _LANG_CODE_RE.match(stem):
        return stem
    for part in reversed(parts[:-1]):
        if _LANG_CODE_RE.match(part):
            return part
    m = re.search(r"(?:^|[_.-])(en_US|en_GB|en|ar|ru|fr|de|es|it|pt_BR|pt|ja|ko|zh_CN|zh_TW|zh)$", stem, re.IGNORECASE)
    if m:
        return m.group(1)
    return None


def _flatten_json(obj: Any, prefix: str = "") -> dict[str, str]:
    out: dict[str, str] = {}
    if isinstance(obj, dict):
        for k, v in obj.items():
            key = f"{prefix}.{k}" if prefix else str(k)
            if isinstance(v, str):
                out[key] = v
            elif isinstance(v, (dict, list)):
                out.update(_flatten_json(v, key))
    elif isinstance(obj, list):
        for idx, item in enumerate(obj):
            key = f"{prefix}[{idx}]"
            if isinstance(item, str):
                out[key] = item
            elif isinstance(item, (dict, list)):
                out.update(_flatten_json(item, key))
    return out


def _apply_flat_json(obj: Any, updates: dict[str, str], prefix: str = "") -> Any:
    if isinstance(obj, dict):
        res = {}
        for k, v in obj.items():
            key = f"{prefix}.{k}" if prefix else str(k)
            if isinstance(v, str):
                res[k] = updates.get(key, v)
            elif isinstance(v, (dict, list)):
                res[k] = _apply_flat_json(v, updates, key)
            else:
                res[k] = v
        return res
    if isinstance(obj, list):
        res_l = []
        for idx, item in enumerate(obj):
            key = f"{prefix}[{idx}]"
            if isinstance(item, str):
                res_l.append(updates.get(key, item))
            elif isinstance(item, (dict, list)):
                res_l.append(_apply_flat_json(item, updates, key))
            else:
                res_l.append(item)
        return res_l
    return obj


def _parse_lang_file(path: str) -> dict[str, str]:
    out: dict[str, str] = {}
    with open(path, "r", encoding="utf-8-sig", errors="replace") as f:
        for line in f:
            stripped = line.strip()
            if not stripped or stripped.startswith(("#", "//", ";")):
                continue
            if "=" not in line:
                continue
            k, v = line.split("=", 1)
            out[k.strip()] = v.rstrip("\r\n")
    return out


def _write_lang_file(src_path: str, dst_path: str, updates: dict[str, str]) -> None:
    os.makedirs(os.path.dirname(dst_path), exist_ok=True)
    out_lines: list[str] = []
    with open(src_path, "r", encoding="utf-8-sig", errors="replace") as f:
        for line in f:
            stripped = line.strip()
            if not stripped or stripped.startswith(("#", "//", ";")) or "=" not in line:
                out_lines.append(line.rstrip("\r\n"))
                continue
            k, v = line.split("=", 1)
            key = k.strip()
            val = updates.get(key, v.rstrip("\r\n"))
            out_lines.append(f"{key}={val}")
    with open(dst_path, "w", encoding="utf-8") as f:
        f.write("\n".join(out_lines) + "\n")


def _parse_xml_file(path: str) -> dict[str, str]:
    out: dict[str, str] = {}
    tree = ET.parse(path)
    root = tree.getroot()
    for el in root.iter():
        if len(el) == 0 and el.text is not None:
            key = el.attrib.get("name") or el.attrib.get("id") or el.attrib.get("key") or el.tag
            if key in out:
                continue
            out[key] = el.text
    return out


def _write_xml_file(src_path: str, dst_path: str, updates: dict[str, str]) -> None:
    os.makedirs(os.path.dirname(dst_path), exist_ok=True)
    tree = ET.parse(src_path)
    root = tree.getroot()
    for el in root.iter():
        if len(el) == 0 and el.text is not None:
            key = el.attrib.get("name") or el.attrib.get("id") or el.attrib.get("key") or el.tag
            if key in updates:
                el.text = updates[key]
    tree.write(dst_path, encoding="utf-8", xml_declaration=True)


def _discover_loose_files(game_dir: str, limit: int = 80) -> list[str]:
    found: list[str] = []
    root_depth = game_dir.rstrip(os.sep).count(os.sep)
    for dirpath, dirnames, filenames in os.walk(game_dir):
        depth = dirpath.count(os.sep) - root_depth
        if depth > 4:
            dirnames[:] = []
            continue
        dirnames[:] = [d for d in dirnames if d.lower() not in _IGNORE_DIRS]
        dir_parts_lower = {p.lower() for p in os.path.relpath(dirpath, game_dir).split(os.sep)}
        in_loc_dir = bool(dir_parts_lower & _LOC_DIR_HINTS)
        for fn in sorted(filenames):
            ext = os.path.splitext(fn.lower())[1]
            if ext not in _LOC_EXTS:
                continue
            rel = os.path.relpath(os.path.join(dirpath, fn), game_dir).replace("\\", "/")
            if in_loc_dir or ext in (".po", ".lang") or _infer_lang_from_rel(rel) is not None:
                found.append(rel)
                if len(found) >= limit:
                    return found
    return found


def _replace_lang_in_rel(rel_path: str, src_lang: str, dst_lang: str) -> str:
    norm = rel_path.replace("\\", "/")
    parts = norm.split("/")
    for i in range(len(parts) - 1, -1, -1):
        stem, ext = os.path.splitext(parts[i])
        if i == len(parts) - 1 and stem.lower() == src_lang.lower():
            parts[i] = f"{dst_lang}{ext}"
            return "/".join(parts)
        if i < len(parts) - 1 and parts[i].lower() == src_lang.lower():
            parts[i] = dst_lang
            return "/".join(parts)
        if i == len(parts) - 1 and re.search(rf"([_.-]){re.escape(src_lang)}$", stem, re.IGNORECASE):
            new_stem = re.sub(rf"([_.-]){re.escape(src_lang)}$", rf"\g<1>{dst_lang}", stem, flags=re.IGNORECASE)
            parts[i] = f"{new_stem}{ext}"
            return "/".join(parts)
    # Fallback: add language suffix
    stem, ext = os.path.splitext(norm)
    return f"{stem}_{dst_lang}{ext}"


def extract_file_entries(full_path: str) -> dict[str, str]:
    ext = os.path.splitext(full_path.lower())[1]
    try:
        if ext == ".json":
            with open(full_path, "r", encoding="utf-8-sig") as f:
                data = json.load(f)
            return _flatten_json(data)
        if ext == ".lang":
            return _parse_lang_file(full_path)
        if ext == ".xml":
            return _parse_xml_file(full_path)
        if ext == ".po":
            raw = open(full_path, "rb").read()
            out: dict[str, str] = {}
            for item in _parse_po_bytes(raw):
                k = item["msgctxt"] or item["msgid"]
                out[k] = item["msgstr"] or item["msgid"]
            return out
        if ext == ".ini":
            cfg = configparser.ConfigParser(interpolation=None)
            cfg.optionxform = str  # type: ignore[assignment]
            cfg.read(full_path, encoding="utf-8-sig")
            out = {}
            for sec in cfg.sections():
                for k, v in cfg.items(sec):
                    out[f"{sec}.{k}"] = v
            return out
        if ext == ".csv":
            text = open(full_path, "r", encoding="utf-8-sig", errors="replace").read()
            reader = csv.reader(io.StringIO(text))
            rows = list(reader)
            out = {}
            if len(rows) >= 2 and len(rows[0]) >= 2:
                for row in rows[1:]:
                    if len(row) >= 2 and row[0].strip():
                        out[row[0].strip()] = row[1]
            return out
    except Exception:
        return {}
    return {}


class LooseTextAdapter(BaseEngineAdapter):
    engine_id = "loose_text"

    def detect(self, game_dir: str) -> tuple[bool, str]:
        files = _discover_loose_files(game_dir, limit=20)
        if not files:
            return False, ""
        exts = sorted({os.path.splitext(f)[1].upper().lstrip(".") for f in files})
        return True, f"Loose Text ({', '.join(exts)})"

    def scan(self, game_dir: str, name: str, store: str, version: str) -> ScanResult:
        rel_files = _discover_loose_files(game_dir, limit=120)
        by_lang: dict[str, list[str]] = {}
        candidates: list[CandidateFile] = []

        for rel in rel_files:
            full = os.path.join(game_dir, *rel.split("/"))
            size = os.path.getsize(full) if os.path.isfile(full) else 0
            ext = os.path.splitext(rel)[1].upper().lstrip(".")
            candidates.append(CandidateFile(path=rel, kind="text", format=ext, size_bytes=size))
            lang = _infer_lang_from_rel(rel) or "default"
            by_lang.setdefault(lang, []).append(rel)

        languages: list[LanguageSlot] = []
        ordered_langs = sorted(
            by_lang.keys(),
            key=lambda c: (0 if c.lower().startswith("en") else 1, c.lower()),
        )
        for code in ordered_langs:
            files = by_lang[code]
            languages.append(
                LanguageSlot(
                    code=code,
                    label=code if code != "default" else "Default",
                    entry_count=0,
                    file_count=len(files),
                    has_isolated_font=False,
                    font_info="",
                    recommended=(code.lower() not in ("en", "en_us", "en_gb", "english", "default") and len(by_lang) > 1),
                    files=files,
                )
            )

        exts = sorted({c.format for c in candidates})
        notes = [
            f"تم اكتشاف {len(candidates)} ملف نصي مباشر ({', '.join(exts)}).",
            "يمكنك استخراج النصوص وتصديرها فوراً، وغالباً يمكن إنشاء ملف لغة عربية جديدة أو استبدال لغة غير مستخدمة.",
        ]
        return ScanResult(
            game_name=name,
            game_path=game_dir,
            store=store,
            version=version,
            engine_id=self.engine_id,
            engine_detail=f"Loose Text ({', '.join(exts)})" if exts else "Loose Text",
            can_add_new_language=True,
            new_language_note_ar="يمكن إنشاء ملف/مجلد لغة جديدة باسم ar مستنسخ من اللغة المصدر.",
            languages=languages,
            candidates=candidates[:60],
            notes_ar=notes,
        )

    def extract(
        self, game_dir: str, source_lang: str, scan_result: ScanResult
    ) -> dict[str, list[dict[str, Any]]]:
        slot = next((l for l in scan_result.languages if l.code == source_lang), None)
        files = slot.files if slot else [c.path for c in scan_result.candidates if c.kind == "text"]
        sheets: dict[str, list[dict[str, Any]]] = {}

        for rel in files:
            full = os.path.join(game_dir, *rel.split("/"))
            if not os.path.isfile(full):
                continue
            entries_map = extract_file_entries(full)
            sheet_name = os.path.splitext(os.path.basename(rel))[0]
            if sheet_name in sheets:
                sheet_name = rel.replace("/", "__")
            sheets[sheet_name] = [
                {
                    "key": k,
                    "source": v,
                    "translation": "",
                    "tags": extract_tags(v),
                    "context": rel,
                }
                for k, v in entries_map.items()
            ]
        return dict(sorted(sheets.items()))

    def _plan_file_mapping(
        self,
        source_lang: str,
        target_lang: str,
        create_new_lang: bool,
        new_lang_code: str,
        scan_result: ScanResult,
    ) -> list[tuple[str, str, str]]:
        """Return list of (sheet_name, src_rel, dst_rel)."""
        src_slot = next((l for l in scan_result.languages if l.code == source_lang), None)
        src_files = src_slot.files if src_slot else []
        tgt_slot = next((l for l in scan_result.languages if l.code == target_lang), None)
        effective_tgt = (new_lang_code or "ar").strip() if create_new_lang else target_lang

        mapping: list[tuple[str, str, str]] = []
        used_names: set[str] = set()
        for idx, src_rel in enumerate(src_files):
            sheet_name = os.path.splitext(os.path.basename(src_rel))[0]
            if sheet_name in used_names:
                sheet_name = src_rel.replace("/", "__")
            used_names.add(sheet_name)

            if not create_new_lang and tgt_slot and len(tgt_slot.files) == len(src_files):
                dst_rel = tgt_slot.files[idx]
            elif not create_new_lang and target_lang == source_lang:
                dst_rel = src_rel
            else:
                dst_rel = _replace_lang_in_rel(src_rel, source_lang, effective_tgt)
            mapping.append((sheet_name, src_rel, dst_rel))
        return mapping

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
        src_lang = scan_result.languages[0].code if scan_result.languages else target_lang
        for l in scan_result.languages:
            if l.code.lower().startswith("en"):
                src_lang = l.code
                break
        mapping = self._plan_file_mapping(src_lang, target_lang, create_new_lang, new_lang_code, scan_result)
        files = [dst for _, _, dst in mapping]
        if patch_font and font_path:
            files.append(f"fonts/{os.path.basename(font_path)}")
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
        enable_shaping = bool(options.get("enable_shaping", False))
        max_chars = int(options.get("max_chars", 38))
        align_right = bool(options.get("align_right", False))
        selected_sheets = set(options.get("sheets") or [])

        mapping = self._plan_file_mapping(source_lang, target_lang, create_new_lang, new_lang_code, scan_result)
        modified: list[str] = []
        patched_entries = 0

        for sheet_name, src_rel, dst_rel in mapping:
            if selected_sheets and sheet_name not in selected_sheets:
                continue
            entries = sheets.get(sheet_name, [])
            if not entries:
                continue
            updates: dict[str, str] = {}
            for e in entries:
                tr = str(e.get("translation", ""))
                if tr.strip():
                    updates[e["key"]] = process_arabic_text(
                        tr,
                        max_chars=max_chars,
                        align_right=align_right,
                        line_break="\n",
                        enable_shaping=enable_shaping,
                    )
                    patched_entries += 1

            src_full = os.path.join(game_dir, *src_rel.split("/"))
            dst_full = os.path.join(game_dir, *dst_rel.split("/"))
            os.makedirs(os.path.dirname(dst_full), exist_ok=True)
            ext = os.path.splitext(src_full.lower())[1]

            if ext == ".json":
                with open(src_full, "r", encoding="utf-8-sig") as f:
                    data = json.load(f)
                out_data = _apply_flat_json(data, updates)
                with open(dst_full, "w", encoding="utf-8") as f:
                    json.dump(out_data, f, ensure_ascii=False, indent=2)
            elif ext == ".lang":
                _write_lang_file(src_full, dst_full, updates)
            elif ext == ".xml":
                _write_xml_file(src_full, dst_full, updates)
            elif ext == ".po":
                raw = open(src_full, "rb").read()
                po_items = _parse_po_bytes(raw)
                lines = ['msgid ""', 'msgstr ""', '"Content-Type: text/plain; charset=UTF-8\\n"', ""]
                for item in po_items:
                    k = item["msgctxt"] or item["msgid"]
                    val = updates.get(k, item["msgstr"])
                    if item["msgctxt"]:
                        lines.append(f'msgctxt "{_po_escape(item["msgctxt"])}"')
                    lines.append(f'msgid "{_po_escape(item["msgid"])}"')
                    lines.append(f'msgstr "{_po_escape(val)}"')
                    lines.append("")
                with open(dst_full, "w", encoding="utf-8") as f:
                    f.write("\n".join(lines))
            elif ext == ".ini":
                cfg = configparser.ConfigParser(interpolation=None)
                cfg.optionxform = str  # type: ignore[assignment]
                cfg.read(src_full, encoding="utf-8-sig")
                for full_k, val in updates.items():
                    if "." in full_k:
                        sec, opt = full_k.split(".", 1)
                        if cfg.has_option(sec, opt):
                            cfg.set(sec, opt, val)
                with open(dst_full, "w", encoding="utf-8") as f:
                    cfg.write(f)
            elif ext == ".csv":
                text = open(src_full, "r", encoding="utf-8-sig", errors="replace").read()
                rows = list(csv.reader(io.StringIO(text)))
                for r_idx in range(1, len(rows)):
                    if len(rows[r_idx]) >= 2 and rows[r_idx][0].strip() in updates:
                        rows[r_idx][1] = updates[rows[r_idx][0].strip()]
                with open(dst_full, "w", encoding="utf-8-sig", newline="") as f:
                    csv.writer(f).writerows(rows)

            modified.append(dst_rel)

        font_patched = False
        note_ar = ""
        if options.get("patch_font") and options.get("font_path"):
            font_path = str(options["font_path"])
            font_fn = os.path.basename(font_path)
            font_rel = f"fonts/{font_fn}"
            font_dst = os.path.join(game_dir, *font_rel.split("/"))
            os.makedirs(os.path.dirname(font_dst), exist_ok=True)
            shutil.copy2(font_path, font_dst)
            modified.append(font_rel)
            font_patched = True
            note_ar = f"تم نسخ الخط العربي إلى {font_rel}."

        return {
            "modified_files": modified,
            "patched_sheets": len(modified),
            "patched_entries": patched_entries,
            "fallback_entries": 0,
            "font_patched": font_patched,
            "note_ar": note_ar,
        }

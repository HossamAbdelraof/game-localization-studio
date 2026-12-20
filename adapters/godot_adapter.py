"""Godot 3/4 adapter with GDPC PCK header inspector and loose CSV/PO support."""

from __future__ import annotations

import csv
import io
import os
import shutil
import struct
from typing import Any

from core.arabic_shaper import process_arabic_text
from core.exchange import _parse_po_bytes, _po_escape
from core.models import CandidateFile, LanguageSlot, ScanResult
from core.validator import extract_tags

from .base import BaseEngineAdapter


def _inspect_pck_localization(pck_path: str, max_entries: int = 2000) -> list[str]:
    """Read GDPC v1/v2 PCK directory index and return internal localization file paths."""
    found: list[str] = []
    try:
        with open(pck_path, "rb") as f:
            magic = f.read(4)
            if magic != b"GDPC":
                return []
            pack_ver = struct.unpack("<I", f.read(4))[0]
            _major, _minor, _patch = struct.unpack("<III", f.read(12))
            if pack_ver >= 2:
                _flags = struct.unpack("<I", f.read(4))[0]
                _file_base = struct.unpack("<Q", f.read(8))[0]
            f.read(16 * 4)  # reserved
            file_count = struct.unpack("<I", f.read(4))[0]
            for _ in range(min(file_count, max_entries)):
                slen_raw = f.read(4)
                if len(slen_raw) < 4:
                    break
                slen = struct.unpack("<I", slen_raw)[0]
                if slen == 0 or slen > 4096:
                    break
                name_bytes = f.read(slen)
                rel = name_bytes.rstrip(b"\x00").decode("utf-8", errors="ignore")
                # offset (8) + size (8) + md5 (16) + flags (4 if v2+)
                skip = 32 + (4 if pack_ver >= 2 else 0)
                f.read(skip)
                low = rel.lower()
                if low.endswith((".po", ".csv", ".translation")) or "locale" in low or "local" in low:
                    found.append(rel)
    except (OSError, struct.error):
        return []
    return found


def _find_loose_godot_loc(game_dir: str) -> tuple[list[str], list[str]]:
    """Return (po_files, csv_files) relative paths."""
    po_files: list[str] = []
    csv_files: list[str] = []
    root_depth = game_dir.rstrip(os.sep).count(os.sep)
    for dp, dns, fns in os.walk(game_dir):
        if dp.count(os.sep) - root_depth > 4:
            dns[:] = []
            continue
        dns[:] = [d for d in dns if d not in (".godot", ".git", ".import", "backup")]
        for fn in sorted(fns):
            low = fn.lower()
            rel = os.path.relpath(os.path.join(dp, fn), game_dir).replace("\\", "/")
            if low.endswith(".po"):
                po_files.append(rel)
            elif low.endswith(".csv"):
                csv_files.append(rel)
    return po_files, csv_files


def _is_godot_multilang_csv(full_path: str) -> list[str]:
    """If CSV looks like Godot translation table (keys,en,ru,...), return language codes."""
    try:
        with open(full_path, "r", encoding="utf-8-sig", errors="replace") as f:
            text = f.read(4096)
        rows = list(csv.reader(io.StringIO(text)))
        if not rows or len(rows[0]) < 2:
            return []
        header = [h.strip() for h in rows[0]]
        if header[0].lower() in ("keys", "key", "id", "string_id"):
            return [h for h in header[1:] if h]
    except OSError:
        return []
    return []


class GodotAdapter(BaseEngineAdapter):
    engine_id = "godot"

    def detect(self, game_dir: str) -> tuple[bool, str]:
        if os.path.isfile(os.path.join(game_dir, "project.godot")):
            return True, "Godot Project (project.godot)"
        try:
            entries = os.listdir(game_dir)
        except OSError:
            return False, ""
        pcks = [e for e in entries if e.lower().endswith(".pck")]
        if pcks:
            return True, f"Godot Package ({pcks[0]})"
        return False, ""

    def scan(self, game_dir: str, name: str, store: str, version: str) -> ScanResult:
        candidates: list[CandidateFile] = []
        notes: list[str] = []
        by_lang: dict[str, list[str]] = {}

        # Inspect PCK files
        pck_loc_count = 0
        for fn in sorted(os.listdir(game_dir)):
            if fn.lower().endswith(".pck"):
                full = os.path.join(game_dir, fn)
                candidates.append(
                    CandidateFile(path=fn, kind="archive", format="GDPC PCK", size_bytes=os.path.getsize(full))
                )
                inner = _inspect_pck_localization(full)
                pck_loc_count += len(inner)
                for irel in inner[:25]:
                    candidates.append(
                        CandidateFile(path=f"{fn}::{irel}", kind="text", format="PCK Entry", size_bytes=0)
                    )

        po_files, csv_files = _find_loose_godot_loc(game_dir)
        for rel in po_files:
            full = os.path.join(game_dir, *rel.split("/"))
            candidates.append(CandidateFile(path=rel, kind="text", format="PO", size_bytes=os.path.getsize(full)))
            lang = os.path.splitext(os.path.basename(rel))[0]
            by_lang.setdefault(lang, []).append(rel)

        for rel in csv_files:
            full = os.path.join(game_dir, *rel.split("/"))
            cols = _is_godot_multilang_csv(full)
            if cols:
                candidates.append(CandidateFile(path=rel, kind="text", format="Godot CSV", size_bytes=os.path.getsize(full)))
                for col in cols:
                    by_lang.setdefault(col, []).append(rel)

        languages: list[LanguageSlot] = []
        for code in sorted(by_lang, key=lambda c: (0 if c.lower().startswith("en") else 1, c.lower())):
            languages.append(
                LanguageSlot(
                    code=code,
                    label=code,
                    file_count=len(by_lang[code]),
                    recommended=(code.lower() not in ("en", "en_us") and len(by_lang) > 1),
                    files=by_lang[code],
                )
            )

        if po_files or csv_files:
            notes.append(f"تم اكتشاف {len(po_files)} ملف PO و {len(csv_files)} ملف CSV خارجي جاهز للاستخراج والحقن.")
        if pck_loc_count:
            notes.append(f"تم رصد {pck_loc_count} ملف ترجمة داخل أرشيف .pck؛ الملفات داخل PCK تحتاج فك الأرشيف لتعديلها.")
        notes.append("Godot 4 يدعم العربية وRTL أصلياً عبر HarfBuzz (لا تفعّل التشكيل اليدوي في Godot 4).")

        return ScanResult(
            game_name=name,
            game_path=game_dir,
            store=store,
            version=version,
            engine_id=self.engine_id,
            engine_detail="Godot Engine (3/4)",
            can_add_new_language=bool(po_files or csv_files),
            new_language_note_ar="يمكن إضافة عمود ar في ملف CSV أو إنشاء ملف ar.po جديد عند توفر ملفات خارجية.",
            languages=languages,
            candidates=candidates[:60],
            notes_ar=notes,
        )

    def extract(
        self, game_dir: str, source_lang: str, scan_result: ScanResult
    ) -> dict[str, list[dict[str, Any]]]:
        slot = next((l for l in scan_result.languages if l.code == source_lang), None)
        if not slot:
            raise ValueError("لا توجد ملفات ترجمة خارجية مفكوكة للاستخراج لهذه اللغة.")

        sheets: dict[str, list[dict[str, Any]]] = {}
        for rel in slot.files:
            full = os.path.join(game_dir, *rel.split("/"))
            if not os.path.isfile(full):
                continue
            sheet_name = os.path.splitext(os.path.basename(rel))[0]
            ext = os.path.splitext(rel.lower())[1]
            if ext == ".po":
                items = _parse_po_bytes(open(full, "rb").read())
                sheets[sheet_name] = [
                    {
                        "key": item["msgctxt"] or item["msgid"],
                        "source": item["msgid"],
                        "translation": "",
                        "tags": extract_tags(item["msgid"]),
                        "context": rel,
                    }
                    for item in items
                ]
            elif ext == ".csv":
                with open(full, "r", encoding="utf-8-sig", errors="replace") as f:
                    text = f.read()
                rows = list(csv.reader(io.StringIO(text)))
                if not rows:
                    continue
                header = [h.strip() for h in rows[0]]
                if source_lang not in header:
                    continue
                col_idx = header.index(source_lang)
                entries: list[dict[str, Any]] = []
                for row in rows[1:]:
                    if not row or not row[0].strip():
                        continue
                    src = row[col_idx] if col_idx < len(row) else ""
                    entries.append(
                        {
                            "key": row[0].strip(),
                            "source": src,
                            "translation": "",
                            "tags": extract_tags(src),
                            "context": rel,
                        }
                    )
                sheets[sheet_name] = entries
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
        lang = (new_lang_code or "ar").strip() if create_new_lang else target_lang
        src_slot = scan_result.languages[0] if scan_result.languages else None
        targets: list[str] = []
        if src_slot:
            for rel in src_slot.files:
                if rel.lower().endswith(".csv"):
                    targets.append(rel)
                elif rel.lower().endswith(".po"):
                    if create_new_lang:
                        targets.append(f"{os.path.dirname(rel)}/{lang}.po".lstrip("/"))
                    else:
                        tgt_slot = next((l for l in scan_result.languages if l.code == target_lang), None)
                        if tgt_slot:
                            targets.extend(tgt_slot.files)
                        else:
                            targets.append(rel)
        if patch_font and font_path:
            targets.append(f"fonts/{os.path.basename(font_path)}")
        return sorted(set(targets))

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
        lang = (new_lang_code or "ar").strip() if create_new_lang else target_lang
        enable_shaping = bool(options.get("enable_shaping", False))
        max_chars = int(options.get("max_chars", 38))
        align_right = bool(options.get("align_right", False))
        selected_sheets = set(options.get("sheets") or [])

        src_slot = next((l for l in scan_result.languages if l.code == source_lang), None)
        if not src_slot:
            raise ValueError("تعذر تحديد ملفات اللغة المصدر.")

        modified: list[str] = []
        patched_entries = 0

        for rel in src_slot.files:
            sheet_name = os.path.splitext(os.path.basename(rel))[0]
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

            src_full = os.path.join(game_dir, *rel.split("/"))
            if rel.lower().endswith(".csv"):
                with open(src_full, "r", encoding="utf-8-sig", errors="replace") as f:
                    text = f.read()
                rows = list(csv.reader(io.StringIO(text)))
                if not rows:
                    continue
                header = [h.strip() for h in rows[0]]
                if lang not in header:
                    header.append(lang)
                    rows[0] = header
                col_idx = header.index(lang)
                for r_idx in range(1, len(rows)):
                    row = rows[r_idx]
                    while len(row) <= col_idx:
                        row.append("")
                    key = row[0].strip() if row else ""
                    if key in updates:
                        row[col_idx] = updates[key]
                        patched_entries += 1
                with open(src_full, "w", encoding="utf-8-sig", newline="") as f:
                    csv.writer(f).writerows(rows)
                modified.append(rel)

            elif rel.lower().endswith(".po"):
                if create_new_lang:
                    dst_rel = f"{os.path.dirname(rel)}/{lang}.po".lstrip("/")
                else:
                    tgt_slot = next((l for l in scan_result.languages if l.code == target_lang), None)
                    dst_rel = tgt_slot.files[0] if (tgt_slot and tgt_slot.files) else rel
                dst_full = os.path.join(game_dir, *dst_rel.split("/"))
                os.makedirs(os.path.dirname(dst_full), exist_ok=True)
                po_items = _parse_po_bytes(open(src_full, "rb").read())
                lines = [
                    'msgid ""',
                    'msgstr ""',
                    '"Content-Type: text/plain; charset=UTF-8\\n"',
                    f'"Language: {lang}\\n"',
                    "",
                ]
                for item in po_items:
                    k = item["msgctxt"] or item["msgid"]
                    val = updates.get(k, item["msgstr"] if not create_new_lang else "")
                    if k in updates:
                        patched_entries += 1
                    if item["msgctxt"]:
                        lines.append(f'msgctxt "{_po_escape(item["msgctxt"])}"')
                    lines.append(f'msgid "{_po_escape(item["msgid"])}"')
                    lines.append(f'msgstr "{_po_escape(val)}"')
                    lines.append("")
                with open(dst_full, "w", encoding="utf-8") as f:
                    f.write("\n".join(lines))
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
            note_ar = f"تم نسخ الخط العربي إلى {font_rel} — اربطه كخط احتياطي داخل مشروع Godot."

        return {
            "modified_files": sorted(set(modified)),
            "patched_sheets": len(set(modified)),
            "patched_entries": patched_entries,
            "fallback_entries": 0,
            "font_patched": font_patched,
            "note_ar": note_ar,
        }

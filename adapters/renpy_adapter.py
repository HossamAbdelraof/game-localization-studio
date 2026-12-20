"""Ren'Py adapter with full support for creating a new arabic language folder."""

from __future__ import annotations

import os
import re
import shutil
from typing import Any

from core.arabic_shaper import process_arabic_text
from core.models import CandidateFile, LanguageSlot, ScanResult
from core.validator import extract_tags

from .base import BaseEngineAdapter

_OLD_RE = re.compile(r'^(\s*)old\s+"((?:\\.|[^"\\])*)"\s*$')
_NEW_RE = re.compile(r'^(\s*)new\s+"((?:\\.|[^"\\])*)"\s*$')
_SAY_RE = re.compile(r'^(\s*)(?:([A-Za-z_][A-Za-z0-9_]*)\s+)?"((?:\\.|[^"\\])*)"\s*$')


def _unescape_rpy(s: str) -> str:
    return s.replace('\\"', '"').replace("\\n", "\n").replace("\\\\", "\\")


def _escape_rpy(s: str) -> str:
    return s.replace("\\", "\\\\").replace('"', '\\"').replace("\r", "").replace("\n", "\\n")


def _parse_rpy_file(path: str) -> list[dict[str, str]]:
    """Extract translatable string entries (old/new blocks + dialogue lines) from a .rpy file."""
    entries: list[dict[str, str]] = []
    with open(path, "r", encoding="utf-8-sig", errors="replace") as f:
        lines = f.read().splitlines()

    i = 0
    str_idx = 0
    say_idx = 0
    while i < len(lines):
        line = lines[i]
        m_old = _OLD_RE.match(line)
        if m_old:
            old_text = _unescape_rpy(m_old.group(2))
            new_text = ""
            if i + 1 < len(lines):
                m_new = _NEW_RE.match(lines[i + 1])
                if m_new:
                    new_text = _unescape_rpy(m_new.group(2))
                    i += 1
            entries.append(
                {
                    "key": f"str_{str_idx:04d}",
                    "kind": "string",
                    "source": old_text,
                    "existing_new": new_text,
                    "speaker": "",
                }
            )
            str_idx += 1
            i += 1
            continue

        stripped = line.strip()
        if (
            stripped
            and not stripped.startswith(("#", "translate ", "old ", "new ", "voice ", "label ", "scene ", "show ", "hide ", "play ", "stop ", "define ", "default ", "init ", "python:", "$", "if ", "elif ", "else:", "menu:", "return", "jump ", "call "))
        ):
            m_say = _SAY_RE.match(line)
            if m_say:
                speaker = m_say.group(2) or ""
                text = _unescape_rpy(m_say.group(3))
                if text:
                    entries.append(
                        {
                            "key": f"say_{say_idx:04d}",
                            "kind": "dialogue",
                            "source": text,
                            "existing_new": "",
                            "speaker": speaker,
                        }
                    )
                    say_idx += 1
        i += 1
    return entries


class RenPyAdapter(BaseEngineAdapter):
    engine_id = "renpy"

    def detect(self, game_dir: str) -> tuple[bool, str]:
        if os.path.isdir(os.path.join(game_dir, "renpy")):
            return True, "Ren'Py Engine"
        game_sub = os.path.join(game_dir, "game")
        if os.path.isdir(game_sub):
            try:
                if any(fn.endswith(".rpy") for fn in os.listdir(game_sub)):
                    return True, "Ren'Py Engine"
                if os.path.isdir(os.path.join(game_sub, "tl")):
                    return True, "Ren'Py Engine"
            except OSError:
                pass
        return False, ""

    def scan(self, game_dir: str, name: str, store: str, version: str) -> ScanResult:
        game_sub = os.path.join(game_dir, "game")
        tl_dir = os.path.join(game_sub, "tl")
        candidates: list[CandidateFile] = []
        languages: list[LanguageSlot] = []

        # Base script files (source language)
        base_files: list[str] = []
        if os.path.isdir(game_sub):
            for fn in sorted(os.listdir(game_sub)):
                if fn.endswith(".rpy"):
                    rel = f"game/{fn}"
                    base_files.append(rel)
                    candidates.append(
                        CandidateFile(path=rel, kind="text", format="RPY", size_bytes=os.path.getsize(os.path.join(game_sub, fn)))
                    )
        if base_files:
            languages.append(
                LanguageSlot(
                    code="source",
                    label="اللغة الأصلية (game/*.rpy)",
                    entry_count=0,
                    file_count=len(base_files),
                    recommended=False,
                    files=base_files,
                )
            )

        # Existing translation languages inside game/tl/
        if os.path.isdir(tl_dir):
            for lang in sorted(os.listdir(tl_dir)):
                ldir = os.path.join(tl_dir, lang)
                if not os.path.isdir(ldir) or lang.lower() == "none":
                    continue
                lfiles: list[str] = []
                for dp, _, fns in os.walk(ldir):
                    for fn in sorted(fns):
                        if fn.endswith(".rpy"):
                            full = os.path.join(dp, fn)
                            rel = os.path.relpath(full, game_dir).replace("\\", "/")
                            lfiles.append(rel)
                            candidates.append(
                                CandidateFile(path=rel, kind="text", format="RPY", size_bytes=os.path.getsize(full))
                            )
                if lfiles:
                    languages.append(
                        LanguageSlot(
                            code=lang,
                            label=lang,
                            entry_count=0,
                            file_count=len(lfiles),
                            recommended=(lang.lower() == "arabic"),
                            files=lfiles,
                        )
                    )

        notes = [
            "محرك Ren'Py يدعم إنشاء لغة عربية جديدة كاملة داخل game/tl/arabic/ دون تعديل ملفات اللعبة الأصلية.",
            "احرص على ضبط خط عربي SIL OFL 1.1 داخل إعدادات الواجهة في اللعبة عند التجربة.",
        ]
        return ScanResult(
            game_name=name,
            game_path=game_dir,
            store=store,
            version=version,
            engine_id=self.engine_id,
            engine_detail="Ren'Py Visual Novel Engine",
            can_add_new_language=True,
            new_language_note_ar="يمكن إنشاء مجلد game/tl/arabic/ تلقائياً كإضافة لغة جديدة مستقلة.",
            languages=languages,
            candidates=candidates[:60],
            notes_ar=notes,
        )

    def extract(
        self, game_dir: str, source_lang: str, scan_result: ScanResult
    ) -> dict[str, list[dict[str, Any]]]:
        slot = next((l for l in scan_result.languages if l.code == source_lang), None)
        files = slot.files if slot else []
        sheets: dict[str, list[dict[str, Any]]] = {}

        for rel in files:
            full = os.path.join(game_dir, *rel.split("/"))
            if not os.path.isfile(full):
                continue
            parsed = _parse_rpy_file(full)
            if not parsed:
                continue
            sheet_name = os.path.splitext(os.path.basename(rel))[0]
            if sheet_name in sheets:
                sheet_name = rel.replace("/", "__")
            sheets[sheet_name] = [
                {
                    "key": item["key"],
                    "source": item["source"],
                    "translation": item["existing_new"],
                    "tags": extract_tags(item["source"]),
                    "context": item["speaker"] or item["kind"],
                }
                for item in parsed
            ]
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
        lang = (new_lang_code or "arabic").strip() if create_new_lang else target_lang
        if lang == "source":
            lang = "arabic"
        src_slot = scan_result.languages[0] if scan_result.languages else None
        out = []
        if src_slot:
            for rel in src_slot.files:
                fn = os.path.basename(rel)
                out.append(f"game/tl/{lang}/{fn}")
        if patch_font and font_path:
            font_fn = os.path.basename(font_path)
            out.append(f"game/tl/{lang}/fonts/{font_fn}")
            out.append(f"game/tl/{lang}/arabic_font.rpy")
        return out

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
        lang = (new_lang_code or "arabic").strip() if create_new_lang else target_lang
        if lang == "source":
            lang = "arabic"
        enable_shaping = bool(options.get("enable_shaping", False))
        max_chars = int(options.get("max_chars", 38))
        align_right = bool(options.get("align_right", False))
        selected_sheets = set(options.get("sheets") or [])

        modified: list[str] = []
        patched_entries = 0

        for sheet_name, entries in sorted(sheets.items()):
            if selected_sheets and sheet_name not in selected_sheets:
                continue
            if not entries:
                continue
            rel_out = f"game/tl/{lang}/{sheet_name}.rpy"
            dst_full = os.path.join(game_dir, *rel_out.split("/"))
            os.makedirs(os.path.dirname(dst_full), exist_ok=True)

            lines = [
                f"# Generated by Game Localization Studio — language: {lang}",
                f"translate {lang} strings:",
                "",
            ]
            for e in entries:
                src = str(e.get("source", ""))
                tr = str(e.get("translation", ""))
                if not tr.strip():
                    continue
                processed = process_arabic_text(
                    tr,
                    max_chars=max_chars,
                    align_right=align_right,
                    line_break="\\n",
                    enable_shaping=enable_shaping,
                )
                lines.append(f'    old "{_escape_rpy(src)}"')
                lines.append(f'    new "{_escape_rpy(processed)}"')
                lines.append("")
                patched_entries += 1

            with open(dst_full, "w", encoding="utf-8") as f:
                f.write("\n".join(lines))
            modified.append(rel_out)

        font_patched = False
        note_ar = ""
        if options.get("patch_font") and options.get("font_path"):
            font_path = str(options["font_path"])
            font_fn = os.path.basename(font_path)
            font_rel = f"game/tl/{lang}/fonts/{font_fn}"
            font_dst = os.path.join(game_dir, *font_rel.split("/"))
            os.makedirs(os.path.dirname(font_dst), exist_ok=True)
            shutil.copy2(font_path, font_dst)

            rpy_rel = f"game/tl/{lang}/arabic_font.rpy"
            rpy_dst = os.path.join(game_dir, *rpy_rel.split("/"))
            rpy_content = (
                f"# Generated by Game Localization Studio — Arabic Font for {lang}\n"
                f"translate {lang} style default:\n"
                f'    font "tl/{lang}/fonts/{font_fn}"\n'
            )
            with open(rpy_dst, "w", encoding="utf-8") as f:
                f.write(rpy_content)

            modified.extend([font_rel, rpy_rel])
            font_patched = True
            note_ar = f"تم نسخ الخط {font_fn} وتوليد {rpy_rel} تلقائياً."

        return {
            "modified_files": modified,
            "patched_sheets": len(modified),
            "patched_entries": patched_entries,
            "fallback_entries": 0,
            "font_patched": font_patched,
            "note_ar": note_ar,
        }

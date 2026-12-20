"""Unreal Engine 4/5 adapter with pure-Python .locres v2/v3 and .pak v4-v11 support."""

from __future__ import annotations

import os
import struct
from dataclasses import dataclass
from typing import Any

from core.arabic_shaper import process_arabic_text
from core.exchange import _parse_po_bytes, _po_escape
from core.models import CandidateFile, LanguageSlot, ScanResult
from core.ue_pak import UEPakReader, write_ue_pak_v7
from core.validator import extract_tags

from .base import BaseEngineAdapter

LOCRES_MAGIC = bytes.fromhex("0e147475674a03fc4a15909dc3377f1b")
_MOD_PAK_NAME = "ArabicLocalization_P.pak"


def _read_fstring(buf: bytes, pos: int) -> tuple[str, int]:
    length = struct.unpack_from("<i", buf, pos)[0]
    pos += 4
    if length == 0:
        return "", pos
    if length < 0:
        byte_len = (-length) * 2
        raw = buf[pos : pos + byte_len]
        pos += byte_len
        return raw.decode("utf-16-le", errors="replace").rstrip("\x00"), pos
    raw = buf[pos : pos + length]
    pos += length
    return raw.decode("utf-8", errors="replace").rstrip("\x00"), pos


def _write_fstring(text: str, force_utf16: bool = False) -> bytes:
    if text == "":
        return struct.pack("<i", 0)
    is_ascii = all(ord(c) < 128 for c in text)
    if force_utf16 or not is_ascii:
        encoded = (text + "\x00").encode("utf-16-le")
        char_count = len(encoded) // 2
        return struct.pack("<i", -char_count) + encoded
    encoded = (text + "\x00").encode("ascii")
    return struct.pack("<i", len(encoded)) + encoded


@dataclass
class LocResEntry:
    namespace: str
    key: str
    string_index: int


class LocResFile:
    """Parser and hash-preserving rebuilder for Unreal Engine .locres v2 and v3."""

    def __init__(self, data: bytes) -> None:
        if len(data) < 25 or data[:16] != LOCRES_MAGIC:
            raise ValueError("Invalid .locres magic header")
        self.raw = data
        self.version = data[16]
        if self.version not in (2, 3):
            raise ValueError(f"Unsupported .locres version: {self.version} (supported: v2, v3)")

        pos = 17
        self.string_array_offset = struct.unpack_from("<q", data, pos)[0]
        pos += 8
        self.entries_count = struct.unpack_from("<I", data, pos)[0]
        pos += 4
        ns_count = struct.unpack_from("<I", data, pos)[0]
        pos += 4

        self.entries: list[LocResEntry] = []
        for _ in range(ns_count):
            _ns_hash = struct.unpack_from("<I", data, pos)[0]
            pos += 4
            ns_name, pos = _read_fstring(data, pos)
            key_count = struct.unpack_from("<I", data, pos)[0]
            pos += 4
            for _ in range(key_count):
                _key_hash = struct.unpack_from("<I", data, pos)[0]
                pos += 4
                key_name, pos = _read_fstring(data, pos)
                _src_hash = struct.unpack_from("<I", data, pos)[0]
                pos += 4
                str_idx = struct.unpack_from("<i", data, pos)[0]
                pos += 4
                self.entries.append(LocResEntry(ns_name, key_name, str_idx))

        spos = self.string_array_offset
        str_count = struct.unpack_from("<I", data, spos)[0]
        spos += 4
        self.strings: list[tuple[str, int]] = []
        for _ in range(str_count):
            text, spos = _read_fstring(data, spos)
            ref_count = struct.unpack_from("<i", data, spos)[0]
            spos += 4
            self.strings.append((text, ref_count))

    def to_map(self) -> dict[str, str]:
        out: dict[str, str] = {}
        for entry in self.entries:
            full_key = f"{entry.namespace}::{entry.key}" if entry.namespace else entry.key
            val = self.strings[entry.string_index][0] if 0 <= entry.string_index < len(self.strings) else ""
            out[full_key] = val
        return out

    def rebuild(self, updates: dict[str, str]) -> bytes:
        """Rebuild .locres keeping header, namespace/key hashes, and string indices untouched."""
        new_strings = list(self.strings)
        for entry in self.entries:
            full_key = f"{entry.namespace}::{entry.key}" if entry.namespace else entry.key
            if full_key in updates and 0 <= entry.string_index < len(new_strings):
                _, ref_count = new_strings[entry.string_index]
                new_strings[entry.string_index] = (updates[full_key], ref_count)

        prefix = bytearray(self.raw[: self.string_array_offset])
        arr = bytearray(struct.pack("<I", len(new_strings)))
        for text, ref_count in new_strings:
            arr.extend(_write_fstring(text))
            arr.extend(struct.pack("<i", ref_count))
        return bytes(prefix + arr)


def _infer_ue_lang(rel_path: str) -> str:
    parts = rel_path.replace("\\", "/").split("/")
    for i in range(len(parts) - 2, -1, -1):
        if parts[i].lower() == "localization" and i + 2 < len(parts):
            return parts[i + 2]
    if len(parts) >= 2:
        return parts[-2]
    return "default"


def _is_engine_loc_path(inner_path: str) -> bool:
    low = inner_path.replace("\\", "/").lower()
    return low.startswith("engine/content/localization/") or low.startswith("engine/plugins/")


def _replace_lang_segment(path_str: str, source_lang: str, effective_lang: str) -> str:
    parts = path_str.replace("\\", "/").split("/")
    for i in range(len(parts) - 2, -1, -1):
        if parts[i].lower() == source_lang.lower():
            parts[i] = effective_lang
            return "/".join(parts)
    return path_str


def _choose_recommended_lang(lang_codes: list[str]) -> str | None:
    preferred = ["ru-ru", "ru", "fr", "fr-fr", "pl", "it", "es", "de", "pt-br"]
    low_map = {c.lower(): c for c in lang_codes}
    for p in preferred:
        if p in low_map:
            return low_map[p]
    for c in lang_codes:
        if not c.lower().startswith("en"):
            return c
    return None


def _read_source_bytes(game_dir: str, ref_path: str) -> tuple[bytes, str]:
    """Read raw bytes from either a loose file or 'pak_rel::inner_path'."""
    if "::" in ref_path:
        pak_rel, inner_path = ref_path.split("::", 1)
        pak_full = os.path.join(game_dir, *pak_rel.split("/"))
        reader = UEPakReader(pak_full)
        norm_inner = inner_path.replace("\\", "/").lstrip("/")
        for entry in reader.list_files(suffixes=(".locres", ".po")):
            if entry.path == norm_inner:
                return reader.read_file(entry), reader.mount_point
        raise FileNotFoundError(f"تعذر العثور على {inner_path} داخل الأرشيف {pak_rel}")
    full = os.path.join(game_dir, *ref_path.split("/"))
    with open(full, "rb") as f:
        return f.read(), "../../../"


def _unique_sheet_names(files: list[str]) -> list[tuple[str, str]]:
    """Return list of (sheet_name, ref_path) with deterministic unique names."""
    out: list[tuple[str, str]] = []
    used: set[str] = set()
    for ref in files:
        inner = ref.split("::", 1)[1] if "::" in ref else ref
        stem = os.path.splitext(os.path.basename(inner))[0]
        name = stem
        if name in used:
            parent = os.path.basename(os.path.dirname(os.path.dirname(inner)))
            name = f"{parent}_{stem}" if parent else inner.replace("/", "_")
        if name in used:
            idx = 2
            while f"{stem}_{idx}" in used:
                idx += 1
            name = f"{stem}_{idx}"
        used.add(name)
        out.append((name, ref))
    return out


class UnrealAdapter(BaseEngineAdapter):
    engine_id = "unreal"

    def detect(self, game_dir: str) -> tuple[bool, str]:
        has_engine = os.path.isdir(os.path.join(game_dir, "Engine"))
        has_pak = False
        has_locres = False
        root_depth = game_dir.rstrip(os.sep).count(os.sep)
        for dp, dns, fns in os.walk(game_dir):
            if dp.count(os.sep) - root_depth > 5:
                dns[:] = []
                continue
            for fn in fns:
                low = fn.lower()
                if low.endswith((".pak", ".utoc")):
                    has_pak = True
                elif low.endswith(".locres"):
                    has_locres = True
            if has_pak and has_locres:
                break
        if has_engine or has_pak or has_locres:
            detail = "Unreal Engine 4/5"
            if has_locres:
                detail += " (.locres جاهز)"
            elif has_pak:
                detail += " (.pak)"
            return True, detail
        return False, ""

    def scan(self, game_dir: str, name: str, store: str, version: str) -> ScanResult:
        candidates: list[CandidateFile] = []
        loose_by_lang: dict[str, list[str]] = {}
        pak_paths: list[tuple[str, str]] = []  # (rel, full)
        pak_game_by_lang: dict[str, list[str]] = {}
        pak_engine_by_lang: dict[str, list[str]] = {}
        encrypted_paks = 0
        locres_loose = 0

        root_depth = game_dir.rstrip(os.sep).count(os.sep)
        for dp, dns, fns in os.walk(game_dir):
            if dp.count(os.sep) - root_depth > 6:
                dns[:] = []
                continue
            dns[:] = [d for d in dns if d.lower() not in (".git", "saved", "logs", "backup")]
            dp_norm = dp.replace("\\", "/").lower()
            in_mods = "/~mods" in dp_norm or dp_norm.endswith("~mods")
            for fn in sorted(fns):
                low = fn.lower()
                full = os.path.join(dp, fn)
                rel = os.path.relpath(full, game_dir).replace("\\", "/")
                size = os.path.getsize(full)
                if low.endswith(".locres"):
                    locres_loose += 1
                    candidates.append(CandidateFile(path=rel, kind="text", format="LOCRES", size_bytes=size))
                    loose_by_lang.setdefault(_infer_ue_lang(rel), []).append(rel)
                elif low.endswith(".po"):
                    candidates.append(CandidateFile(path=rel, kind="text", format="PO", size_bytes=size))
                    loose_by_lang.setdefault(_infer_ue_lang(rel), []).append(rel)
                elif low.endswith(".pak") and not in_mods:
                    if size >= 64:
                        pak_paths.append((rel, full))
                        if len(candidates) < 40:
                            candidates.append(CandidateFile(path=rel, kind="archive", format="PAK", size_bytes=size))
                elif low.endswith(".utoc") and len(candidates) < 40:
                    candidates.append(CandidateFile(path=rel, kind="archive", format="UTOC", size_bytes=size))

        # Inspect unencrypted .pak archives directly for .locres / .po files
        pak_loc_count = 0
        for pak_rel, pak_full in pak_paths:
            try:
                reader = UEPakReader(pak_full)
                if reader.encrypted:
                    encrypted_paks += 1
                    continue
                entries = reader.list_files(suffixes=(".locres", ".po"))
                for ent in entries:
                    pak_loc_count += 1
                    ref = f"{pak_rel}::{ent.path}"
                    lang = _infer_ue_lang(ent.path)
                    if _is_engine_loc_path(ent.path):
                        pak_engine_by_lang.setdefault(lang, []).append(ref)
                    else:
                        pak_game_by_lang.setdefault(lang, []).append(ref)
                        if len(candidates) < 60:
                            candidates.append(
                                CandidateFile(path=ref, kind="text", format="PAK LOCRES", size_bytes=ent.uncompressed_size)
                            )
            except Exception:
                continue

        if loose_by_lang:
            by_lang = loose_by_lang
            source_mode = "loose"
        elif pak_game_by_lang:
            by_lang = pak_game_by_lang
            source_mode = "pak"
        elif pak_engine_by_lang:
            by_lang = pak_engine_by_lang
            source_mode = "pak"
        else:
            by_lang = {}
            source_mode = "none"

        ordered_codes = sorted(by_lang, key=lambda c: (0 if c.lower().startswith("en") else 1, c.lower()))
        rec_code = _choose_recommended_lang(ordered_codes)

        languages: list[LanguageSlot] = []
        for code in ordered_codes:
            files = by_lang[code]
            sheet_names = [os.path.splitext(os.path.basename(r.split("::", 1)[-1]))[0] for r in files]
            hint = f"{', '.join(sheet_names[:3])}" + ("..." if len(sheet_names) > 3 else "")
            languages.append(
                LanguageSlot(
                    code=code,
                    label=f"{code} ({hint})" if source_mode == "pak" else code,
                    file_count=len(files),
                    font_info="ملف داخل PAK" if source_mode == "pak" else "ملف خارجي",
                    recommended=(code == rec_code),
                    files=files,
                )
            )

        notes: list[str] = []
        detail = "Unreal Engine 4/5"
        if source_mode == "pak":
            detail = "Unreal Engine 4/5 (.pak مباشر)"
            notes.append(
                f"تم اكتشاف {len(languages)} لغة داخل أرشيفات .pak مباشرة دون الحاجة لأداة خارجية — سيتم الحقن بأمان داخل ~mods/{_MOD_PAK_NAME}."
            )
        elif source_mode == "loose":
            detail = "Unreal Engine 4/5 (.locres جاهز)"
            notes.append(f"تم اكتشاف {locres_loose} ملف .locres جاهز للقراءة وإعادة البناء بترميز UTF-16-LE.")
        elif encrypted_paks:
            notes.append(f"أرشيفات .pak ({encrypted_paks}) مشفّرة بمفتاح AES؛ تحتاج مفتاح التشفير أو استخراج .locres عبر FModel.")
        elif pak_paths:
            notes.append("لم يُعثر على ملفات .locres داخل الأرشيفات؛ قد تكون اللعبة تستخدم IoStore (.utoc/.ucas) أو صيغة خاصة.")
        notes.append("معظم ألعاب UE4.21+ و UE5 تدعم العربية وRTL أصلياً عبر HarfBuzz/ICU.")

        return ScanResult(
            game_name=name,
            game_path=game_dir,
            store=store,
            version=version,
            engine_id=self.engine_id,
            engine_detail=detail,
            can_add_new_language=bool(by_lang),
            new_language_note_ar=(
                f"سيُنشأ ملف باتش مستقل ~mods/{_MOD_PAK_NAME} دون لمس ملفات اللعبة الأصلية."
                if source_mode == "pak"
                else "يمكن إنشاء مجلد لغة جديدة باسم ar بجانب ملفات .locres الخارجية."
            ),
            languages=languages,
            candidates=candidates[:60],
            notes_ar=notes,
        )

    def extract(
        self, game_dir: str, source_lang: str, scan_result: ScanResult
    ) -> dict[str, list[dict[str, Any]]]:
        slot = next((l for l in scan_result.languages if l.code == source_lang), None)
        if not slot:
            raise ValueError("لا توجد ملفات .locres أو .po متاحة للاستخراج لهذه اللغة.")

        sheets: dict[str, list[dict[str, Any]]] = {}
        for sheet_name, ref_path in _unique_sheet_names(slot.files):
            raw_bytes, _ = _read_source_bytes(game_dir, ref_path)
            inner = ref_path.split("::", 1)[1] if "::" in ref_path else ref_path

            if inner.lower().endswith(".locres"):
                lr = LocResFile(raw_bytes)
                mapping = lr.to_map()
                sheets[sheet_name] = [
                    {
                        "key": k,
                        "source": v,
                        "translation": "",
                        "tags": extract_tags(v),
                        "context": inner,
                    }
                    for k, v in mapping.items()
                ]
            elif inner.lower().endswith(".po"):
                items = _parse_po_bytes(raw_bytes)
                sheets[sheet_name] = [
                    {
                        "key": item["msgctxt"] or item["msgid"],
                        "source": item["msgid"],
                        "translation": "",
                        "tags": extract_tags(item["msgid"]),
                        "context": inner,
                    }
                    for item in items
                ]
        return dict(sorted(sheets.items()))

    def _paks_dir_rel_from_slot(self, slot: LanguageSlot) -> str | None:
        for ref in slot.files:
            if "::" in ref:
                pak_rel = ref.split("::", 1)[0]
                return os.path.dirname(pak_rel).replace("\\", "/")
        return None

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
        src_slot = scan_result.languages[0] if scan_result.languages else None
        if not src_slot:
            return []
        paks_dir = self._paks_dir_rel_from_slot(src_slot)
        if paks_dir is not None:
            return [f"{paks_dir}/~mods/{_MOD_PAK_NAME}"]

        eff = (new_lang_code or "ar").strip() if create_new_lang else target_lang
        if not create_new_lang:
            tgt_slot = next((l for l in scan_result.languages if l.code == target_lang), None)
            if tgt_slot:
                return list(tgt_slot.files)
        return [_replace_lang_segment(r, src_slot.code, eff) for r in src_slot.files]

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
        eff = (new_lang_code or "ar").strip() if create_new_lang else target_lang

        src_slot = next((l for l in scan_result.languages if l.code == source_lang), None)
        if not src_slot:
            raise ValueError("تعذر العثور على ملفات اللغة المصدر.")
        paks_dir = self._paks_dir_rel_from_slot(src_slot)
        is_pak_mode = paks_dir is not None

        modified: list[str] = []
        patched_entries = 0
        patched_sheets = 0
        pak_payloads: dict[str, bytes] = {}
        mount_point = "../../../"

        for sheet_name, src_ref in _unique_sheet_names(src_slot.files):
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

            raw_bytes, mp = _read_source_bytes(game_dir, src_ref)
            mount_point = mp or mount_point
            inner = src_ref.split("::", 1)[1] if "::" in src_ref else src_ref

            if inner.lower().endswith(".locres"):
                lr = LocResFile(raw_bytes)
                rebuilt = lr.rebuild(updates)
                patched_entries += len(updates)
                patched_sheets += 1
                dst_inner = _replace_lang_segment(inner, source_lang, eff)
                if is_pak_mode:
                    pak_payloads[dst_inner] = rebuilt
                else:
                    dst_full = os.path.join(game_dir, *dst_inner.split("/"))
                    os.makedirs(os.path.dirname(dst_full), exist_ok=True)
                    with open(dst_full, "wb") as f:
                        f.write(rebuilt)
                    modified.append(dst_inner)
            elif inner.lower().endswith(".po"):
                po_items = _parse_po_bytes(raw_bytes)
                lines = ['msgid ""', 'msgstr ""', '"Content-Type: text/plain; charset=UTF-8\\n"', f'"Language: {eff}\\n"', ""]
                for item in po_items:
                    k = item["msgctxt"] or item["msgid"]
                    val = updates.get(k, item["msgstr"])
                    if k in updates:
                        patched_entries += 1
                    if item["msgctxt"]:
                        lines.append(f'msgctxt "{_po_escape(item["msgctxt"])}"')
                    lines.append(f'msgid "{_po_escape(item["msgid"])}"')
                    lines.append(f'msgstr "{_po_escape(val)}"')
                    lines.append("")
                payload = "\n".join(lines).encode("utf-8")
                patched_sheets += 1
                dst_inner = _replace_lang_segment(inner, source_lang, eff)
                if is_pak_mode:
                    pak_payloads[dst_inner] = payload
                else:
                    dst_full = os.path.join(game_dir, *dst_inner.split("/"))
                    os.makedirs(os.path.dirname(dst_full), exist_ok=True)
                    with open(dst_full, "wb") as f:
                        f.write(payload)
                    modified.append(dst_inner)

        note_ar = ""
        font_patched = False
        font_note = ""
        if is_pak_mode and pak_payloads:
            assert paks_dir is not None
            patch_font = bool(options.get("patch_font", True))
            font_path = str(options.get("font_path") or "").strip()
            if not font_path:
                fonts_dir = os.path.join(
                    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                    "fonts",
                )
                for cand in ("Amiri-Bold.ttf", "Amiri-Regular.ttf"):
                    cand_p = os.path.join(fonts_dir, cand)
                    if os.path.isfile(cand_p):
                        font_path = cand_p
                        break
            if patch_font and font_path and os.path.isfile(font_path):
                with open(font_path, "rb") as ff:
                    font_bytes = ff.read()
                if font_bytes[:4] in (b"\x00\x01\x00\x00", b"OTTO", b"true"):
                    ufont_paths: list[str] = []
                    skip_tokens = ("arialuni", "droidsans", "mxianghehei", "seolsans", "tazugane", "notosans", "notonaskh", "fallback")
                    seen_uf: set[str] = set()
                    paks_abs = os.path.join(game_dir, *paks_dir.split("/"))
                    for fn in sorted(os.listdir(paks_abs)):
                        if not fn.lower().endswith(".pak") or fn == _MOD_PAK_NAME:
                            continue
                        fp = os.path.join(paks_abs, fn)
                        if not os.path.isfile(fp) or os.path.getsize(fp) < 1024:
                            continue
                        try:
                            pr = UEPakReader(fp)
                            if pr.encrypted:
                                continue
                            for ent in pr.list_files(suffixes=(".ufont",)):
                                pl = ent.path.lower()
                                if pl.startswith("engine/") or ent.path in seen_uf:
                                    continue
                                if any(tok in pl for tok in skip_tokens):
                                    continue
                                # Only override compact Latin UI/subtitle fonts (< 1.5 MB)
                                if 10_000 <= ent.uncompressed_size <= 1_500_000:
                                    seen_uf.add(ent.path)
                                    ufont_paths.append(ent.path)
                        except Exception:
                            continue
                    for up in ufont_paths:
                        pak_payloads[up] = font_bytes
                    if ufont_paths:
                        font_patched = True
                        font_note = f" + حقن خط عربي ({os.path.basename(font_path)}) في {len(ufont_paths)} ملف خط (.ufont)"

            mod_rel = f"{paks_dir}/~mods/{_MOD_PAK_NAME}"
            mod_full = os.path.join(game_dir, *mod_rel.split("/"))
            write_ue_pak_v7(mod_full, pak_payloads, mount_point=mount_point)
            modified.append(mod_rel)
            note_ar = (
                f"تم إنشاء ملف باتش مستقل داخل {mod_rel}{font_note} دون تعديل ملفات اللعبة الأصلية. "
                f"اختر اللغة «{eff}» من إعدادات اللعبة لرؤية الترجمة."
            )

        return {
            "modified_files": modified,
            "patched_sheets": patched_sheets,
            "patched_entries": patched_entries,
            "fallback_entries": 0,
            "font_patched": font_patched,
            "note_ar": note_ar,
        }

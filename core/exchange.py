"""Multi-format Export/Import & Smart Merge (JSON ZIP, Unified JSON, CSV, XLSX, PO)."""

from __future__ import annotations

import copy
import csv
import io
import json
import os
import re
import zipfile
from typing import Any

from openpyxl import Workbook, load_workbook
from openpyxl.styles import Alignment, Font, PatternFill

from .categorizer import filter_sheets_by_categories


def _filter_sheets(
    sheets: dict[str, list[dict[str, Any]]], selected_sheets: list[str] | None
) -> dict[str, list[dict[str, Any]]]:
    if not selected_sheets:
        return sheets
    wanted = set(selected_sheets)
    return {k: v for k, v in sheets.items() if k in wanted}


def _po_escape(text: str) -> str:
    return (
        text.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("\r", "")
        .replace("\n", "\\n")
    )


def _po_unescape(text: str) -> str:
    out: list[str] = []
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        if ch == "\\" and i + 1 < n:
            nxt = text[i + 1]
            if nxt == "n":
                out.append("\n")
            elif nxt == "r":
                out.append("\r")
            elif nxt == "t":
                out.append("\t")
            elif nxt == '"':
                out.append('"')
            elif nxt == "\\":
                out.append("\\")
            else:
                out.append(nxt)
            i += 2
        else:
            out.append(ch)
            i += 1
    return "".join(out)


def _parse_po_bytes(raw_bytes: bytes) -> list[dict[str, str]]:
    text = raw_bytes.decode("utf-8-sig", errors="replace")
    entries: list[dict[str, str]] = []
    cur: dict[str, str] = {}
    last_field: str | None = None

    def flush() -> None:
        if cur.get("msgid") is not None and (cur.get("msgid") != "" or cur.get("msgctxt")):
            entries.append(
                {
                    "msgctxt": cur.get("msgctxt", ""),
                    "msgid": cur.get("msgid", ""),
                    "msgstr": cur.get("msgstr", ""),
                }
            )

    def unquote(s: str) -> str:
        s = s.strip()
        if s.startswith('"') and s.endswith('"') and len(s) >= 2:
            return _po_unescape(s[1:-1])
        return s

    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line:
            flush()
            cur = {}
            last_field = None
            continue
        if line.startswith("#"):
            continue
        if line.startswith("msgctxt "):
            cur["msgctxt"] = unquote(line[8:])
            last_field = "msgctxt"
        elif line.startswith("msgid "):
            cur["msgid"] = unquote(line[6:])
            last_field = "msgid"
        elif line.startswith("msgstr "):
            cur["msgstr"] = unquote(line[7:])
            last_field = "msgstr"
        elif line.startswith('"') and last_field:
            cur[last_field] = cur.get(last_field, "") + unquote(line)
    flush()
    return entries


def _strip_part_suffix(sheet_name: str) -> str:
    return re.sub(r"__part_\d+$", "", sheet_name, flags=re.IGNORECASE)


def export_translations(
    sheets: dict[str, list[dict[str, Any]]],
    fmt: str,
    selected_sheets: list[str] | None = None,
    project_name: str = "game",
    chunk_size: int = 100,
    only_untranslated: bool = False,
    glossary: str = "",
    style_note: str = "",
    categories: list[str] | None = None,
) -> tuple[bytes, str, str]:
    """Export translation sheets into (bytes, filename, content_type)."""
    filtered = filter_sheets_by_categories(_filter_sheets(sheets, selected_sheets), categories)
    safe_name = "".join(c if c.isalnum() or c in "-_" else "_" for c in project_name).strip("_") or "game"
    fmt = fmt.lower().strip()

    if fmt == "chunked_zip":
        chunk_size = max(10, min(500, int(chunk_size or 100)))
        buf = io.BytesIO()
        manifest: dict[str, Any] = {
            "project": project_name,
            "format": "ai_chunked_v1",
            "chunk_size": chunk_size,
            "only_untranslated": only_untranslated,
            "chunks": [],
        }
        total_items = 0
        with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            for sheet_name, entries in sorted(filtered.items()):
                pool = [
                    e
                    for e in entries
                    if (not only_untranslated or not str(e.get("translation", "")).strip())
                ]
                if not pool:
                    continue
                for part_idx, start in enumerate(range(0, len(pool), chunk_size), start=1):
                    slice_entries = pool[start : start + chunk_size]
                    chunk_map = {e["key"]: e.get("source", "") for e in slice_entries}
                    arc_name = f"chunks/{sheet_name}__part_{part_idx:03d}.json"
                    zf.writestr(arc_name, json.dumps(chunk_map, ensure_ascii=False, indent=2))
                    manifest["chunks"].append(
                        {"file": arc_name, "sheet": sheet_name, "part": part_idx, "count": len(slice_entries)}
                    )
                    total_items += len(slice_entries)

            readme_lines = [
                f"# AI Localization Pack — {project_name}",
                "",
                "هذا الملف مقسّم إلى أجزاء صغيرة داخل مجلد `chunks/` حتى تتمكن نماذج **Gemini / ChatGPT / Grok**",
                "من ترجمة كل جزء بدقة كاملة دون اختصار أو فقدان أي مفتاح.",
                "",
                "## طريقة الاستخدام",
                "1. افتح كل ملف داخل `chunks/` (أو ارفع ملفات محددة مع هذا الملف لنموذجك).",
                "2. اطلب من النموذج ترجمة **القيم فقط (values)** إلى العربية مع الإبقاء على:",
                "   - **جميع المفاتيح (keys) مطابقة حرفياً**.",
                "   - **جميع الوسوم والمتغيرات** مثل `{0}` و `{name}` و `%s` و `<br>` و `<color=...>` كما هي.",
                "   - **عربية منطقية بدون تشكيل وبدون عكس الحروف**.",
                "3. احفظ الملفات المترجمة (سواء كملف `.json` واحد أو مجمّعة داخل `.zip`) وارفعها مباشرة إلى الاستوديو.",
                "   سيقوم الاستوديو تلقائياً بدمج كل `*_part_XXX.json` في ورقته الأصلية عبر Smart Merge.",
                "",
                "## جاهز للنسخ (Prompt)",
                "```text",
                "You are a creative video game localizer, not a literal word-for-word translator.",
                "Rewrite and adapt ONLY the JSON string VALUES in the attached file(s) into natural, expressive Arabic that sounds like real spoken dialogue in a dubbed game—capture the true meaning, emotion, humor, and context rather than translating word-for-word.",
                "Adapt idioms and reactions naturally, and keep short UI labels crisp and punchy.",
                "Keep ALL JSON keys EXACTLY unchanged. Never skip, drop, or reorder keys.",
                "Preserve ALL tags and placeholders ({0}, %s, <br>, <color=...>, etc.) identically.",
                "Output clean logical UTF-8 Arabic without tashkeel (diacritics) and without reversing letters.",
                "Return valid JSON file(s) only.",
                "```",
            ]
            if style_note.strip():
                readme_lines.extend(["", "## الأسلوب / اللهجة المطلوبة", style_note.strip()])
            if glossary.strip():
                readme_lines.extend(["", "## قاموس المصطلحات", glossary.strip()])
            readme_lines.extend(["", f"إجمالي الأسطر في الحزمة: {total_items} | عدد الأجزاء: {len(manifest['chunks'])}"])

            zf.writestr("00_README_FOR_AI.md", "\n".join(readme_lines))
            zf.writestr("_manifest.json", json.dumps(manifest, ensure_ascii=False, indent=2))
        return buf.getvalue(), f"{safe_name}_ai_chunks_{chunk_size}.zip", "application/zip"

    if fmt == "json_zip":
        buf = io.BytesIO()
        manifest: dict[str, Any] = {"project": project_name, "sheets": {}}
        with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            for sheet_name, entries in sorted(filtered.items()):
                tr_map = {e["key"]: (e.get("translation") or e.get("source", "")) for e in entries}
                src_map = {e["key"]: e.get("source", "") for e in entries}
                zf.writestr(f"{sheet_name}.json", json.dumps(tr_map, ensure_ascii=False, indent=2))
                zf.writestr(f"_source/{sheet_name}.json", json.dumps(src_map, ensure_ascii=False, indent=2))
                manifest["sheets"][sheet_name] = {
                    "count": len(entries),
                    "translated": sum(1 for e in entries if (e.get("translation") or "").strip()),
                }
            zf.writestr("_manifest.json", json.dumps(manifest, ensure_ascii=False, indent=2))
        return buf.getvalue(), f"{safe_name}_translations_json.zip", "application/zip"

    if fmt == "json_unified":
        payload = {
            "meta": {
                "project": project_name,
                "format": "studio_unified_v1",
                "sheet_count": len(filtered),
            },
            "sheets": filtered,
        }
        data = json.dumps(payload, ensure_ascii=False, indent=2).encode("utf-8")
        return data, f"{safe_name}_translations.json", "application/json; charset=utf-8"

    if fmt == "csv":
        sbuf = io.StringIO()
        writer = csv.writer(sbuf, lineterminator="\r\n")
        writer.writerow(["sheet", "key", "source", "translation", "tags", "context"])
        for sheet_name, entries in sorted(filtered.items()):
            for e in entries:
                writer.writerow(
                    [
                        sheet_name,
                        e.get("key", ""),
                        e.get("source", ""),
                        e.get("translation", ""),
                        " ".join(e.get("tags", [])),
                        e.get("context", ""),
                    ]
                )
        return sbuf.getvalue().encode("utf-8-sig"), f"{safe_name}_translations.csv", "text/csv; charset=utf-8"

    if fmt == "xlsx":
        wb = Workbook()
        ws = wb.active
        ws.title = "Translations"
        headers = ["sheet", "key", "source", "translation", "tags", "context"]
        ws.append(headers)

        header_fill = PatternFill(start_color="1E293B", end_color="1E293B", fill_type="solid")
        header_font = Font(bold=True, color="F8FAFC")
        for col_idx in range(1, len(headers) + 1):
            cell = ws.cell(row=1, column=col_idx)
            cell.fill = header_fill
            cell.font = header_font
            cell.alignment = Alignment(horizontal="center", vertical="center")

        tr_align = Alignment(horizontal="right", vertical="top", wrap_text=True, readingOrder=2)
        ltr_align = Alignment(horizontal="left", vertical="top", wrap_text=True)

        row_num = 2
        for sheet_name, entries in sorted(filtered.items()):
            for e in entries:
                ws.append(
                    [
                        sheet_name,
                        e.get("key", ""),
                        e.get("source", ""),
                        e.get("translation", ""),
                        " ".join(e.get("tags", [])),
                        e.get("context", ""),
                    ]
                )
                ws.cell(row=row_num, column=3).alignment = ltr_align
                ws.cell(row=row_num, column=4).alignment = tr_align
                row_num += 1

        ws.freeze_panes = "A2"
        widths = {"A": 18, "B": 30, "C": 46, "D": 46, "E": 22, "F": 24}
        for col, width in widths.items():
            ws.column_dimensions[col].width = width

        out = io.BytesIO()
        wb.save(out)
        return (
            out.getvalue(),
            f"{safe_name}_translations.xlsx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        )

    if fmt == "po":
        lines = [
            'msgid ""',
            'msgstr ""',
            '"Content-Type: text/plain; charset=UTF-8\\n"',
            '"Language: ar\\n"',
            f'"Project-Id-Version: {project_name}\\n"',
            "",
        ]
        for sheet_name, entries in sorted(filtered.items()):
            for e in entries:
                ctx = e.get("context", "")
                if ctx:
                    lines.append(f"#. {ctx}")
                lines.append(f'msgctxt "{_po_escape(sheet_name)}::{_po_escape(e.get("key", ""))}"')
                lines.append(f'msgid "{_po_escape(e.get("source", ""))}"')
                lines.append(f'msgstr "{_po_escape(e.get("translation", ""))}"')
                lines.append("")
        data = "\n".join(lines).encode("utf-8")
        return data, f"{safe_name}_translations.po", "text/x-gettext-translation; charset=utf-8"

    raise ValueError(f"Unsupported export format: {fmt}")


def _build_index(sheets: dict[str, list[dict[str, Any]]]) -> dict[tuple[str, str], dict[str, Any]]:
    idx: dict[tuple[str, str], dict[str, Any]] = {}
    for sheet_name, entries in sheets.items():
        for entry in entries:
            idx[(sheet_name, str(entry.get("key", "")))] = entry
    return idx


def import_translations(
    filename: str,
    raw_bytes: bytes,
    existing_sheets: dict[str, list[dict[str, Any]]],
    default_sheet: str | None = None,
) -> tuple[dict[str, list[dict[str, Any]]], dict[str, Any]]:
    """Import translations from .zip/.json/.csv/.xlsx/.po and smart-merge into existing_sheets."""
    merged = copy.deepcopy(existing_sheets)
    index = _build_index(merged)
    ext = os.path.splitext(filename.lower())[1]

    updates: list[tuple[str | None, str, str]] = []  # (sheet_name_or_None, key, value)

    if ext == ".zip":
        with zipfile.ZipFile(io.BytesIO(raw_bytes), "r") as zf:
            for info in zf.infolist():
                if info.is_dir():
                    continue
                norm = info.filename.replace("\\", "/")
                if norm.startswith("_") or "/_" in norm or not norm.lower().endswith(".json"):
                    continue
                raw_sheet = os.path.splitext(os.path.basename(norm))[0]
                sheet_name = _strip_part_suffix(raw_sheet)
                data = json.loads(zf.read(info.filename).decode("utf-8-sig"))
                if isinstance(data, dict):
                    for k, v in data.items():
                        if isinstance(v, str):
                            updates.append((sheet_name, str(k), v))
                        elif isinstance(v, dict) and "translation" in v:
                            updates.append((sheet_name, str(k), str(v["translation"])))
                elif isinstance(data, list):
                    for item in data:
                        if isinstance(item, dict) and "key" in item:
                            updates.append((sheet_name, str(item["key"]), str(item.get("translation", ""))))

    elif ext == ".json":
        data = json.loads(raw_bytes.decode("utf-8-sig"))
        if isinstance(data, dict) and "sheets" in data and isinstance(data["sheets"], dict):
            for sheet_name, entries in data["sheets"].items():
                if isinstance(entries, list):
                    for item in entries:
                        if isinstance(item, dict) and "key" in item:
                            updates.append((sheet_name, str(item["key"]), str(item.get("translation", ""))))
                elif isinstance(entries, dict):
                    for k, v in entries.items():
                        updates.append((sheet_name, str(k), str(v)))
        elif isinstance(data, dict):
            raw_stem = os.path.splitext(os.path.basename(filename))[0]
            stripped_stem = _strip_part_suffix(raw_stem)
            inferred_sheet = stripped_stem if stripped_stem in merged else (default_sheet or stripped_stem)
            if inferred_sheet not in merged and len(merged) == 1:
                inferred_sheet = next(iter(merged))
            for k, v in data.items():
                if isinstance(v, str):
                    updates.append((inferred_sheet if inferred_sheet in merged else None, str(k), v))
                elif isinstance(v, dict) and "translation" in v:
                    updates.append((inferred_sheet if inferred_sheet in merged else None, str(k), str(v["translation"])))

    elif ext == ".csv":
        text = raw_bytes.decode("utf-8-sig", errors="replace")
        reader = csv.DictReader(io.StringIO(text))
        for row in reader:
            sheet_name = (row.get("sheet") or "").strip() or default_sheet
            key = (row.get("key") or "").strip()
            tr = row.get("translation")
            if key and tr is not None:
                updates.append((sheet_name or None, key, tr))

    elif ext == ".xlsx":
        wb = load_workbook(io.BytesIO(raw_bytes), data_only=True)
        ws = wb.active
        rows = list(ws.iter_rows(values_only=True))
        if rows:
            headers = [str(h or "").strip().lower() for h in rows[0]]
            col_sheet = headers.index("sheet") if "sheet" in headers else None
            col_key = headers.index("key") if "key" in headers else None
            col_tr = headers.index("translation") if "translation" in headers else None
            if col_key is not None and col_tr is not None:
                for row in rows[1:]:
                    if col_key >= len(row) or col_tr >= len(row):
                        continue
                    sheet_name = (
                        str(row[col_sheet]).strip()
                        if (col_sheet is not None and col_sheet < len(row) and row[col_sheet] is not None)
                        else default_sheet
                    )
                    key = str(row[col_key]).strip() if row[col_key] is not None else ""
                    tr = "" if row[col_tr] is None else str(row[col_tr])
                    if key:
                        updates.append((sheet_name or None, key, tr))

    elif ext == ".po":
        po_entries = _parse_po_bytes(raw_bytes)
        for item in po_entries:
            ctx = item.get("msgctxt", "")
            msgstr = item.get("msgstr", "")
            if "::" in ctx:
                s, k = ctx.split("::", 1)
                updates.append((s, k, msgstr))
            elif ctx:
                updates.append((default_sheet, ctx, msgstr))
    else:
        raise ValueError(f"صيغة ملف غير مدعومة للاستيراد: {ext or filename}")

    # Build key-only fallback map for flat JSON imports
    by_key: dict[str, list[dict[str, Any]]] = {}
    for (_, k), entry in index.items():
        by_key.setdefault(k, []).append(entry)

    updated = 0
    unchanged = 0
    unmatched = 0
    skipped_empty = 0

    for sheet_name, key, value in updates:
        target: dict[str, Any] | None = None
        if sheet_name is not None:
            target = index.get((sheet_name, key))
        if target is None and sheet_name is None:
            matches = by_key.get(key, [])
            if len(matches) == 1:
                target = matches[0]

        if target is None:
            unmatched += 1
            continue

        if not value.strip():
            skipped_empty += 1
            continue

        if target.get("translation", "") == value:
            unchanged += 1
        else:
            target["translation"] = value
            updated += 1

    stats = {
        "filename": filename,
        "format": ext.lstrip("."),
        "total_in_file": len(updates),
        "updated": updated,
        "unchanged": unchanged,
        "skipped_empty": skipped_empty,
        "unmatched_keys": unmatched,
    }
    return merged, stats

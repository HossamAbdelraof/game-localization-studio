"""Local HTTP server for Game Localization Studio (Python 3.13 stdlib + openpyxl)."""

from __future__ import annotations

import argparse
import base64
import json
import mimetypes
import os
import sys
import traceback
import urllib.parse
import webbrowser
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

STUDIO_DIR = os.path.dirname(os.path.abspath(__file__))
if STUDIO_DIR not in sys.path:
    sys.path.insert(0, STUDIO_DIR)

from adapters import get_adapter
from core.ai_translator import BatchTranslationManager, STYLE_PRESETS
from core.localization_agent import LocalizationAgentManager
from core.arabic_shaper import process_arabic_text
from core.categorizer import classify_entry, clear_categories_translations, summarize_categories
from core.engine_registry import get_engine, list_engines
from core.exchange import export_translations, import_translations
from core.font_engine import (
    generate_sdf_atlas,
    list_fonts,
    render_atlas_png,
    render_sdf_preview_png,
    render_ttf_preview_png,
    resolve_font_path,
    save_uploaded_font,
)
from core.models import ScanResult
from core.project_store import ProjectStore
from core.providers import PROVIDER_TEMPLATES, ProviderStore, StudioSettingsStore, discover_models
from core.scanner import discover_installed_games, scan_game_folder
from core.validator import validate_sheets

WEB_DIR = os.path.join(STUDIO_DIR, "web")
WORKSPACES_DIR = os.path.join(STUDIO_DIR, "workspaces")
FONTS_DIR = os.path.join(STUDIO_DIR, "fonts")
STORE = ProjectStore(WORKSPACES_DIR)
PROVIDER_STORE = ProviderStore(WORKSPACES_DIR)
SETTINGS_STORE = StudioSettingsStore(WORKSPACES_DIR)
AI_MANAGER = BatchTranslationManager(STORE)
AGENT_MANAGER = LocalizationAgentManager(STORE)


def _pick_folder_dialog() -> str:
    """Open native Windows folder picker dialog via tkinter."""
    import tkinter as tk
    from tkinter import filedialog

    root = tk.Tk()
    root.withdraw()
    root.attributes("-topmost", True)
    try:
        folder = filedialog.askdirectory(title="اختر مجلد اللعبة")
        return folder or ""
    finally:
        root.destroy()


def _json_bytes(payload: Any) -> bytes:
    return json.dumps(payload, ensure_ascii=False, indent=2).encode("utf-8")


class StudioHandler(BaseHTTPRequestHandler):
    server_version = "GameLocalizationStudio/0.1"

    def log_message(self, format: str, *args: Any) -> None:
        # Keep console quiet for static assets; log API calls succinctly.
        if self.path.startswith("/api/"):
            super().log_message(format, *args)

    def _send_json(self, payload: Any, status: int = 200) -> None:
        data = _json_bytes(payload)
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def _send_error_json(self, message: str, status: int = 400) -> None:
        self._send_json({"error": message}, status=status)

    def _read_json(self) -> dict[str, Any]:
        length = int(self.headers.get("Content-Length", "0") or 0)
        if length <= 0:
            return {}
        raw = self.rfile.read(length)
        return json.loads(raw.decode("utf-8"))

    def _read_raw(self) -> bytes:
        length = int(self.headers.get("Content-Length", "0") or 0)
        if length <= 0:
            return b""
        return self.rfile.read(length)

    def _serve_static(self, rel_path: str) -> None:
        clean = rel_path.lstrip("/").replace("\\", "/")
        if not clean or clean == "index.html":
            clean = "index.html"
        target = os.path.normpath(os.path.join(WEB_DIR, clean))
        web_root = os.path.normpath(WEB_DIR)
        if not target.startswith(web_root + os.sep) and target != os.path.join(web_root, "index.html"):
            self._send_error_json("Access denied", status=403)
            return
        if not os.path.isfile(target):
            self._send_error_json("Not found", status=404)
            return
        mime, _ = mimetypes.guess_type(target)
        if target.endswith(".js"):
            mime = "application/javascript; charset=utf-8"
        elif target.endswith(".css"):
            mime = "text/css; charset=utf-8"
        elif target.endswith(".html"):
            mime = "text/html; charset=utf-8"
        data = open(target, "rb").read()
        self.send_response(HTTPStatus.OK)
        self.send_header("Content-Type", mime or "application/octet-stream")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def _enrich_project(self, project: dict[str, Any]) -> dict[str, Any]:
        out = dict(project)
        engine_id = project.get("scan", {}).get("engine_id", "custom")
        out["engine_info"] = get_engine(engine_id).to_dict()
        return out

    def do_GET(self) -> None:
        try:
            parsed = urllib.parse.urlparse(self.path)
            path = parsed.path
            qs = urllib.parse.parse_qs(parsed.query)

            if path == "/" or path == "/index.html":
                self._serve_static("index.html")
                return
            if path.startswith("/static/"):
                self._serve_static(path[len("/static/") :])
                return

            if path == "/api/engines":
                self._send_json({"engines": [e.to_dict() for e in list_engines()]})
                return

            if path == "/api/fonts":
                self._send_json({"fonts": list_fonts(FONTS_DIR)})
                return

            if path == "/api/providers":
                self._send_json(
                    {
                        "templates": PROVIDER_TEMPLATES,
                        "providers": PROVIDER_STORE.list_providers(masked=True),
                        "styles": [
                            {"id": k, "label_ar": v["label_ar"]} for k, v in STYLE_PRESETS.items()
                        ],
                    }
                )
                return

            if path == "/api/settings":
                self._send_json({"settings": SETTINGS_STORE.load()})
                return

            if path == "/api/discover":
                self._send_json({"games": discover_installed_games()})
                return

            if path == "/api/projects":
                projects = [self._enrich_project(p) for p in STORE.list_projects()]
                self._send_json({"projects": projects})
                return

            if path.startswith("/api/projects/"):
                parts = [urllib.parse.unquote(p) for p in path[len("/api/projects/") :].split("/") if p]
                if len(parts) == 1:
                    proj = STORE.load_project(parts[0])
                    self._send_json({"project": self._enrich_project(proj)})
                    return
                if len(parts) == 2 and parts[1] == "categories":
                    project_id = parts[0]
                    sheets = STORE.load_sheets(project_id)
                    self._send_json({"categories": summarize_categories(sheets)})
                    return
                if len(parts) == 3 and parts[1] == "ai-translate" and parts[2] == "status":
                    project_id = parts[0]
                    status = AI_MANAGER.get_status(project_id)
                    proj = STORE.load_project(project_id)
                    sheets = STORE.load_sheets(project_id)
                    self._send_json(
                        {
                            "status": status,
                            "sheet_summary": proj.get("sheet_summary", []),
                            "categories": summarize_categories(sheets) if sheets else [],
                        }
                    )
                    return
                if len(parts) == 3 and parts[1] == "agent" and parts[2] == "status":
                    project_id = parts[0]
                    status = AGENT_MANAGER.get_status(project_id)
                    proj = STORE.load_project(project_id)
                    sheets = STORE.load_sheets(project_id)
                    self._send_json(
                        {
                            "status": status,
                            "sheet_summary": proj.get("sheet_summary", []),
                            "categories": summarize_categories(sheets) if sheets else [],
                        }
                    )
                    return
                if len(parts) == 3 and parts[1] == "agent" and parts[2] == "defects":
                    project_id = parts[0]
                    cats_raw = (qs.get("categories", [""])[0] or "").strip()
                    wanted_cats = [c.strip() for c in cats_raw.split(",") if c.strip()] if cats_raw else None
                    self._send_json(AGENT_MANAGER.scan_defective_entries(project_id, categories=wanted_cats))
                    return
                if len(parts) == 3 and parts[1] == "agent" and parts[2] == "inspector":
                    project_id = parts[0]
                    style_p = (qs.get("style_preset", ["natural_ar"])[0] or "natural_ar").strip()
                    tgt_lang = (qs.get("target_language", ["Arabic"])[0] or "Arabic").strip()
                    self._send_json(AGENT_MANAGER.get_agent_inspector(project_id, style_preset=style_p, target_language=tgt_lang))
                    return
                if len(parts) == 3 and parts[1] == "sheets":
                    project_id, _, sheet_name = parts
                    sheets = STORE.load_sheets(project_id)
                    if sheet_name not in sheets:
                        self._send_error_json(f"الورقة غير موجودة: {sheet_name}", status=404)
                        return
                    entries = sheets[sheet_name]
                    q = (qs.get("q", [""])[0] or "").strip().lower()
                    mode = (qs.get("mode", [""])[0] or "").strip().lower()
                    only_untranslated = qs.get("untranslated", ["0"])[0] == "1"
                    if not mode:
                        mode = "untranslated" if only_untranslated else "selected"

                    cats_raw = (qs.get("categories", [""])[0] or "").strip()
                    wanted_cats = {c.strip() for c in cats_raw.split(",") if c.strip()} if cats_raw else set()

                    if mode != "all" and wanted_cats:
                        entries = [
                            e
                            for e in entries
                            if classify_entry(
                                sheet_name,
                                str(e.get("key", "")),
                                str(e.get("source", "")),
                                str(e.get("context", "")),
                            )
                            in wanted_cats
                        ]
                    if mode == "translated":
                        entries = [e for e in entries if str(e.get("translation", "")).strip()]
                    elif mode == "untranslated":
                        entries = [e for e in entries if not str(e.get("translation", "")).strip()]

                    if q:
                        entries = [
                            e
                            for e in entries
                            if q in str(e.get("key", "")).lower()
                            or q in str(e.get("source", "")).lower()
                            or q in str(e.get("translation", "")).lower()
                        ]
                    offset = max(0, int(qs.get("offset", ["0"])[0]))
                    limit = max(1, min(500, int(qs.get("limit", ["100"])[0])))
                    self._send_json(
                        {
                            "sheet": sheet_name,
                            "mode": mode,
                            "total": len(entries),
                            "offset": offset,
                            "limit": limit,
                            "entries": entries[offset : offset + limit],
                        }
                    )
                    return

            self._send_error_json("Endpoint not found", status=404)
        except FileNotFoundError as exc:
            self._send_error_json(str(exc), status=404)
        except Exception as exc:
            traceback.print_exc()
            self._send_error_json(str(exc), status=500)

    def do_DELETE(self) -> None:
        try:
            parsed = urllib.parse.urlparse(self.path)
            path = parsed.path
            if path.startswith("/api/providers/"):
                pid = urllib.parse.unquote(path[len("/api/providers/") :]).strip("/")
                deleted = PROVIDER_STORE.delete_provider(pid)
                if not deleted:
                    self._send_error_json("المورّد غير موجود.", status=404)
                    return
                self._send_json({"ok": True, "providers": PROVIDER_STORE.list_providers(masked=True)})
                return
            self._send_error_json("Endpoint not found", status=404)
        except Exception as exc:
            traceback.print_exc()
            self._send_error_json(str(exc), status=500)

    def do_POST(self) -> None:
        try:
            parsed = urllib.parse.urlparse(self.path)
            path = parsed.path

            if path == "/api/browse-folder":
                folder = _pick_folder_dialog()
                self._send_json({"path": folder})
                return

            if path == "/api/providers":
                body = self._read_json()
                saved = PROVIDER_STORE.save_provider(body)
                self._send_json({"provider": saved, "providers": PROVIDER_STORE.list_providers(masked=True)})
                return

            if path == "/api/settings":
                body = self._read_json()
                saved = SETTINGS_STORE.save(body)
                self._send_json({"settings": saved})
                return

            if path == "/api/providers/discover-models":
                body = self._read_json()
                pid = str(body.get("provider_id") or "").strip()
                base_url = str(body.get("base_url") or "").strip()
                api_key = str(body.get("api_key") or "").strip()
                if pid:
                    prov = PROVIDER_STORE.get_provider(pid)
                    if prov:
                        if not base_url:
                            base_url = str(prov.get("base_url") or "")
                        if not api_key:
                            api_key = str(prov.get("api_key") or "")
                models = discover_models(base_url, api_key=api_key)
                self._send_json({"models": models, "count": len(models)})
                return

            if path == "/api/fonts/upload":
                raw_name = self.headers.get("X-Filename", "font.ttf")
                filename = urllib.parse.unquote(raw_name)
                raw_bytes = self._read_raw()
                font_entry = save_uploaded_font(FONTS_DIR, filename, raw_bytes)
                self._send_json({"font": font_entry, "fonts": list_fonts(FONTS_DIR)})
                return

            if path == "/api/fonts/preview":
                body = self._read_json()
                font_id = str(body.get("font_id", "")).strip()
                mode = str(body.get("mode", "ttf")).strip().lower()
                text = str(body.get("text", "أهلاً بك في استوديو تعريب الألعاب!\nلا تخف، الطريق واضح الآن."))
                render_size = max(48, min(104, int(body.get("render_size", 90))))
                bold_dilate = max(0.0, min(4.0, float(body.get("bold_dilate", 1.4))))
                max_chars = max(16, min(80, int(body.get("max_chars", 42))))
                enable_shaping = bool(body.get("enable_shaping", True))

                font_path = resolve_font_path(FONTS_DIR, font_id)
                if mode == "sdf":
                    atlas, glyphs, meta = generate_sdf_atlas(
                        font_path=font_path, render_size=render_size, bold_dilate_4x=bold_dilate
                    )
                    preview_png = render_sdf_preview_png(
                        atlas, glyphs, sample_text=text, max_chars=max_chars, enable_shaping=enable_shaping
                    )
                    atlas_png = render_atlas_png(atlas)
                    self._send_json(
                        {
                            "mode": "sdf",
                            "font_name": os.path.basename(font_path),
                            "preview_b64": base64.b64encode(preview_png).decode("ascii"),
                            "atlas_b64": base64.b64encode(atlas_png).decode("ascii"),
                            "glyph_count": meta["glyph_count"],
                            "packed_height": meta["packed_height"],
                            "atlas_size": meta["atlas_size"],
                        }
                    )
                else:
                    preview_png = render_ttf_preview_png(font_path, sample_text=text, max_chars=max_chars)
                    self._send_json(
                        {
                            "mode": "ttf",
                            "font_name": os.path.basename(font_path),
                            "preview_b64": base64.b64encode(preview_png).decode("ascii"),
                        }
                    )
                return

            if path == "/api/preview-arabic":
                body = self._read_json()
                text = str(body.get("text", ""))
                max_chars = int(body.get("max_chars", 38))
                enable_shaping = bool(body.get("enable_shaping", True))
                align_right = bool(body.get("align_right", False))
                line_break = str(body.get("line_break", "<br>"))
                out = process_arabic_text(
                    text,
                    max_chars=max_chars,
                    align_right=align_right,
                    line_break=line_break,
                    enable_shaping=enable_shaping,
                )
                self._send_json({"input": text, "output": out})
                return

            if path == "/api/scan":
                body = self._read_json()
                game_path = str(body.get("path", "")).strip()
                if not game_path:
                    self._send_error_json("يرجى إدخال مسار مجلد اللعبة.")
                    return
                scan = scan_game_folder(
                    game_path,
                    name=str(body.get("name", "")).strip(),
                    store=str(body.get("store", "Manual")).strip() or "Manual",
                )
                proj = STORE.create_or_load_project(scan)
                self._send_json({"project": self._enrich_project(proj)})
                return

            if path.startswith("/api/projects/"):
                parts = [urllib.parse.unquote(p) for p in path[len("/api/projects/") :].split("/") if p]
                if not parts:
                    self._send_error_json("Missing project id", status=400)
                    return
                project_id = parts[0]

                if len(parts) == 2 and parts[1] == "extract":
                    body = self._read_json()
                    proj = STORE.load_project(project_id)
                    scan = ScanResult.from_dict(proj["scan"])
                    adapter = get_adapter(scan.engine_id)
                    if adapter is None:
                        self._send_error_json("هذا المحرك غير قياسي ولا يملك محول استخراج تلقائي حالياً.")
                        return
                    source_lang = str(body.get("source_lang") or proj.get("source_lang") or "")
                    target_lang = str(body.get("target_lang") or proj.get("target_lang") or source_lang)
                    create_new = bool(body.get("create_new_lang", False))
                    new_lang_code = str(body.get("new_lang_code") or proj.get("new_lang_code") or "ar").strip()

                    sheets = adapter.extract(scan.game_path, source_lang, scan)
                    # Preserve any previous translations for matching keys
                    existing = STORE.load_sheets(project_id)
                    if existing:
                        old_map = {
                            (s, e["key"]): e.get("translation", "")
                            for s, items in existing.items()
                            for e in items
                            if str(e.get("translation", "")).strip()
                        }
                        for s, items in sheets.items():
                            for e in items:
                                prev = old_map.get((s, e["key"]))
                                if prev:
                                    e["translation"] = prev

                    proj["source_lang"] = source_lang
                    proj["target_lang"] = target_lang
                    proj["create_new_lang"] = create_new
                    proj["new_lang_code"] = new_lang_code
                    STORE.save_project(proj)
                    summary = STORE.save_sheets(project_id, sheets)
                    proj = STORE.load_project(project_id)
                    self._send_json(
                        {
                            "project": self._enrich_project(proj),
                            "sheet_summary": summary,
                            "categories": summarize_categories(sheets),
                            "sheet_count": len(summary),
                            "entry_count": sum(s["count"] for s in summary),
                        }
                    )
                    return

                if len(parts) == 3 and parts[1] == "categories" and parts[2] == "clear":
                    body = self._read_json()
                    cats = body.get("categories") or []
                    if not cats:
                        self._send_error_json("يرجى تحديد فئة واحدة على الأقل لمسح ترجمتها.")
                        return
                    sheets = STORE.load_sheets(project_id)
                    if not sheets:
                        self._send_error_json("لا توجد نصوص مستخرجة لهذا المشروع.")
                        return
                    cleared = clear_categories_translations(sheets, cats)
                    summary = STORE.save_sheets(project_id, sheets)
                    # Also clear pending agent questions tied to cleared categories + stale WAL
                    AGENT_MANAGER._clear_wal(project_id)
                    cats_set = {str(c).strip() for c in cats}
                    removed_qs = [0]

                    def _drop_qs(st: dict[str, Any]) -> None:
                        kept = []
                        for q in st.get("pending_questions", []):
                            if q.get("reason_code") == "CHARACTER_GENDER":
                                if "dialogue" in cats_set:
                                    removed_qs[0] += 1
                                    continue
                                kept.append(q)
                                continue
                            q_cat = classify_entry(
                                str(q.get("sheet", "")),
                                str(q.get("key", "")),
                                str(q.get("source", "")),
                                str(q.get("context", "")),
                            )
                            if q_cat in cats_set:
                                removed_qs[0] += 1
                                continue
                            kept.append(q)
                        st["pending_questions"] = kept

                    AGENT_MANAGER.update_agent_state(project_id, _drop_qs)
                    self._send_json(
                        {
                            "cleared": cleared,
                            "questions_cleared": removed_qs[0],
                            "sheet_summary": summary,
                            "categories": summarize_categories(sheets),
                        }
                    )
                    return

                if len(parts) == 2 and parts[1] == "settings":
                    body = self._read_json()
                    proj = STORE.load_project(project_id)
                    for field in ("source_lang", "target_lang", "create_new_lang", "new_lang_code"):
                        if field in body:
                            proj[field] = body[field]
                    STORE.save_project(proj)
                    self._send_json({"project": self._enrich_project(proj)})
                    return

                if len(parts) == 4 and parts[1] == "sheets" and parts[3] == "entry":
                    sheet_name = parts[2]
                    body = self._read_json()
                    key = str(body.get("key", ""))
                    tr = str(body.get("translation", ""))
                    sheets = STORE.load_sheets(project_id)
                    if sheet_name not in sheets:
                        self._send_error_json(f"الورقة غير موجودة: {sheet_name}", status=404)
                        return
                    found = False
                    for e in sheets[sheet_name]:
                        if e["key"] == key:
                            e["translation"] = tr
                            found = True
                            break
                    if not found:
                        self._send_error_json(f"المفتاح غير موجود: {key}", status=404)
                        return
                    summary = STORE.save_sheets(project_id, sheets)
                    self._send_json({"ok": True, "sheet_summary": summary})
                    return

                if len(parts) == 2 and parts[1] == "export":
                    body = self._read_json()
                    proj = STORE.load_project(project_id)
                    sheets = STORE.load_sheets(project_id)
                    if not sheets:
                        self._send_error_json("لا توجد نصوص مستخرجة للتصدير بعد.")
                        return
                    fmt = str(body.get("format", "json_zip"))
                    selected = body.get("sheets") or None
                    data, filename, content_type = export_translations(
                        sheets,
                        fmt=fmt,
                        selected_sheets=selected,
                        project_name=proj["game_name"],
                        chunk_size=int(body.get("chunk_size", 100) or 100),
                        only_untranslated=bool(body.get("only_untranslated", False)),
                        glossary=str(body.get("glossary", "")),
                        style_note=str(body.get("style_note", "")),
                        categories=body.get("categories") or None,
                    )
                    quoted_name = urllib.parse.quote(filename)
                    self.send_response(HTTPStatus.OK)
                    self.send_header("Content-Type", content_type)
                    self.send_header("Content-Disposition", f"attachment; filename=\"{filename}\"; filename*=UTF-8''{quoted_name}")
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                    return

                if len(parts) == 2 and parts[1] == "import":
                    raw_name = self.headers.get("X-Filename", "import.json")
                    filename = urllib.parse.unquote(raw_name)
                    default_sheet = urllib.parse.unquote(self.headers.get("X-Default-Sheet", "")).strip() or None
                    raw_bytes = self._read_raw()
                    if not raw_bytes:
                        self._send_error_json("الملف المرفوع فارغ.")
                        return
                    existing = STORE.load_sheets(project_id)
                    if not existing:
                        self._send_error_json("استخرج نصوص اللعبة أولاً قبل استيراد الترجمة.")
                        return
                    merged, import_stats = import_translations(filename, raw_bytes, existing, default_sheet=default_sheet)
                    summary = STORE.save_sheets(project_id, merged)
                    validation = validate_sheets(merged)
                    self._send_json(
                        {
                            "import_stats": import_stats,
                            "sheet_summary": summary,
                            "categories": summarize_categories(merged),
                            "validation": validation,
                        }
                    )
                    return

                if len(parts) == 3 and parts[1] == "ai-translate" and parts[2] == "start":
                    body = self._read_json()
                    pid = str(body.get("provider_id") or "").strip()
                    prov = PROVIDER_STORE.get_provider(pid) if pid else None
                    base_url = str(body.get("base_url") or (prov.get("base_url") if prov else "") or "").strip()
                    api_key = str(body.get("api_key") or (prov.get("api_key") if prov else "") or "").strip()
                    model = str(body.get("model") or (prov.get("model") if prov else "") or "").strip()
                    if not base_url:
                        self._send_error_json("يرجى اختيار مورّد نماذج أو إدخال Base URL.")
                        return
                    cur_settings = SETTINGS_STORE.load()
                    default_workers = int(cur_settings.get("default_workers", 1) or 1)
                    workers = int(body.get("workers", default_workers) or default_workers)
                    status = AI_MANAGER.start(
                        project_id=project_id,
                        base_url=base_url,
                        api_key=api_key,
                        model=model,
                        selected_sheets=body.get("sheets") or None,
                        batch_size=int(body.get("batch_size", cur_settings.get("default_batch_size", 30)) or 30),
                        max_entries=int(body.get("max_entries", 0) or 0),
                        deduplicate=bool(body.get("deduplicate", True)),
                        style_preset=str(body.get("style_preset", "natural_ar")),
                        custom_instructions=str(body.get("custom_instructions", "")),
                        glossary=str(body.get("glossary", "")),
                        workers=workers,
                        skip_non_translatable=bool(
                            body.get("skip_non_translatable", cur_settings.get("default_skip_non_translatable", True))
                        ),
                        disable_thinking=bool(
                            body.get("disable_thinking", cur_settings.get("default_disable_thinking", False))
                        ),
                        categories=body.get("categories") or None,
                    )
                    self._send_json({"status": status})
                    return

                if len(parts) == 3 and parts[1] == "ai-translate" and parts[2] == "control":
                    body = self._read_json()
                    action = str(body.get("action") or "").strip()
                    status = AI_MANAGER.control(project_id, action)
                    self._send_json({"status": status})
                    return

                if len(parts) == 3 and parts[1] == "agent" and parts[2] == "start":
                    body = self._read_json()
                    pid = str(body.get("provider_id") or "").strip()
                    prov = PROVIDER_STORE.get_provider(pid) if pid else None
                    base_url = str(body.get("base_url") or (prov.get("base_url") if prov else "") or "").strip()
                    api_key = str(body.get("api_key") or (prov.get("api_key") if prov else "") or "").strip()
                    model = str(body.get("model") or (prov.get("model") if prov else "") or "").strip()
                    if not base_url:
                        self._send_error_json("يرجى اختيار مورّد نماذج أو إدخال Base URL.")
                        return
                    cur_settings = SETTINGS_STORE.load()
                    status = AGENT_MANAGER.start(
                        project_id=project_id,
                        base_url=base_url,
                        api_key=api_key,
                        model=model,
                        mode=str(body.get("mode", "untranslated")),
                        scene_batch_size=int(body.get("scene_batch_size", 12) or 12),
                        max_entries=int(body.get("max_entries", 0) or 0),
                        style_preset=str(body.get("style_preset", "natural_ar")),
                        context_notes=str(body.get("context_notes", "")),
                        glossary=str(body.get("glossary", "")),
                        categories=body.get("categories") or None,
                        disable_thinking=bool(
                            body.get("disable_thinking", cur_settings.get("default_disable_thinking", False))
                        ),
                        target_language=str(body.get("target_language", "Arabic") or "Arabic"),
                        workers=int(body.get("workers", 4) or 4),
                    )
                    self._send_json({"status": status})
                    return

                if len(parts) == 3 and parts[1] == "agent" and parts[2] == "control":
                    body = self._read_json()
                    action = str(body.get("action") or "").strip()
                    status = AGENT_MANAGER.control(project_id, action)
                    self._send_json({"status": status})
                    return

                if len(parts) == 3 and parts[1] == "agent" and parts[2] == "discover-characters":
                    body = self._read_json()
                    pid = str(body.get("provider_id") or "").strip()
                    prov = PROVIDER_STORE.get_provider(pid) if pid else None
                    base_url = str(body.get("base_url") or (prov.get("base_url") if prov else "") or "").strip()
                    api_key = str(body.get("api_key") or (prov.get("api_key") if prov else "") or "").strip()
                    model = str(body.get("model") or (prov.get("model") if prov else "") or "").strip()
                    if not base_url:
                        self._send_error_json("يرجى اختيار مورّد نماذج أو إدخال Base URL.")
                        return
                    cur_settings = SETTINGS_STORE.load()
                    res = AGENT_MANAGER.discover_game_profile(
                        project_id=project_id,
                        base_url=base_url,
                        api_key=api_key,
                        model=model,
                        use_web_lookup=bool(body.get("use_web_lookup", True)),
                        disable_thinking=bool(
                            body.get("disable_thinking", cur_settings.get("default_disable_thinking", False))
                        ),
                        categories=body.get("categories") or None,
                    )
                    self._send_json(res)
                    return

                if len(parts) == 4 and parts[1] == "agent" and parts[2] == "questions" and parts[3] == "answer":
                    body = self._read_json()
                    qid = str(body.get("question_id") or "").strip()
                    tr_val = str(body.get("translation") or "")
                    dismiss = bool(body.get("dismiss", False))
                    res = AGENT_MANAGER.answer_question(project_id, qid, tr_val, dismiss=dismiss)
                    proj = STORE.load_project(project_id)
                    sheets = STORE.load_sheets(project_id)
                    res["sheet_summary"] = proj.get("sheet_summary", [])
                    res["categories"] = summarize_categories(sheets) if sheets else []
                    self._send_json(res)
                    return

                if len(parts) == 4 and parts[1] == "agent" and parts[2] == "questions" and parts[3] == "clear":
                    removed = [0]

                    def _wipe_qs(st: dict[str, Any]) -> None:
                        removed[0] = len(st.get("pending_questions", []))
                        st["pending_questions"] = []

                    AGENT_MANAGER.update_agent_state(project_id, _wipe_qs)
                    self._send_json({"ok": True, "cleared": removed[0], "pending_questions": []})
                    return

                if len(parts) == 2 and parts[1] == "validate":
                    body = self._read_json()
                    sheets = STORE.load_sheets(project_id)
                    if not sheets:
                        self._send_error_json("لا توجد نصوص مستخرجة للفحص بعد.")
                        return
                    res = validate_sheets(
                        sheets,
                        check_tashkeel=bool(body.get("check_tashkeel", True)),
                        max_chars_warn=int(body.get("max_chars_warn", 0)),
                    )
                    self._send_json(res)
                    return

                if len(parts) == 2 and parts[1] == "preview-arabic":
                    body = self._read_json()
                    text = str(body.get("text", ""))
                    max_chars = int(body.get("max_chars", 38))
                    enable_shaping = bool(body.get("enable_shaping", True))
                    align_right = bool(body.get("align_right", False))
                    line_break = str(body.get("line_break", "<br>"))
                    out = process_arabic_text(
                        text,
                        max_chars=max_chars,
                        align_right=align_right,
                        line_break=line_break,
                        enable_shaping=enable_shaping,
                    )
                    self._send_json({"input": text, "output": out})
                    return

                if len(parts) == 2 and parts[1] == "patch":
                    body = self._read_json()
                    proj = STORE.load_project(project_id)
                    scan = ScanResult.from_dict(proj["scan"])
                    adapter = get_adapter(scan.engine_id)
                    if adapter is None:
                        self._send_error_json("هذا المحرك غير مدعوم للحقن التلقائي.")
                        return
                    sheets = STORE.load_sheets(project_id)
                    if not sheets:
                        self._send_error_json("لا توجد نصوص مستخرجة للحقن.")
                        return

                    source_lang = str(body.get("source_lang") or proj.get("source_lang") or "")
                    target_lang = str(body.get("target_lang") or proj.get("target_lang") or source_lang)
                    create_new = bool(body.get("create_new_lang", proj.get("create_new_lang", False)))
                    new_lang_code = str(body.get("new_lang_code") or proj.get("new_lang_code") or "ar").strip()
                    patch_font = bool(body.get("patch_font", False))
                    font_id = str(body.get("font_id", "")).strip()
                    font_path = resolve_font_path(FONTS_DIR, font_id) if patch_font else ""

                    options = {
                        "sheets": body.get("sheets") or [],
                        "enable_shaping": bool(body.get("enable_shaping", get_engine(scan.engine_id).default_shaping_required)),
                        "max_chars": int(body.get("max_chars", 38)),
                        "align_right": bool(body.get("align_right", False)),
                        "smoke_test": bool(body.get("smoke_test", False)),
                        "patch_font": patch_font,
                        "font_path": font_path,
                        "font_render_size": max(48, min(104, int(body.get("font_render_size", 90)))),
                        "font_bold_dilate": max(0.0, min(4.0, float(body.get("font_bold_dilate", 1.4)))),
                    }
                    if options["smoke_test"] and not options["sheets"]:
                        first_translated = next(
                            (s for s, items in sorted(sheets.items()) if any(str(e.get("translation", "")).strip() for e in items)),
                            None,
                        )
                        if first_translated:
                            options["sheets"] = [first_translated]

                    target_files = adapter.get_target_files(
                        scan.game_path,
                        target_lang,
                        create_new,
                        new_lang_code,
                        scan,
                        patch_font=patch_font,
                        font_path=font_path,
                    )
                    backup_info = STORE.ensure_backup(project_id, scan.game_path, target_files)

                    patch_result = adapter.patch(
                        scan.game_path,
                        source_lang,
                        target_lang,
                        create_new,
                        new_lang_code,
                        sheets,
                        options,
                        scan,
                    )
                    proj = STORE.load_project(project_id)
                    proj["last_patch"] = patch_result
                    proj["source_lang"] = source_lang
                    proj["target_lang"] = target_lang
                    proj["create_new_lang"] = create_new
                    proj["new_lang_code"] = new_lang_code
                    STORE.save_project(proj)
                    self._send_json(
                        {
                            "patch": patch_result,
                            "backup": backup_info,
                            "project": self._enrich_project(proj),
                        }
                    )
                    return

                if len(parts) == 2 and parts[1] == "restore":
                    result = STORE.restore_backup(project_id)
                    self._send_json({"restore": result})
                    return

            self._send_error_json("Endpoint not found", status=404)
        except FileNotFoundError as exc:
            self._send_error_json(str(exc), status=404)
        except ValueError as exc:
            self._send_error_json(str(exc), status=400)
        except Exception as exc:
            traceback.print_exc()
            self._send_error_json(str(exc), status=500)


def create_server(host: str = "127.0.0.1", port: int = 8765) -> ThreadingHTTPServer:
    return ThreadingHTTPServer((host, port), StudioHandler)


def main() -> None:
    parser = argparse.ArgumentParser(description="Game Localization Studio Server")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--no-browser", action="store_true")
    args = parser.parse_args()

    server = create_server(args.host, args.port)
    url = f"http://{args.host}:{server.server_address[1]}"
    print(f"Game Localization Studio running at {url}")
    if not args.no_browser:
        webbrowser.open(url)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print("\nShutting down...")
    finally:
        server.server_close()


if __name__ == "__main__":
    main()

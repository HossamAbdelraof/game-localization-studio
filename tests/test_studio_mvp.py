"""Comprehensive unittest suite for Game Localization Studio MVP."""

from __future__ import annotations

import hashlib
import io
import json
import os
import struct
import sys
import tempfile
import threading
import time
import unittest
import urllib.parse
import urllib.request
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

STUDIO_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if STUDIO_DIR not in sys.path:
    sys.path.insert(0, STUDIO_DIR)

import app as studio_app
from adapters import scan_directory
from adapters.godot_adapter import GodotAdapter
from adapters.loose_text_adapter import LooseTextAdapter
from adapters.renpy_adapter import RenPyAdapter
from adapters.rpgmaker_adapter import RPGMakerAdapter
from adapters.unity_adapter import UnityAdapter
from adapters.unreal_adapter import LOCRES_MAGIC, LocResFile, UnrealAdapter
from core.ai_translator import BatchTranslationManager, _build_system_prompt
from core.localization_agent import (
    LocalizationAgentManager,
    _detect_speaker_hint,
    _extract_ask,
    _parse_block_response,
    _scene_prefix,
)
from core.categorizer import (
    classify_entry,
    clear_categories_translations,
    filter_sheets_by_categories,
    summarize_categories,
)
from core.text_compact import (
    _clean_single_line_response,
    check_translation_quality,
    filter_glossary_for_batch,
    is_translatable,
    natural_sort_key,
    parse_numbered_response,
    prepare_for_llm,
    restore_from_llm,
)
from core.arabic_shaper import process_arabic_text, shape_arabic
from core.engine_registry import list_engines
from core.exchange import export_translations, import_translations
from core.font_engine import (
    generate_sdf_atlas,
    list_fonts,
    patch_unity_tmp_bundle,
    render_sdf_preview_png,
    render_ttf_preview_png,
    resolve_font_path,
)
from core.project_store import ProjectStore
from core.providers import PROVIDER_TEMPLATES, ProviderStore, StudioSettingsStore, discover_models
from core.ue_pak import UEPakReader, write_ue_pak_v7
from core.unity_io import SerializedFileV22, UnityFSBundle
from core.validator import validate_sheets


def _fstr(text: str, force_utf16: bool = False) -> bytes:
    if text == "":
        return struct.pack("<i", 0)
    if force_utf16 or not all(ord(c) < 128 for c in text):
        enc = (text + "\x00").encode("utf-16-le")
        return struct.pack("<i", -(len(enc) // 2)) + enc
    enc = (text + "\x00").encode("ascii")
    return struct.pack("<i", len(enc)) + enc


def _build_locres_v3(entries: list[tuple[str, str, str]]) -> bytes:
    """Build a valid binary UE4/UE5 .locres v3 fixture."""
    by_ns: dict[str, list[tuple[str, int]]] = {}
    strings: list[str] = []
    for ns, key, text in entries:
        idx = len(strings)
        strings.append(text)
        by_ns.setdefault(ns, []).append((key, idx))

    body = bytearray()
    body.extend(struct.pack("<II", len(entries), len(by_ns)))
    for ns, items in by_ns.items():
        body.extend(struct.pack("<I", 0x11111111))
        body.extend(_fstr(ns))
        body.extend(struct.pack("<I", len(items)))
        for key, str_idx in items:
            body.extend(struct.pack("<I", 0x22222222))
            body.extend(_fstr(key))
            body.extend(struct.pack("<I", 0x33333333))
            body.extend(struct.pack("<i", str_idx))

    header_len = 16 + 1 + 8
    str_arr_offset = header_len + len(body)
    header = LOCRES_MAGIC + bytes([3]) + struct.pack("<q", str_arr_offset)

    arr = bytearray(struct.pack("<I", len(strings)))
    for text in strings:
        arr.extend(_fstr(text))
        arr.extend(struct.pack("<i", 1))
    return bytes(header + body + arr)


def _build_gdpc_v2(file_paths: list[str]) -> bytes:
    """Build a minimal valid GDPC v2 header listing virtual file paths."""
    out = bytearray(b"GDPC")
    out.extend(struct.pack("<I", 2))  # pack_version
    out.extend(struct.pack("<III", 4, 2, 0))  # Godot 4.2.0
    out.extend(struct.pack("<I", 0))  # flags
    out.extend(struct.pack("<Q", 0))  # file_base
    out.extend(b"\x00" * (16 * 4))  # reserved
    out.extend(struct.pack("<I", len(file_paths)))
    for path in file_paths:
        pb = path.encode("utf-8") + b"\x00"
        out.extend(struct.pack("<I", len(pb)))
        out.extend(pb)
        out.extend(struct.pack("<QQ", 0, 0))  # offset, size
        out.extend(b"\x00" * 16)  # md5
        out.extend(struct.pack("<I", 0))  # flags
    return bytes(out)


class TestStudioMVP(unittest.TestCase):
    def test_engine_registry(self) -> None:
        engines = list_engines()
        self.assertEqual(len(engines), 7)
        scores = [e.ease_score for e in engines]
        self.assertEqual(scores, sorted(scores, reverse=True))
        for e in engines:
            self.assertTrue(e.summary_ar.strip())
            self.assertTrue(e.details_ar.strip())
            self.assertTrue(e.ease_label_ar.strip())
            self.assertGreaterEqual(e.ease_score, 1.0)
            self.assertLessEqual(e.ease_score, 5.0)

    def test_arabic_shaper_and_validator(self) -> None:
        shaped = shape_arabic("بلا")
        self.assertEqual(shaped, "\uFE91\uFEFC")
        res = process_arabic_text(
            "<hpage>أحضري {0} إلى Bone Bottom<page=S>شكراً!",
            max_chars=50,
            align_right=True,
            line_break="<br>",
            enable_shaping=True,
        )
        self.assertTrue(res.startswith("<align=right>") and res.endswith("</align>"))
        self.assertIn("{0}", res)
        self.assertIn("Bone Bottom", res)
        self.assertIn("<page=S>", res)

        sheets = {
            "UI": [
                {"key": "k1", "source": "Hello {0}!", "translation": "أهلاً!"},  # missing tag
                {"key": "k2", "source": "Welcome home", "translation": "أَهْلاً بك في المنزل"},  # tashkeel warning
            ]
        }
        val = validate_sheets(sheets, check_tashkeel=True)
        self.assertEqual(val["stats"]["error_count"], 1)
        self.assertGreaterEqual(val["stats"]["warning_count"], 1)

    def test_exchange_roundtrip_all_formats(self) -> None:
        sheets = {
            "UI": [
                {"key": "PLAY", "source": "Play", "translation": "", "tags": [], "context": "menu"},
                {"key": "HI", "source": "Hello {0}", "translation": "", "tags": ["{0}"], "context": "greet"},
            ]
        }
        for fmt in ("json_zip", "json_unified", "csv", "xlsx", "po"):
            data, filename, _ = export_translations(sheets, fmt=fmt, project_name="TestGame")
            self.assertTrue(len(data) > 0, fmt)
            # First import unchanged should succeed
            merged, stats = import_translations(filename, data, sheets)
            self.assertIn("UI", merged)
            self.assertEqual(stats["unmatched_keys"], 0, fmt)

        # Modify translation and verify Smart Merge via flat JSON
        flat = json.dumps({"PLAY": "العب", "EXTRA": "غير موجود"}, ensure_ascii=False).encode("utf-8")
        merged, stats = import_translations("UI.json", flat, sheets)
        self.assertEqual(stats["updated"], 1)
        self.assertEqual(stats["unmatched_keys"], 1)
        self.assertEqual(merged["UI"][0]["translation"], "العب")
        self.assertEqual(merged["UI"][1]["key"], "HI")

        # Verify XLSX Arabic roundtrip
        sheets_ar = {
            "UI": [
                {"key": "PLAY", "source": "Play", "translation": "العب الآن", "tags": [], "context": "menu"},
            ]
        }
        xbytes, xname, _ = export_translations(sheets_ar, fmt="xlsx", project_name="XlsxTest")
        merged_x, stats_x = import_translations(xname, xbytes, sheets)
        self.assertEqual(stats_x["updated"], 1)
        self.assertEqual(merged_x["UI"][0]["translation"], "العب الآن")

    def test_loose_text_adapter_json_and_lang(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            loc_dir = os.path.join(td, "lang")
            os.makedirs(loc_dir)
            with open(os.path.join(loc_dir, "en.json"), "w", encoding="utf-8") as f:
                json.dump({"menu": {"start": "Start Game", "quit": "Quit"}}, f)
            with open(os.path.join(loc_dir, "en.lang"), "w", encoding="utf-8") as f:
                f.write("# comment\ngreeting=Hello %s!\n")

            scan = scan_directory(td, name="LooseTest")
            self.assertEqual(scan.engine_id, "loose_text")
            self.assertTrue(scan.can_add_new_language)

            adapter = LooseTextAdapter()
            sheets = adapter.extract(td, "en", scan)
            self.assertIn("en", sheets)
            for e in sheets["en"]:
                if e["key"] == "menu.start":
                    e["translation"] = "ابدأ اللعبة"
                elif e["key"] == "greeting":
                    e["translation"] = "مرحباً %s!"

            res = adapter.patch(td, "en", "en", True, "ar", sheets, {"enable_shaping": False}, scan)
            self.assertGreaterEqual(res["patched_entries"], 1)
            self.assertTrue(os.path.isfile(os.path.join(loc_dir, "ar.json")))
            ar_data = json.load(open(os.path.join(loc_dir, "ar.json"), "r", encoding="utf-8"))
            self.assertEqual(ar_data["menu"]["start"], "ابدأ اللعبة")

    def test_renpy_adapter(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            os.makedirs(os.path.join(td, "renpy"))
            game_dir = os.path.join(td, "game")
            os.makedirs(game_dir)
            with open(os.path.join(game_dir, "script.rpy"), "w", encoding="utf-8") as f:
                f.write('label start:\n    e "Hello [player]!"\n    old "Start"\n    new ""\n')

            scan = scan_directory(td, name="RenPyTest")
            self.assertEqual(scan.engine_id, "renpy")
            self.assertTrue(scan.can_add_new_language)

            adapter = RenPyAdapter()
            sheets = adapter.extract(td, "source", scan)
            self.assertIn("script", sheets)
            for e in sheets["script"]:
                e["translation"] = "أهلاً [player]!" if "Hello" in e["source"] else "ابدأ"
            adapter.patch(td, "source", "source", True, "arabic", sheets, {"enable_shaping": False}, scan)
            ar_rpy = os.path.join(game_dir, "tl", "arabic", "script.rpy")
            self.assertTrue(os.path.isfile(ar_rpy))
            content = open(ar_rpy, "r", encoding="utf-8").read()
            self.assertIn("translate arabic strings:", content)
            self.assertIn("أهلاً [player]!", content)

    def test_rpgmaker_adapter(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            dd = os.path.join(td, "data")
            os.makedirs(dd)
            json.dump([], open(os.path.join(dd, "MapInfos.json"), "w"))
            json.dump(
                {"gameTitle": "Hero Quest", "terms": {"basic": ["HP"], "commands": ["Fight"], "params": [], "messages": {}}},
                open(os.path.join(dd, "System.json"), "w"),
            )
            json.dump([None, {"id": 1, "name": "Alden", "description": "Brave knight"}], open(os.path.join(dd, "Actors.json"), "w"))
            json.dump(
                {
                    "displayName": "Village",
                    "events": [
                        None,
                        {
                            "id": 1,
                            "pages": [
                                {
                                    "list": [
                                        {"code": 401, "parameters": ["Welcome traveler!"]},
                                        {"code": 102, "parameters": [["Yes", "No"]]},
                                    ]
                                }
                            ],
                        },
                    ],
                },
                open(os.path.join(dd, "Map001.json"), "w"),
            )

            scan = scan_directory(td, name="RPGTest")
            self.assertEqual(scan.engine_id, "rpgmaker")
            adapter = RPGMakerAdapter()
            sheets = adapter.extract(td, "default", scan)
            self.assertIn("System", sheets)
            self.assertIn("Actors", sheets)
            self.assertIn("Map001", sheets)
            for e in sheets["System"]:
                if e["key"] == "gameTitle":
                    e["translation"] = "مغامرة البطل"
            for e in sheets["Map001"]:
                if e["source"] == "Welcome traveler!":
                    e["translation"] = "أهلاً أيها المسافر!"
            adapter.patch(td, "default", "default", False, "", sheets, {"enable_shaping": False}, scan)
            sys_out = json.load(open(os.path.join(dd, "System.json"), "r", encoding="utf-8"))
            map_out = json.load(open(os.path.join(dd, "Map001.json"), "r", encoding="utf-8"))
            self.assertEqual(sys_out["gameTitle"], "مغامرة البطل")
            self.assertEqual(map_out["events"][1]["pages"][0]["list"][0]["parameters"][0], "أهلاً أيها المسافر!")

    def test_godot_adapter(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            with open(os.path.join(td, "game.pck"), "wb") as f:
                f.write(_build_gdpc_v2(["res://locale/en.po", "res://locale/ui.csv"]))
            loc = os.path.join(td, "locale")
            os.makedirs(loc)
            with open(os.path.join(loc, "strings.csv"), "w", encoding="utf-8", newline="") as f:
                f.write("keys,en,ru\nUI_PLAY,Play,Играть\nUI_QUIT,Quit,Выход\n")

            scan = scan_directory(td, name="GodotTest")
            self.assertEqual(scan.engine_id, "godot")
            self.assertTrue(any("res://locale/en.po" in c.path for c in scan.candidates))
            adapter = GodotAdapter()
            sheets = adapter.extract(td, "en", scan)
            self.assertIn("strings", sheets)
            sheets["strings"][0]["translation"] = "العب"
            sheets["strings"][1]["translation"] = "خروج"
            adapter.patch(td, "en", "en", True, "ar", sheets, {"enable_shaping": False}, scan)
            csv_text = open(os.path.join(loc, "strings.csv"), "r", encoding="utf-8-sig").read()
            self.assertIn("keys,en,ru,ar", csv_text)
            self.assertIn("العب", csv_text)

    def test_unreal_locres_v3_roundtrip_and_new_lang(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            en_dir = os.path.join(td, "Content", "Localization", "Game", "en")
            os.makedirs(en_dir)
            en_locres = os.path.join(en_dir, "Game.locres")
            fixture = _build_locres_v3(
                [
                    ("UI", "START_BTN", "Start"),
                    ("Dialog", "GREET", "Hello {0}, welcome!"),
                ]
            )
            with open(en_locres, "wb") as f:
                f.write(fixture)

            scan = scan_directory(td, name="UETest")
            self.assertEqual(scan.engine_id, "unreal")
            self.assertTrue(scan.can_add_new_language)

            adapter = UnrealAdapter()
            sheets = adapter.extract(td, "en", scan)
            self.assertIn("Game", sheets)
            for e in sheets["Game"]:
                if e["key"] == "UI::START_BTN":
                    e["translation"] = "ابدأ"
                elif e["key"] == "Dialog::GREET":
                    e["translation"] = "أهلاً {0}، مرحباً بك!"

            res = adapter.patch(td, "en", "en", True, "ar", sheets, {"enable_shaping": False}, scan)
            self.assertEqual(res["patched_entries"], 2)
            ar_path = os.path.join(td, "Content", "Localization", "Game", "ar", "Game.locres")
            self.assertTrue(os.path.isfile(ar_path))
            reloaded = LocResFile(open(ar_path, "rb").read()).to_map()
            self.assertEqual(reloaded["UI::START_BTN"], "ابدأ")
            self.assertEqual(reloaded["Dialog::GREET"], "أهلاً {0}، مرحباً بك!")

    def test_unity_silksong_readonly_scan_and_extract(self) -> None:
        silksong_path = r"C:\XboxGames\Hollow Knight- Silksong\Content"
        if not os.path.isdir(silksong_path):
            self.skipTest("Silksong not installed on this machine")
        scan = scan_directory(silksong_path, name="Hollow Knight: Silksong", store="Xbox Game Pass")
        self.assertEqual(scan.engine_id, "unity")
        self.assertEqual(scan.profile_id, "silksong")
        codes = {l.code for l in scan.languages}
        self.assertIn("EN", codes)
        self.assertIn("RU", codes)
        ru_slot = next(l for l in scan.languages if l.code == "RU")
        self.assertTrue(ru_slot.has_isolated_font)
        self.assertTrue(ru_slot.recommended)

        adapter = UnityAdapter()
        sheets = adapter.extract(silksong_path, "EN", scan)
        self.assertGreaterEqual(len(sheets), 30)
        self.assertIn("UI", sheets)
        self.assertGreater(len(sheets["UI"]), 50)

    def test_http_api_full_cycle_and_restore(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            game_dir = os.path.join(td, "game")
            ws_dir = os.path.join(td, "workspaces")
            os.makedirs(os.path.join(game_dir, "lang"))
            en_file = os.path.join(game_dir, "lang", "en.json")
            orig_bytes = json.dumps({"HELLO": "Hello", "BYE": "Goodbye"}).encode("utf-8")
            with open(en_file, "wb") as f:
                f.write(orig_bytes)
            orig_sha = hashlib.sha256(orig_bytes).hexdigest()

            old_store = studio_app.STORE
            old_settings = studio_app.SETTINGS_STORE
            studio_app.STORE = ProjectStore(ws_dir)
            studio_app.SETTINGS_STORE = StudioSettingsStore(ws_dir)
            server = studio_app.create_server("127.0.0.1", 0)
            port = server.server_address[1]
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            base = f"http://127.0.0.1:{port}"
            try:
                def get_json(path: str):
                    with urllib.request.urlopen(f"{base}{path}") as resp:
                        return json.loads(resp.read().decode("utf-8"))

                def post_json(path: str, payload: dict):
                    req = urllib.request.Request(
                        f"{base}{path}",
                        data=json.dumps(payload).encode("utf-8"),
                        headers={"Content-Type": "application/json"},
                        method="POST",
                    )
                    with urllib.request.urlopen(req) as resp:
                        return json.loads(resp.read().decode("utf-8"))

                # 1. Engines
                engines = get_json("/api/engines")["engines"]
                self.assertEqual(len(engines), 7)

                # 2. Scan
                proj = post_json("/api/scan", {"path": game_dir, "name": "ApiGame"})["project"]
                pid = proj["id"]

                # 3. Extract
                ext = post_json(f"/api/projects/{pid}/extract", {"source_lang": "en", "target_lang": "en"})
                self.assertEqual(ext["entry_count"], 2)

                # 4. Import JSON translation
                imp_bytes = json.dumps({"HELLO": "مرحباً", "BYE": "إلى اللقاء"}, ensure_ascii=False).encode("utf-8")
                imp_req = urllib.request.Request(
                    f"{base}/api/projects/{pid}/import",
                    data=imp_bytes,
                    headers={"X-Filename": urllib.parse.quote("en.json")},
                    method="POST",
                )
                with urllib.request.urlopen(imp_req) as resp:
                    imp_res = json.loads(resp.read().decode("utf-8"))
                self.assertEqual(imp_res["import_stats"]["updated"], 2)

                # 5. Validate
                val_res = post_json(f"/api/projects/{pid}/validate", {})
                self.assertEqual(val_res["stats"]["error_count"], 0)

                # 6. Patch in place (to test exact SHA-256 restore!)
                post_json(
                    f"/api/projects/{pid}/patch",
                    {"source_lang": "en", "target_lang": "en", "create_new_lang": False, "enable_shaping": False},
                )
                patched_data = json.load(open(en_file, "r", encoding="utf-8"))
                self.assertEqual(patched_data["HELLO"], "مرحباً")

                # 7. Restore original and verify SHA-256
                rst = post_json(f"/api/projects/{pid}/restore", {})["restore"]
                self.assertTrue(rst["all_ok"])
                restored_sha = hashlib.sha256(open(en_file, "rb").read()).hexdigest()
                self.assertEqual(restored_sha, orig_sha)

                # 8. Standalone RTL preview
                rtl = post_json("/api/preview-arabic", {"text": "لا سلام!", "enable_shaping": True})
                self.assertIn("\uFEFB", rtl["output"])

                # 9. Fonts list & preview (TTF + SDF)
                fonts = get_json("/api/fonts")["fonts"]
                self.assertTrue(any(f["filename"] == "Amiri-Regular.ttf" and f["is_ofl"] for f in fonts))
                ttf_prev = post_json("/api/fonts/preview", {"font_id": "studio:Amiri-Regular.ttf", "mode": "ttf", "text": "مرحباً"})
                self.assertTrue(ttf_prev["preview_b64"])
                sdf_prev = post_json(
                    "/api/fonts/preview",
                    {"font_id": "studio:Amiri-Regular.ttf", "mode": "sdf", "text": "أهلاً", "render_size": 86},
                )
                self.assertTrue(sdf_prev["preview_b64"])
                self.assertTrue(sdf_prev["atlas_b64"])
                self.assertGreaterEqual(sdf_prev["glyph_count"], 140)

                # 10. Studio Settings GET / POST roundtrip
                s_get = get_json("/api/settings")["settings"]
                self.assertEqual(s_get["default_batch_size"], 30)
                self.assertEqual(s_get["default_workers"], 3)
                self.assertTrue(s_get["default_skip_non_translatable"])
                s_saved = post_json(
                    "/api/settings",
                    {"default_batch_size": 60, "default_workers": 6, "default_chunk_size": 150, "default_glossary": "Cody=كودي"},
                )["settings"]
                self.assertEqual(s_saved["default_batch_size"], 60)
                self.assertEqual(s_saved["default_workers"], 6)
                self.assertEqual(s_saved["default_chunk_size"], 150)
                self.assertEqual(s_saved["default_glossary"], "Cody=كودي")

                # 11. Sheet review filtering by categories & mode
                f_all = get_json(f"/api/projects/{pid}/sheets/en?mode=all")
                self.assertEqual(f_all["total"], 2)
                f_tr = get_json(f"/api/projects/{pid}/sheets/en?mode=translated")
                self.assertEqual(f_tr["total"], 2)
                f_un = get_json(f"/api/projects/{pid}/sheets/en?mode=untranslated")
                self.assertEqual(f_un["total"], 0)
                f_cat = get_json(f"/api/projects/{pid}/sheets/en?mode=selected&categories=online")
                self.assertEqual(f_cat["total"], 0)
            finally:
                server.shutdown()
                server.server_close()
                studio_app.STORE = old_store
                studio_app.SETTINGS_STORE = old_settings

    def test_font_engine_list_and_previews(self) -> None:
        fonts_dir = os.path.join(STUDIO_DIR, "fonts")
        fonts = list_fonts(fonts_dir)
        amiri = next((f for f in fonts if f["filename"] == "Amiri-Regular.ttf"), None)
        self.assertIsNotNone(amiri)
        self.assertTrue(amiri["is_ofl"])
        self.assertEqual(amiri["license"], "SIL OFL 1.1")

        font_path = resolve_font_path(fonts_dir, "")
        ttf_png = render_ttf_preview_png(font_path, "أهلاً بك يا هورنت!")
        self.assertTrue(ttf_png.startswith(b"\x89PNG"))

        atlas, glyphs, meta = generate_sdf_atlas(font_path, render_size=88, bold_dilate_4x=1.4)
        self.assertEqual(atlas.shape, (1024, 1024))
        self.assertGreaterEqual(meta["glyph_count"], 140)
        sdf_png = render_sdf_preview_png(atlas, glyphs, "أهلاً بك في فارلوم!")
        self.assertTrue(sdf_png.startswith(b"\x89PNG"))

    def test_unity_bundle_font_patch_roundtrip(self) -> None:
        bundle_path = (
            r"C:\XboxGames\Hollow Knight- Silksong\Content\Hollow Knight Silksong_Data"
            r"\StreamingAssets\aa\StandaloneWindows64\fonts_assets_russian.bundle"
        )
        if not os.path.isfile(bundle_path):
            self.skipTest("Silksong russian font bundle not installed")

        font_path = resolve_font_path(os.path.join(STUDIO_DIR, "fonts"), "")
        body_atlas, body_glyphs, _ = generate_sdf_atlas(font_path, render_size=88, bold_dilate_4x=1.4)
        title_atlas, title_glyphs, _ = generate_sdf_atlas(font_path, render_size=88, bold_dilate_4x=2.4)

        with open(bundle_path, "rb") as f:
            orig_bytes = f.read()
        patched_bytes = patch_unity_tmp_bundle(
            orig_bytes, body_atlas, body_glyphs, title_atlas, title_glyphs, lang_prefix="russian"
        )

        # Verify patched bundle re-parses cleanly in memory (real game file untouched)
        vb = UnityFSBundle(patched_bytes)
        self.assertGreaterEqual(len(vb.node_blobs), 2)
        vsf = SerializedFileV22(vb.node_blobs[0][2])
        self.assertGreater(len(vsf.objects), 0)
        vress = vb.node_blobs[1][2]
        self.assertGreaterEqual(len(vress), 2 * 1024 * 1024)
        self.assertTrue(vress[1048576 : 1048576 + 1024 * 1024] == body_atlas[::-1].tobytes())

    def test_renpy_and_rpgmaker_font_injection(self) -> None:
        font_path = resolve_font_path(os.path.join(STUDIO_DIR, "fonts"), "")

        # 1. Ren'Py
        with tempfile.TemporaryDirectory() as td:
            os.makedirs(os.path.join(td, "renpy"))
            gdir = os.path.join(td, "game")
            os.makedirs(gdir)
            with open(os.path.join(gdir, "script.rpy"), "w", encoding="utf-8") as f:
                f.write('old "Start"\nnew ""\n')
            scan = scan_directory(td, name="RenPyFont")
            adapter = RenPyAdapter()
            sheets = adapter.extract(td, "source", scan)
            sheets["script"][0]["translation"] = "ابدأ"
            res = adapter.patch(
                td, "source", "source", True, "arabic", sheets,
                {"enable_shaping": False, "patch_font": True, "font_path": font_path}, scan,
            )
            self.assertTrue(res["font_patched"])
            self.assertTrue(os.path.isfile(os.path.join(gdir, "tl", "arabic", "fonts", "Amiri-Regular.ttf")))
            self.assertTrue(os.path.isfile(os.path.join(gdir, "tl", "arabic", "arabic_font.rpy")))

        # 2. RPG Maker + SHA-256 backup/restore
        with tempfile.TemporaryDirectory() as td:
            dd = os.path.join(td, "data")
            fdir = os.path.join(td, "fonts")
            ws = os.path.join(td, "_ws")
            os.makedirs(dd)
            os.makedirs(fdir)
            with open(os.path.join(dd, "MapInfos.json"), "w", encoding="utf-8") as f:
                json.dump([], f)
            with open(os.path.join(dd, "System.json"), "w", encoding="utf-8") as f:
                json.dump({"gameTitle": "Test"}, f)
            css_path = os.path.join(fdir, "gamefont.css")
            orig_css = '@font-face {\n    font-family: GameFont;\n    src: url("mplus-1m-regular.ttf");\n}\n'
            with open(css_path, "w", encoding="utf-8") as f:
                f.write(orig_css)
            with open(css_path, "rb") as f:
                orig_css_sha = hashlib.sha256(f.read()).hexdigest()

            scan = scan_directory(td, name="RPGFont")
            adapter = RPGMakerAdapter()
            store = ProjectStore(ws)
            proj = store.create_or_load_project(scan)
            targets = adapter.get_target_files(td, "default", False, "", scan, patch_font=True, font_path=font_path)
            store.ensure_backup(proj["id"], td, targets)

            sheets = adapter.extract(td, "default", scan)
            sheets["System"][0]["translation"] = "لعبة"
            res = adapter.patch(
                td, "default", "default", False, "", sheets,
                {"enable_shaping": False, "patch_font": True, "font_path": font_path}, scan,
            )
            self.assertTrue(res["font_patched"])
            self.assertTrue(os.path.isfile(os.path.join(fdir, "arabic_studio.ttf")))
            with open(css_path, "r", encoding="utf-8") as f:
                self.assertIn("arabic_studio.ttf", f.read())

            rst = store.restore_backup(proj["id"])
            self.assertTrue(rst["all_ok"])
            with open(css_path, "rb") as f:
                self.assertEqual(hashlib.sha256(f.read()).hexdigest(), orig_css_sha)
            self.assertFalse(os.path.isfile(os.path.join(fdir, "arabic_studio.ttf")))

    def test_ue_pak_v7_roundtrip_and_mods_patch(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            paks_dir = os.path.join(td, "MyGame", "Content", "Paks")
            ws_dir = os.path.join(td, "_ws")
            os.makedirs(paks_dir)
            locres_bytes = _build_locres_v3(
                [("UI", "HELLO", "Hello World"), ("UI", "EXIT", "Exit Game")]
            )
            base_pak = os.path.join(paks_dir, "pakchunk0-WindowsNoEditor.pak")
            write_ue_pak_v7(
                base_pak,
                {"MyGame/Content/Localization/MyGame/en/MyGame.locres": locres_bytes},
                mount_point="../../../",
            )
            # Also ensure 1-byte stub pak doesn't crash scanning
            with open(os.path.join(paks_dir, "pakchunk0-WindowsNoEditor_0_P.pak"), "wb") as f:
                f.write(b"\x00")

            scan = scan_directory(td, name="PakTest")
            self.assertEqual(scan.engine_id, "unreal")
            self.assertTrue(scan.can_add_new_language)
            self.assertTrue(any(l.code == "en" for l in scan.languages))

            adapter = UnrealAdapter()
            sheets = adapter.extract(td, "en", scan)
            self.assertIn("MyGame", sheets)
            sheets["MyGame"][0]["translation"] = "مرحباً بالعالم"
            sheets["MyGame"][1]["translation"] = "خروج"

            store = ProjectStore(ws_dir)
            proj = store.create_or_load_project(scan)
            targets = adapter.get_target_files(td, "ar", True, "ar", scan)
            self.assertEqual(targets, ["MyGame/Content/Paks/~mods/ArabicLocalization_P.pak"])
            store.ensure_backup(proj["id"], td, targets)

            res = adapter.patch(td, "en", "ar", True, "ar", sheets, {"enable_shaping": False}, scan)
            self.assertEqual(res["patched_entries"], 2)
            mod_pak = os.path.join(paks_dir, "~mods", "ArabicLocalization_P.pak")
            self.assertTrue(os.path.isfile(mod_pak))

            reader = UEPakReader(mod_pak)
            entries = reader.list_files(suffixes=(".locres",))
            self.assertEqual(len(entries), 1)
            self.assertEqual(entries[0].path, "MyGame/Content/Localization/MyGame/ar/MyGame.locres")
            reloaded = LocResFile(reader.read_file(entries[0])).to_map()
            self.assertEqual(reloaded["UI::HELLO"], "مرحباً بالعالم")
            self.assertEqual(reloaded["UI::EXIT"], "خروج")

            rst = store.restore_backup(proj["id"])
            self.assertTrue(rst["all_ok"])
            self.assertFalse(os.path.isfile(mod_pak))

    def test_it_takes_two_readonly_scan_and_extract(self) -> None:
        itt_dir = r"C:\EAGames\ItTakesTwo"
        if not os.path.isdir(itt_dir):
            self.skipTest("It Takes Two not installed on this machine")
        scan = scan_directory(itt_dir, name="ItTakesTwo", store="EA App")
        self.assertEqual(scan.engine_id, "unreal")
        self.assertTrue(scan.can_add_new_language)
        codes = {l.code for l in scan.languages}
        self.assertIn("en", codes)
        self.assertIn("fr", codes)
        self.assertIn("ru-RU", codes)

        adapter = UnrealAdapter()
        sheets = adapter.extract(itt_dir, "en", scan)
        self.assertIn("Nuts", sheets)
        self.assertGreater(len(sheets["Nuts"]), 5000)

    def test_chunked_zip_export_and_reimport_for_ai(self) -> None:
        sheets = {
            "Nuts": [
                {"key": "K1", "source": "Jump", "translation": "", "tags": [], "context": ""},
                {"key": "K2", "source": "Already Done", "translation": "تمت", "tags": [], "context": ""},
                {"key": "K3", "source": "Hello {0}", "translation": "", "tags": ["{0}"], "context": ""},
                {"key": "K4", "source": "Exit", "translation": "", "tags": [], "context": ""},
            ]
        }
        data, fname, _ = export_translations(
            sheets,
            fmt="chunked_zip",
            project_name="ItTakesTwo",
            chunk_size=10,
            only_untranslated=True,
            glossary="Cody=كودي",
        )
        self.assertTrue(fname.endswith(".zip"))
        with zipfile.ZipFile(io.BytesIO(data), "r") as zf:
            names = set(zf.namelist())
            self.assertIn("00_README_FOR_AI.md", names)
            self.assertIn("_manifest.json", names)
            self.assertIn("chunks/Nuts__part_001.json", names)
            readme = zf.read("00_README_FOR_AI.md").decode("utf-8")
            self.assertIn("Cody=كودي", readme)
            part1 = json.loads(zf.read("chunks/Nuts__part_001.json").decode("utf-8"))
            self.assertEqual(set(part1.keys()), {"K1", "K3", "K4"})

        # Simulate Gemini/GPT returning translated ZIP chunks
        out_buf = io.BytesIO()
        with zipfile.ZipFile(out_buf, "w") as zf:
            zf.writestr("chunks/Nuts__part_001.json", json.dumps({"K1": "اقفز", "K3": "مرحباً {0}"}, ensure_ascii=False))
        merged, stats = import_translations("translated.zip", out_buf.getvalue(), sheets)
        self.assertEqual(stats["updated"], 2)
        by_key = {e["key"]: e["translation"] for e in merged["Nuts"]}
        self.assertEqual(by_key["K1"], "اقفز")
        self.assertEqual(by_key["K2"], "تمت")
        self.assertEqual(by_key["K3"], "مرحباً {0}")

        # Simulate single part JSON upload
        single = json.dumps({"K4": "خروج"}, ensure_ascii=False).encode("utf-8")
        merged2, stats2 = import_translations("Nuts__part_001.json", single, merged)
        self.assertEqual(stats2["updated"], 1)
        by_key2 = {e["key"]: e["translation"] for e in merged2["Nuts"]}
        self.assertEqual(by_key2["K4"], "خروج")

    def test_text_compact_and_hallucination_guard(self) -> None:
        # Player literal with spaces inside < ... > MUST remain translatable and untouched
        self.assertTrue(is_translatable("< Press a key >"))
        p_lit = prepare_for_llm("< Press a key >")
        self.assertEqual(p_lit.lead_tags, "")
        self.assertEqual(p_lit.clean_text, "< Press a key >")
        self.assertEqual(restore_from_llm("< اضغط أي مفتاح >", p_lit), "< اضغط أي مفتاح >")

        # Non-translatable strings
        self.assertFalse(is_translatable("12345"))
        self.assertFalse(is_translatable("   "))
        self.assertFalse(is_translatable("<page=M>"))
        self.assertFalse(is_translatable("{Score}"))

        # Wrapper stripping + inner HTML masking + variable preservation + CRLF + whitespace
        raw = "  <page=M>Hello <color=#FF0000>{Name}</color>!\r\nBye</page>  "
        prep = prepare_for_llm(raw)
        self.assertEqual(prep.lead_ws, "  ")
        self.assertEqual(prep.trail_ws, "  ")
        self.assertEqual(prep.lead_tags, "<page=M>")
        self.assertEqual(prep.trail_tags, "</page>")
        self.assertIn("{Name}", prep.clean_text)
        self.assertEqual(prep.masks, ["<color=#FF0000>", "</color>"])
        self.assertNotIn("<color", prep.clean_text)
        restored = restore_from_llm("أهلاً §0§{Name}§1§!\\nوداعاً", prep)
        self.assertEqual(restored, "  <page=M>أهلاً <color=#FF0000>{Name}</color>!\r\nوداعاً</page>  ")

        # Dynamic glossary filter
        g_out = filter_glossary_for_batch("Cody=كودي\nMay=ماي\nRose=روز", ["Hold on, May!"])
        self.assertEqual(g_out, "May=ماي")

        # Numbered plain-text parser with <think> strip & preamble ignored
        parsed = parse_numbered_response("<think>thinking</think>\nSure here:\n1|أهلاً\n2|وداعاً")
        self.assertEqual(parsed, {1: "أهلاً", 2: "وداعاً"})

        # Hallucination guard checks
        ok, r = check_translation_quality("Hello {Name}", "أهلاً {Name}", [])
        self.assertTrue(ok, r)
        ok_v, r_v = check_translation_quality("Hello {Name}", "أهلاً بك", [])
        self.assertFalse(ok_v)
        self.assertEqual(r_v, "VAR_MISMATCH")
        ok_cjk, r_cjk = check_translation_quality("Jump now", "اقفز 中文 الآن", [])
        self.assertFalse(ok_cjk)
        self.assertEqual(r_cjk, "FOREIGN_SCRIPT")
        ok_chat, r_chat = check_translation_quality("Play", "بالتأكيد إليك الترجمة", [])
        self.assertFalse(ok_chat)
        self.assertEqual(r_chat, "LLM_CHATTER")
        ok_big, r_big = check_translation_quality("Jump", "أ" * 120, [])
        self.assertFalse(ok_big)
        self.assertEqual(r_big, "LENGTH_BLOWUP")

    def test_categorizer_and_category_filtering(self) -> None:
        # It Takes Two / Unreal rules
        self.assertEqual(classify_entry("Nuts", "CS_Shed_Intro::Line_1", "- Hey Cody!"), "dialogue")
        self.assertEqual(classify_entry("Nuts", "VO_Tree_Walk::Line_2", "Hold on!"), "dialogue")
        self.assertEqual(classify_entry("Nuts", "UHazeGameSettings::FPS_120", "120 FPS"), "menus")
        self.assertEqual(classify_entry("Nuts", "OptionsMenu::Back", "Back"), "menus")
        self.assertEqual(classify_entry("Nuts", "MainMenu::Play", "Play"), "menus")
        self.assertEqual(classify_entry("Nuts", "LongKeyboardKeys::Backspace", "Backspace"), "controls")
        self.assertEqual(classify_entry("Nuts", "FDF407FD4E6B4C81D8F4FF89B56F1E3B", "  Boost  "), "controls")
        self.assertEqual(classify_entry("Nuts", "EAONLINE::Authenticating", "Authenticating..."), "online")
        self.assertEqual(classify_entry("Nuts_Sage", "ANY::KEY", "Some text"), "online")

        # Silksong / RPG Maker rules
        self.assertEqual(classify_entry("UI", "START_GAME", "Start"), "menus")
        self.assertEqual(classify_entry("Tools", "TOOL_1_DESC", "Sharp pin"), "gameplay")
        self.assertEqual(classify_entry("Map001", "ev_1.p_0.cmd_0", "Hello!", "command_401"), "dialogue")

        sheets = {
            "Nuts": [
                {"key": "CS_Intro::Line_1", "source": "Hello Cody!", "translation": "أهلاً كودي!", "tags": [], "context": ""},
                {"key": "OptionsMenu::Back", "source": "Back", "translation": "رجوع", "tags": [], "context": ""},
                {"key": "LongKeyboardKeys::Space", "source": "Space", "translation": "مسافة", "tags": [], "context": ""},
            ]
        }
        summary = {c["id"]: c for c in summarize_categories(sheets)}
        self.assertEqual(summary["dialogue"]["total"], 1)
        self.assertEqual(summary["menus"]["total"], 1)
        self.assertEqual(summary["controls"]["total"], 1)

        # Export filtered to dialogue only
        exp_bytes, _, _ = export_translations(sheets, fmt="json_unified", categories=["dialogue"])
        exp_json = json.loads(exp_bytes.decode("utf-8"))
        self.assertEqual(len(exp_json["sheets"]["Nuts"]), 1)
        self.assertEqual(exp_json["sheets"]["Nuts"][0]["key"], "CS_Intro::Line_1")

        # Clear menus + controls, keeping dialogue intact!
        cleared = clear_categories_translations(sheets, ["menus", "controls"])
        self.assertEqual(cleared, 2)
        by_k = {e["key"]: e["translation"] for e in sheets["Nuts"]}
        self.assertEqual(by_k["CS_Intro::Line_1"], "أهلاً كودي!")
        self.assertEqual(by_k["OptionsMenu::Back"], "")
        self.assertEqual(by_k["LongKeyboardKeys::Space"], "")

        # filter_sheets_by_categories helper
        filtered = filter_sheets_by_categories(sheets, ["dialogue"])
        self.assertEqual(len(filtered["Nuts"]), 1)

    def test_providers_discovery_and_batch_ai_translator(self) -> None:
        self.assertGreaterEqual(len(PROVIDER_TEMPLATES), 7)
        counter_lock = threading.Lock()
        call_counter = {"batch": 0, "single": 0, "hallucinated_once": False}

        def _translate_plain(s: str) -> str:
            return s.replace("Continue", "متابعة").replace("Hello {0}", "أهلاً {0}").replace("Line ", "سطر ")

        class MockOpenAIHandler(BaseHTTPRequestHandler):
            def log_message(self, format, *args):
                pass

            def do_GET(self):
                if self.path.endswith("/models"):
                    payload = {"data": [{"id": "mock/qwen-ar"}, {"id": "mock/gemini-flash"}]}
                    raw = json.dumps(payload).encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(raw)))
                    self.end_headers()
                    self.wfile.write(raw)
                else:
                    self.send_response(404)
                    self.end_headers()

            def do_POST(self):
                length = int(self.headers.get("Content-Length", "0"))
                body = json.loads(self.rfile.read(length).decode("utf-8"))
                user_msg = body["messages"][-1]["content"]
                sys_msg = body["messages"][0]["content"]
                is_single = "Output ONLY the Arabic translation" in sys_msg
                # Strip optional /no_think prefix
                clean_user = user_msg.replace("/no_think\n", "").strip()
                time.sleep(0.04)

                if is_single:
                    with counter_lock:
                        call_counter["single"] += 1
                    content = _translate_plain(clean_user)
                else:
                    with counter_lock:
                        call_counter["batch"] += 1
                        inject_bad = not call_counter["hallucinated_once"]
                        if inject_bad:
                            call_counter["hallucinated_once"] = True
                    out_lines = []
                    for ln in clean_user.splitlines():
                        num, txt = ln.split("|", 1)
                        if inject_bad and num == "2":
                            # Deliberately inject CJK hallucination to test guard + single-line fallback
                            out_lines.append(f"{num}|أهلاً 中文 {txt}")
                        else:
                            out_lines.append(f"{num}|{_translate_plain(txt)}")
                    content = "<think>ok</think>\n" + "\n".join(out_lines)

                resp = {"choices": [{"message": {"content": content}}]}
                raw = json.dumps(resp, ensure_ascii=False).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

        mock = ThreadingHTTPServer(("127.0.0.1", 0), MockOpenAIHandler)
        port = mock.server_address[1]
        t = threading.Thread(target=mock.serve_forever, daemon=True)
        t.start()
        try:
            base_url = f"http://127.0.0.1:{port}/v1"
            with tempfile.TemporaryDirectory() as td:
                pstore = ProviderStore(td)
                saved = pstore.save_provider(
                    {"template_id": "openrouter", "name": "MockOR", "base_url": base_url, "api_key": "sk-test-123456"}
                )
                self.assertNotIn("api_key", saved)
                self.assertTrue(saved["has_api_key"])
                updated = pstore.save_provider(
                    {"id": saved["id"], "template_id": "openrouter", "name": "MockOR2", "base_url": base_url, "api_key": ""}
                )
                self.assertEqual(pstore.get_provider(updated["id"])["api_key"], "sk-test-123456")

                models = discover_models(base_url, api_key="sk-test-123456")
                self.assertEqual([m["id"] for m in models], ["mock/gemini-flash", "mock/qwen-ar"])

                store = ProjectStore(td)
                proj = store.create_or_load_project(scan_directory(td, name="AiProj"))
                # 14 entries: 1 non-translatable ("12345"), 1 duplicate ("Continue") => 12 unique => 3 parallel batches (5/5/2)
                entries = [
                    {"key": "NUM", "source": "12345", "translation": "", "tags": [], "context": ""},
                    {"key": "BTN_1", "source": "Continue", "translation": "", "tags": [], "context": ""},
                    {"key": "BTN_2", "source": "Continue", "translation": "", "tags": [], "context": ""},
                    {"key": "HI", "source": "Hello {0}", "translation": "", "tags": ["{0}"], "context": ""},
                ] + [
                    {"key": f"L_{i}", "source": f"Line {i}", "translation": "", "tags": [], "context": ""}
                    for i in range(10)
                ]
                store.save_sheets(proj["id"], {"UI": entries})
                mgr = BatchTranslationManager(store)
                mgr.start(
                    proj["id"], base_url, "sk-test-123456", "mock/qwen-ar",
                    batch_size=5, deduplicate=True, workers=3,
                    skip_non_translatable=True, disable_thinking=True,
                )

                for _ in range(100):
                    st = mgr.get_status(proj["id"])
                    if st["state"] in ("completed", "error"):
                        break
                    time.sleep(0.05)

                st = mgr.get_status(proj["id"])
                self.assertEqual(st["state"], "completed", st.get("error"))
                self.assertEqual(st["workers"], 3)
                self.assertEqual(st["skipped_non_translatable"], 1)
                self.assertEqual(st["total_unique"], 12)
                self.assertEqual(st["retried_items"], 1)
                self.assertEqual(st["failed_items"], 0)
                self.assertEqual(st["updated_entries"], 13)
                self.assertEqual(call_counter["batch"], 3)
                self.assertEqual(call_counter["single"], 1)

                loaded = store.load_sheets(proj["id"])["UI"]
                by_k = {e["key"]: e["translation"] for e in loaded}
                self.assertEqual(by_k["NUM"], "")  # skipped non-translatable!
                self.assertEqual(by_k["BTN_1"], "متابعة")
                self.assertEqual(by_k["BTN_2"], "متابعة")
                self.assertEqual(by_k["HI"], "أهلاً {0}")
                self.assertEqual(by_k["L_9"], "سطر 9")
        finally:
            mock.shutdown()
            mock.server_close()

    def test_ai_translator_instant_stop_and_restart(self) -> None:
        state = {"mode": "slow", "disconnects": 0}
        slock = threading.Lock()

        class MockSSEHandler(BaseHTTPRequestHandler):
            def log_message(self, format, *args):
                pass

            def do_POST(self):
                length = int(self.headers.get("Content-Length", "0"))
                body = json.loads(self.rfile.read(length).decode("utf-8"))
                user_msg = body["messages"][-1]["content"].replace("/no_think\n", "").strip()
                with slock:
                    mode = state["mode"]

                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.end_headers()
                try:
                    if mode == "slow":
                        for i in range(40):
                            chunk = json.dumps({"choices": [{"delta": {"content": "x"}}]})
                            self.wfile.write(f"data: {chunk}\n\n".encode("utf-8"))
                            self.wfile.flush()
                            time.sleep(0.05)
                    else:
                        out_lines = []
                        for ln in user_msg.splitlines():
                            num, txt = ln.split("|", 1)
                            out_lines.append(f"{num}|ترجمة {txt}")
                        full = "\n".join(out_lines)
                        for part in (full[: len(full) // 2], full[len(full) // 2 :]):
                            chunk = json.dumps({"choices": [{"delta": {"content": part}}]}, ensure_ascii=False)
                            self.wfile.write(f"data: {chunk}\n\n".encode("utf-8"))
                            self.wfile.flush()
                        self.wfile.write(b"data: [DONE]\n\n")
                        self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError, OSError):
                    with slock:
                        state["disconnects"] += 1

        mock = ThreadingHTTPServer(("127.0.0.1", 0), MockSSEHandler)
        port = mock.server_address[1]
        t = threading.Thread(target=mock.serve_forever, daemon=True)
        t.start()
        try:
            base_url = f"http://127.0.0.1:{port}/v1"
            with tempfile.TemporaryDirectory() as td:
                store = ProjectStore(td)
                proj = store.create_or_load_project(scan_directory(td, name="SSEProj"))
                entries = [
                    {"key": f"K_{i}", "source": f"Hello world {i}", "translation": "", "tags": [], "context": ""}
                    for i in range(10)
                ]
                store.save_sheets(proj["id"], {"UI": entries})
                mgr = BatchTranslationManager(store)

                # 1. Start slow SSE stream with 2 workers, then STOP immediately
                mgr.start(proj["id"], base_url, "", "mock/sse", batch_size=5, workers=2)
                time.sleep(0.15)
                t0 = time.monotonic()
                mgr.control(proj["id"], "stop")
                stopped_ok = False
                for _ in range(40):
                    st = mgr.get_status(proj["id"])
                    if st["state"] == "stopped":
                        stopped_ok = True
                        break
                    time.sleep(0.025)
                elapsed = time.monotonic() - t0
                self.assertTrue(stopped_ok, f"Expected stopped, got {mgr.get_status(proj['id'])}")
                self.assertLess(elapsed, 1.0, f"Stop took too long: {elapsed:.2f}s")

                # 2. Restart immediately in fast mode — must translate & save ALL 10 entries cleanly!
                with slock:
                    state["mode"] = "fast"
                mgr.start(proj["id"], base_url, "", "mock/sse", batch_size=5, workers=2)
                for _ in range(80):
                    st = mgr.get_status(proj["id"])
                    if st["state"] in ("completed", "error"):
                        break
                    time.sleep(0.05)

                st = mgr.get_status(proj["id"])
                self.assertEqual(st["state"], "completed", st.get("error"))
                self.assertEqual(st["updated_entries"], 10)
                loaded = store.load_sheets(proj["id"])["UI"]
                self.assertTrue(all(e["translation"].startswith("ترجمة Hello world") for e in loaded))
        finally:
            mock.shutdown()
            mock.server_close()

    def test_text_compact_flexible_parsing_and_prompt_guard(self) -> None:
        # 1. Batch system prompt must emphasize rewriting/adaptation, NOT contain literal 'N|', and show concrete '1|'
        sys_batch = _build_system_prompt("natural_ar", "", "", single_line=False)
        self.assertNotIn("N|", sys_batch)
        self.assertIn("1|", sys_batch)
        self.assertIn("Rewrite and adapt", sys_batch)
        self.assertIn("not a literal", sys_batch)
        sys_single = _build_system_prompt("natural_ar", "", "", single_line=True)
        self.assertIn("Output ONLY the Arabic translation", sys_single)
        self.assertIn("Rewrite and adapt", sys_single)
        sys_fr = _build_system_prompt("natural_ar", "", "", single_line=False, target_language="French")
        self.assertIn("French", sys_fr)

        # 2. Literal N| fallback recovers all lines when expected_count matches
        literal_n = "N|مرحباً\nN|وداعاً\nN|حسناً"
        self.assertEqual(
            parse_numbered_response(literal_n, expected_count=3),
            {1: "مرحباً", 2: "وداعاً", 3: "حسناً"},
        )
        # Without expected_count it remains strict
        self.assertEqual(parse_numbered_response(literal_n), {})

        # 3. Arabic-Indic digits & markdown bold/bracket wrappers
        fancy = "١|مرحباً\n**2**| وداعاً\n[3]| حسناً"
        self.assertEqual(
            parse_numbered_response(fancy),
            {1: "مرحباً", 2: "وداعاً", 3: "حسناً"},
        )

        # 4. Alternative delimiters (1. / 2) / 3 -)
        alt = "1. أهلاً\n2) إلى اللقاء\n3 - شكراً"
        self.assertEqual(
            parse_numbered_response(alt),
            {1: "أهلاً", 2: "إلى اللقاء", 3: "شكراً"},
        )

        # 5. Unnumbered exact-line-count fallback & thought stripping
        unnumbered = "<thought>translating...</thought>\n<|thought|>checking<|end_of_thought|>\nأول سطر\nثاني سطر\nثالث سطر"
        self.assertEqual(
            parse_numbered_response(unnumbered, expected_count=3),
            {1: "أول سطر", 2: "ثاني سطر", 3: "ثالث سطر"},
        )
        # Trailing unclosed <think> after valid lines is stripped safely
        unclosed = "1|نعم\n2|لا\n<think>oops forgot to close"
        self.assertEqual(parse_numbered_response(unclosed), {1: "نعم", 2: "لا"})

        # 6. Multiline single-line cleanup preserves CC/NO_CC lines via literal \n
        raw_multi = "CC: - [May] أوه.\nNO_CC: - أوه."
        self.assertEqual(
            _clean_single_line_response(raw_multi, expect_multiline=True),
            "CC: - [May] أوه.\\nNO_CC: - أوه.",
        )
        self.assertEqual(
            _clean_single_line_response(raw_multi, expect_multiline=False),
            "CC: - [May] أوه.",
        )

    def test_ai_translator_auto_splits_on_unparseable_batch_instead_of_retry_storm(self) -> None:
        counts = {"batch": 0, "single": 0}
        clock = threading.Lock()

        class MockSplitHandler(BaseHTTPRequestHandler):
            def log_message(self, format, *args):
                pass

            def do_POST(self):
                length = int(self.headers.get("Content-Length", "0"))
                body = json.loads(self.rfile.read(length).decode("utf-8"))
                sys_msg = body["messages"][0]["content"]
                user_msg = body["messages"][-1]["content"].strip()
                is_single = "Output ONLY the Arabic translation" in sys_msg
                lines = [ln for ln in user_msg.splitlines() if ln.strip()]

                if is_single:
                    with clock:
                        counts["single"] += 1
                    content = "ترجمة مفردة"
                else:
                    with clock:
                        counts["batch"] += 1
                    if len(lines) > 4:
                        # Unparseable prose with wrong line count -> must trigger auto-split, NOT single-line storm
                        content = "Sorry, I got confused with the batch."
                    else:
                        out = []
                        for ln in lines:
                            num, txt = ln.split("|", 1)
                            out.append(f"{num}|ترجمة {txt}")
                        content = "\n".join(out)

                resp = {"choices": [{"message": {"content": content}}]}
                raw = json.dumps(resp, ensure_ascii=False).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

        mock = ThreadingHTTPServer(("127.0.0.1", 0), MockSplitHandler)
        port = mock.server_address[1]
        t = threading.Thread(target=mock.serve_forever, daemon=True)
        t.start()
        try:
            base_url = f"http://127.0.0.1:{port}/v1"
            with tempfile.TemporaryDirectory() as td:
                store = ProjectStore(td)
                proj = store.create_or_load_project(scan_directory(td, name="SplitProj"))
                entries = [
                    {"key": f"K_{i}", "source": f"Hello line {i}", "translation": "", "tags": [], "context": ""}
                    for i in range(6)
                ]
                store.save_sheets(proj["id"], {"UI": entries})
                mgr = BatchTranslationManager(store)
                mgr.start(proj["id"], base_url, "", "mock/split", batch_size=6, workers=1)
                for _ in range(80):
                    st = mgr.get_status(proj["id"])
                    if st["state"] in ("completed", "error"):
                        break
                    time.sleep(0.05)

                st = mgr.get_status(proj["id"])
                self.assertEqual(st["state"], "completed", st.get("error"))
                self.assertEqual(st["updated_entries"], 6)
                self.assertEqual(st["retried_items"], 0)
                self.assertEqual(counts["single"], 0)
                self.assertEqual(counts["batch"], 3)  # 1 initial (6 lines) + 2 split halves (3 + 3)
        finally:
            mock.shutdown()
            mock.server_close()

    def test_langchain_agent_blocks_self_fix_and_human_questions(self) -> None:
        # 1. Natural sort orders Line_1, Line_2, ..., Line_10 properly
        keys = ["CS_A::Line_10", "CS_A::Line_2", "CS_A::Line_1"]
        self.assertEqual(sorted(keys, key=natural_sort_key), ["CS_A::Line_1", "CS_A::Line_2", "CS_A::Line_10"])
        self.assertEqual(_scene_prefix("Nuts", "CS_Intro::Line_1"), "Nuts::CS_Intro")

        # 2. Auto character discovery + speaker hint with registry
        from core.localization_agent import discover_characters
        auto_chars = discover_characters(
            [
                ("Nuts", {"key": "VO_May_010::Line_1", "source": "I don't wanna fall!"}),
                ("Nuts", {"key": "CS_Intro::Line_2", "source": "CC: - [Cody] Hey!"}),
            ],
            context_notes="May=ماي (أنثى)\nCody=كودي (ذكر)",
        )
        self.assertIn("أنثى", _detect_speaker_hint("VO_May_010::Line_1", "I don't wanna fall!", auto_chars)[0])
        self.assertIn("ذكر", _detect_speaker_hint("CS_Intro::Line_2", "CC: - [Cody] Hey!", auto_chars)[0])
        # Unknown character without manual notes stays unknown so agent asks user!
        unk_chars = discover_characters(
            [("Nuts", {"key": "CS_Boss::Line_1", "source": "CC: - [Mystery Hero] Stand back!"})],
            context_notes="",
        )
        self.assertEqual(unk_chars["mystery hero"]["gender"], "unknown")

        # 3. CC speaker labels [May] / [squirrel] do NOT trigger false VAR_MISMATCH, while {0} & CC/NO_CC/LINE_BLEED DO
        ok_sp, r_sp = check_translation_quality("CC: - [May] Yes!\\nNO_CC: - Yes!", "CC: - أيوه!\\nNO_CC: - أيوه!", [])
        self.assertTrue(ok_sp, r_sp)
        ok_sq, r_sq = check_translation_quality(
            "CC: (peephole)\\n- [squirrel] Who?\\nNO_CC: - Who?",
            "CC: (ثقب الباب)\\n- [Squirrel] مين؟\\nNO_CC: - مين؟",
            [],
        )
        self.assertTrue(ok_sq, r_sq)
        ok_cc, r_cc = check_translation_quality("CC: - [May] Yes!\\nNO_CC: - Yes!", "CC: - أيوه!", [])
        self.assertFalse(ok_cc)
        self.assertEqual(r_cc, "MISSING_CC_STRUCTURE")
        ok_bleed, r_bleed = check_translation_quality("Hurry!", "بسرعة!\\n30|يلا بينا!", [])
        self.assertFalse(ok_bleed)
        self.assertEqual(r_bleed, "LINE_BLEED")
        ok_trunc, r_trunc = check_translation_quality(
            "This is a fairly long sentence with multiple words to translate properly.", "أهلاً", []
        )
        self.assertFalse(ok_trunc)
        self.assertEqual(r_trunc, "TRUNCATED")

        # 4. Block parser & ?ASK extraction
        raw_blk = "<<<1>>>\nCC: - أهلاً!\nNO_CC: - أهلاً!\n<<<2>>>\n?ASK: هل المقصود هنا اسم علم أم فعل؟\nDRAFT: جربها"
        parsed = _parse_block_response(raw_blk)
        self.assertIn("NO_CC:", parsed[1])
        is_q, q_txt, q_draft = _extract_ask(parsed[2])
        self.assertTrue(is_q)
        self.assertIn("اسم علم", q_txt)
        self.assertEqual(q_draft, "جربها")

        # 5. Heavy harakat auto-strip (keeping natural tanween fatha like مرحباً)
        p = prepare_for_llm("Hello {0}")
        self.assertEqual(restore_from_llm("مَرْحَباً {0}", p, strip_diacritics=True), "مرحباً {0}")

        # 6. Full LangChain Agent loop against a mock OpenAI endpoint:
        #    Item 1: clean pass; Item 2: agent asks user; Item 3: fails CC once then self-fixes!
        call_num = {"n": 0}

        class MockAgentHandler(BaseHTTPRequestHandler):
            def log_message(self, format, *args):
                pass

            def do_POST(self):
                length = int(self.headers.get("Content-Length", "0"))
                body = json.loads(self.rfile.read(length).decode("utf-8"))
                user_msg = body["messages"][-1]["content"]
                call_num["n"] += 1
                if "Fix ONLY this localization" in user_msg:
                    content = "<<<1>>>\nCC: - [Cody] خلاص!\nNO_CC: - خلاص!"
                else:
                    content = (
                        "<<<1>>>\nمرحباً {Name}!\n"
                        "<<<2>>>\n?ASK: ما المقصود بهذا التعبير في سياق المشهد؟\nDRAFT: ده كلام فاضي\n"
                        "<<<3>>>\nCC: - [Cody] خلاص!"
                    )
                resp = {
                    "id": f"chatcmpl-{call_num['n']}",
                    "object": "chat.completion",
                    "created": 1700000000,
                    "model": "mock-agent",
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": content}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 20, "total_tokens": 30},
                }
                raw = json.dumps(resp, ensure_ascii=False).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

        mock = ThreadingHTTPServer(("127.0.0.1", 0), MockAgentHandler)
        port = mock.server_address[1]
        t = threading.Thread(target=mock.serve_forever, daemon=True)
        t.start()
        try:
            with tempfile.TemporaryDirectory() as td:
                store = ProjectStore(td)
                proj = store.create_or_load_project(scan_directory(td, name="AgentTest"))
                entries = [
                    {"key": "CS_Intro::Line_1", "source": "Hello {Name}!", "translation": "", "tags": ["{Name}"], "context": ""},
                    {"key": "CS_Intro::Line_2", "source": "Some ambiguous pun here", "translation": "", "tags": [], "context": ""},
                    {"key": "CS_Intro::Line_3", "source": "CC: - [Cody] Okay!\nNO_CC: - Okay!", "translation": "", "tags": [], "context": ""},
                ]
                store.save_sheets(proj["id"], {"Nuts": entries})
                mgr = LocalizationAgentManager(store)
                mgr.start(
                    proj["id"], f"http://127.0.0.1:{port}/v1", "sk-mock", "mock-agent",
                    mode="untranslated", scene_batch_size=10,
                )
                for _ in range(120):
                    st = mgr.get_status(proj["id"])
                    if st["state"] in ("completed", "error"):
                        break
                    time.sleep(0.05)

                st = mgr.get_status(proj["id"])
                self.assertEqual(st["state"], "completed", st.get("error"))
                self.assertEqual(st["updated_entries"], 2)
                self.assertEqual(st["self_fixed"], 1)
                # 1 auto-discovered CHARACTER_GENDER question (Cody) + 1 AGENT_ASKED question (Line_2)
                self.assertEqual(st["questions_added"], 2)
                self.assertEqual(st["pending_questions_count"], 2)
                reasons = {q["reason_code"] for q in st["pending_questions"]}
                self.assertEqual(reasons, {"CHARACTER_GENDER", "AGENT_ASKED"})

                # Answer the CHARACTER_GENDER question -> marks Cody confirmed male
                q_gender = next(q for q in st["pending_questions"] if q["reason_code"] == "CHARACTER_GENDER")
                ans_g = mgr.answer_question(proj["id"], q_gender["id"], "كودي | ذكر")
                self.assertTrue(ans_g["characters"]["cody"]["confirmed"])
                self.assertEqual(ans_g["characters"]["cody"]["gender"], "male")

                # Answer the AGENT_ASKED dialogue question -> updates sheet atomically and clears queue
                q_line = next(q for q in st["pending_questions"] if q["reason_code"] == "AGENT_ASKED")
                ans = mgr.answer_question(proj["id"], q_line["id"], "مجرد مزاح")
                self.assertTrue(ans["updated_sheet"])
                self.assertEqual(ans["remaining_questions"], 0)

                loaded = {e["key"]: e["translation"] for e in store.load_sheets(proj["id"])["Nuts"]}
                self.assertEqual(loaded["CS_Intro::Line_1"], "مرحباً {Name}!")
                self.assertEqual(loaded["CS_Intro::Line_2"], "مجرد مزاح")
                self.assertIn("NO_CC:", loaded["CS_Intro::Line_3"])

                # 7. Token-budget dynamic batching packs tiny micro-scenes into 1 balanced batch
                micro = {
                    f"Nuts::VO_Bark_{i}": [("Nuts", {"key": f"VO_Bark_{i}::VL_0", "source": "Jump!"})]
                    for i in range(10)
                }
                packed = LocalizationAgentManager._pack_token_budget_batches(micro, max_lines=20, max_chars=1800)
                self.assertEqual(len(packed), 1)
                self.assertEqual(len(packed[0][1]), 10)
                self.assertIn("+9 مشهد", packed[0][0])

                # 8. JSONL WAL append + replay + clear crash recovery
                mgr._append_wal(proj["id"], [{"sheet": "Nuts", "key": "CS_Intro::Line_1", "translation": "أهلاً {Name}!"}])
                sheets_re = store.load_sheets(proj["id"])
                sheets_re["Nuts"][0]["translation"] = ""
                replayed = mgr._replay_wal(proj["id"], sheets_re)
                self.assertEqual(replayed, 1)
                self.assertEqual(sheets_re["Nuts"][0]["translation"], "أهلاً {Name}!")
                mgr._clear_wal(proj["id"])
                self.assertEqual(mgr._replay_wal(proj["id"], sheets_re), 0)

                # 9. Generic regex validation + event/object exclusion (zero hardcoded names)
                from core.localization_agent import _safe_compile_speaker_regex
                self.assertIsNone(_safe_compile_speaker_regex("[unclosed", ["A_B"]))
                self.assertIsNone(_safe_compile_speaker_regex(r".*", ["A_B"]))  # no capture group
                self.assertIsNotNone(_safe_compile_speaker_regex(r"DLG_(?P<name>[A-Z][a-z]+)_", ["DLG_Zara_01"]))
                custom_chars = discover_characters(
                    [
                        ("S", {"key": "DLG_Zara_01", "source": "Hello!"}),
                        ("S", {"key": "DLG_Zara_02", "source": "Follow me!"}),
                        ("S", {"key": "DLG_Periscope_01", "source": "What is that?"}),
                        ("S", {"key": "DLG_Periscope_02", "source": "Look!"}),
                    ],
                    key_speaker_regex=r"DLG_(?P<name>[A-Z][a-z]+)_",
                    extra_ignore_words={"Periscope"},
                )
                self.assertIn("zara", custom_chars)
                self.assertNotIn("periscope", custom_chars)

                # 10. Blind-audit regressions: standalone CC:, PROMPT_ECHO, 2nd-person gender, printf vars, corrupt WAL scalar
                from core.localization_agent import evaluate_translation_line
                ok_solo_cc, r_solo_cc = check_translation_quality("CC: (Cody chuckling)", "(كودي بيضحك)", [])
                self.assertFalse(ok_solo_cc)
                self.assertEqual(r_solo_cc, "MISSING_CC_STRUCTURE")
                ok_echo, iss_echo, _ = evaluate_translation_line("Hello", "جولة الإصلاح 1/2", [])
                self.assertFalse(ok_echo)
                self.assertIn("PROMPT_ECHO", iss_echo)
                ok_2p, iss_2p, _ = evaluate_translation_line(
                    "Why are you scared?", "ليه إنتِ خايفة؟", [],
                    speaker_rec={"name": "Hero", "gender": "male", "confirmed": True, "confidence": "high"},
                )
                self.assertTrue(ok_2p, iss_2p)
                ok_pf, r_pf = check_translation_quality("Speed: %.2f [name!t]", "السرعة: [name!t]", [])
                self.assertFalse(ok_pf)
                self.assertEqual(r_pf, "VAR_MISMATCH")
                # Corrupt scalar line in WAL must not crash replay
                wp = mgr._wal_path(proj["id"])
                with open(wp, "a", encoding="utf-8") as wf:
                    wf.write("123\n{bad json\n")
                self.assertEqual(mgr._replay_wal(proj["id"], sheets_re), 0)
                mgr._clear_wal(proj["id"])

                # 11. Pydantic BatchTranslationOutput parsing + [SCENE: ...] harness sanitization
                from core.localization_agent import _parse_structured_batch_output, _sanitize_harness_echo
                pyd_json = json.dumps({
                    "items": [
                        {"id": 1, "translation": "هتستسلم تاني؟", "ask_user": False, "question_ar": ""},
                        {"id": 2, "translation": "مسودة", "ask_user": True, "question_ar": "تأكيد المعنى؟"},
                    ]
                }, ensure_ascii=False)
                p_tr, p_ask = _parse_structured_batch_output(pyd_json)
                self.assertEqual(p_tr[1], "هتستسلم تاني؟")
                self.assertEqual(p_ask[2][0], "تأكيد المعنى؟")
                self.assertEqual(
                    _sanitize_harness_echo("[SCENE: Nuts::Intro]\nهتستسلم تاني؟"),
                    "هتستسلم تاني؟",
                )

                # 12. Regression: repair loop MUST parse Pydantic JSON (no ENGLISH_LEFTOVER:items,translation,ask)
                class _FakeResp:
                    def __init__(self, content: str) -> None:
                        self.content = content

                class _RepairMockLLM:
                    def __init__(self, replies: list[str]) -> None:
                        self._replies = list(replies)
                        self.calls = 0

                    def invoke(self, messages):
                        out = self._replies[min(self.calls, len(self._replies) - 1)]
                        self.calls += 1
                        return _FakeResp(out)

                draft_llm = _RepairMockLLM([
                    json.dumps({"items": [{"id": 1, "translation": "wins!", "ask_user": False, "question_ar": ""}]}, ensure_ascii=False)
                ])
                repair_llm = _RepairMockLLM([
                    json.dumps({"items": [{"id": 1, "translation": "يا سلام!", "ask_user": False, "question_ar": ""}]}, ensure_ascii=False)
                ])
                rep_res = mgr._run_scene_harness(
                    draft_llm,
                    repair_llm,
                    "ItTakesTwo",
                    "Nuts::TestScene",
                    [("Nuts", {"key": "Nuts::322427A2455B965D94FFEF928F13CB9C", "source": "wins!"})],
                    [],
                    {},
                    "Natural Egyptian Arabic",
                    "",
                    "",
                    "Arabic",
                    False,
                    max_repair_rounds=2,
                )
                self.assertEqual(rep_res["self_fixed"], 1)
                self.assertEqual(rep_res["questions"], 0)
                self.assertEqual(rep_res["results"][0]["status"], "self_fixed")
                self.assertEqual(rep_res["results"][0]["translation"], "يا سلام!")
                self.assertNotIn("items", rep_res["results"][0]["translation"])
        finally:
            mock.shutdown()
            mock.server_close()


if __name__ == "__main__":
    unittest.main()

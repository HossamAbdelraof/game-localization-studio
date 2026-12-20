"""Arabic font catalog, upload validation, SDF atlas generation, preview rendering, and Unity TMP patching."""

from __future__ import annotations

import hashlib
import io
import os
import re
import struct
from typing import Any

import numpy as np
from PIL import Image, ImageDraw, ImageFont
from scipy.ndimage import distance_transform_edt

from .arabic_shaper import _ARABIC_FORMS, process_arabic_text
from .unity_io import SerializedFileV22, UnityFSBundle

ATLAS_SIZE = 1024
PADDING = 5
SUPERSAMPLE = 4

_ISOLATED_TO_BASE: dict[int, int] = {
    forms[0]: base for base, forms in _ARABIC_FORMS.items() if base != 0x0640
}

# Silksong fallback PathIDs (used only when lookup by m_Name does not match)
_SILKSONG_FALLBACK_PIDS = {
    "russian_body": 5794433375224441010,
    "russian_body_fallback": -251764186705980496,
    "russian_title": -483862280336074028,
    "russian_title_fallback": -432279378924626555,
}

_RESS_OFFSET_TITLE_FALLBACK = 0
_RESS_OFFSET_BODY_FALLBACK = 1048576

_SYSTEM_ARABIC_FONTS = [
    ("arabtype.ttf", "Arabic Typesetting"),
    ("trado.ttf", "Traditional Arabic"),
    ("arial.ttf", "Arial"),
    ("tahoma.ttf", "Tahoma"),
    ("segoeui.ttf", "Segoe UI"),
]

# In-memory cache: (abs_path, mtime, render_size, bold_dilate_4x, atlas_size, padding) -> (atlas, glyphs, meta)
_SDF_CACHE: dict[tuple[str, float, int, float, int, int], tuple[np.ndarray, dict[int, tuple[float, ...]], dict[str, Any]]] = {}
_SDF_CACHE_ORDER: list[tuple[str, float, int, float, int, int]] = []
_SDF_CACHE_MAX = 8


def _font_id_for(source: str, filename: str) -> str:
    return f"{source}:{filename}"


def list_fonts(fonts_dir: str) -> list[dict[str, Any]]:
    """List bundled/uploaded OFL fonts and Arabic-capable Windows system fonts."""
    out: list[dict[str, Any]] = []
    if os.path.isdir(fonts_dir):
        for fn in sorted(os.listdir(fonts_dir)):
            if not fn.lower().endswith((".ttf", ".otf")):
                continue
            full = os.path.join(fonts_dir, fn)
            if not os.path.isfile(full):
                continue
            stem = os.path.splitext(fn)[0]
            out.append(
                {
                    "id": _font_id_for("studio", fn),
                    "name": stem.replace("-", " ").replace("_", " "),
                    "filename": fn,
                    "path": full,
                    "size_bytes": os.path.getsize(full),
                    "is_ofl": True,
                    "source": "studio",
                    "license": "SIL OFL 1.1",
                    "is_default": fn.lower() == "amiri-regular.ttf",
                }
            )

    win_fonts_dir = os.path.join(os.environ.get("WINDIR", r"C:\Windows"), "Fonts")
    if os.path.isdir(win_fonts_dir):
        for fn, display in _SYSTEM_ARABIC_FONTS:
            full = os.path.join(win_fonts_dir, fn)
            if os.path.isfile(full):
                out.append(
                    {
                        "id": _font_id_for("system", fn),
                        "name": display,
                        "filename": fn,
                        "path": full,
                        "size_bytes": os.path.getsize(full),
                        "is_ofl": False,
                        "source": "system",
                        "license": "خط نظام (للتجربة المحلية فقط)",
                        "is_default": False,
                    }
                )
    return out


def resolve_font_path(fonts_dir: str, font_id: str = "") -> str:
    """Resolve font_id safely to an existing .ttf/.otf file path (defaults to Amiri-Regular.ttf)."""
    catalog = list_fonts(fonts_dir)
    if not catalog:
        raise FileNotFoundError("لا توجد أي خطوط متاحة داخل الاستوديو.")
    if font_id:
        for item in catalog:
            if item["id"] == font_id or item["filename"].lower() == font_id.lower():
                return str(item["path"])
        raise FileNotFoundError(f"تعذر العثور على الخط المطلوب: {font_id}")
    default_item = next((i for i in catalog if i["is_default"]), catalog[0])
    return str(default_item["path"])


def save_uploaded_font(fonts_dir: str, filename: str, raw_bytes: bytes) -> dict[str, Any]:
    """Validate and save an uploaded .ttf/.otf font inside studio/fonts/."""
    base = os.path.basename(filename.strip())
    stem, ext = os.path.splitext(base)
    ext = ext.lower()
    if ext not in (".ttf", ".otf"):
        raise ValueError("صيغة الخط غير مدعومة. المسموح: TTF أو OTF فقط.")
    if not raw_bytes or len(raw_bytes) < 128:
        raise ValueError("ملف الخط فارغ أو غير صالح.")

    # Validate loadable via FreeType / Pillow
    try:
        ImageFont.truetype(io.BytesIO(raw_bytes), 32)
    except Exception as exc:
        raise ValueError(f"ملف الخط تالف أو لا يمكن قراءته: {exc}") from exc

    safe_stem = re.sub(r"[^A-Za-z0-9._-]+", "_", stem).strip("._-") or f"font_{hashlib.sha1(raw_bytes).hexdigest()[:8]}"
    safe_name = f"{safe_stem}{ext}"
    os.makedirs(fonts_dir, exist_ok=True)
    dst = os.path.join(fonts_dir, safe_name)
    with open(dst, "wb") as f:
        f.write(raw_bytes)

    return {
        "id": _font_id_for("studio", safe_name),
        "name": safe_stem.replace("-", " ").replace("_", " "),
        "filename": safe_name,
        "path": dst,
        "size_bytes": len(raw_bytes),
        "is_ofl": True,
        "source": "studio",
        "license": "خط مرفوع (تحقق من الترخيص قبل النشر)",
        "is_default": False,
    }


def _collect_glyph_codepoints() -> tuple[list[int], dict[int, int]]:
    """Return sorted unique codepoints and base->isolated aliases for Arabic TMP fonts."""
    cps = set(range(0xFE80, 0xFEFD))  # Presentation Forms-B
    cps.update(
        [
            0x0020,  # space
            0x060C,  # ،
            0x061B,  # ؛
            0x061F,  # ؟
            0x0640,  # ـ
            0x00AB,  # «
            0x00BB,  # »
            0x2026,  # …
            0x2014,  # —
            0x2013,  # –
        ]
    )
    cps.update(range(0x0660, 0x066A))  # Arabic-Indic digits ٠-٩
    aliases = {base: forms[0] for base, forms in _ARABIC_FORMS.items() if base != 0x0640}
    return sorted(cps), aliases


def _render_sdf_glyph(
    font_4x: ImageFont.FreeTypeFont,
    render_char: str,
    render_size: int,
    bold_dilate_4x: float = 0.0,
    padding: int = PADDING,
) -> tuple[np.ndarray, float, float, float, float, float] | None:
    ss = SUPERSAMPLE
    pad_4x = padding * ss
    px_size_4x = render_size * ss

    canvas_w = px_size_4x * 2
    canvas_h = px_size_4x * 2
    baseline_y = int(px_size_4x * 1.25)
    origin_x = int(px_size_4x * 0.6)

    im = Image.new("L", (canvas_w, canvas_h), 0)
    draw = ImageDraw.Draw(im)
    draw.text((origin_x, baseline_y), render_char, fill=255, font=font_4x, anchor="ls")
    arr = np.asarray(im, dtype=np.uint8)
    mask = arr >= 128

    advance_1x = float(font_4x.getlength(render_char)) / ss
    ys, xs = np.where(mask)
    if len(xs) == 0:
        return None

    min_x = (int(xs.min()) // ss) * ss
    min_y = (int(ys.min()) // ss) * ss
    max_x = ((int(xs.max()) + ss) // ss) * ss
    max_y = ((int(ys.max()) + ss) // ss) * ss

    crop_x0 = max(0, min_x - pad_4x)
    crop_y0 = max(0, min_y - pad_4x)
    crop_x1 = min(canvas_w, max_x + pad_4x)
    crop_y1 = min(canvas_h, max_y + pad_4x)

    w4 = ((crop_x1 - crop_x0) // ss) * ss
    h4 = ((crop_y1 - crop_y0) // ss) * ss
    sub_mask = mask[crop_y0 : crop_y0 + h4, crop_x0 : crop_x0 + w4]

    dist_in = distance_transform_edt(sub_mask)
    dist_out = distance_transform_edt(~sub_mask)
    signed_dist = dist_in - dist_out + bold_dilate_4x

    spread_4x = float(padding * ss)
    sdf_4x = np.clip(128.0 + (signed_dist / spread_4x) * 127.0, 0.0, 255.0)
    tile_1x = sdf_4x.reshape(h4 // ss, ss, w4 // ss, ss).mean(axis=(1, 3))
    tile_u8 = np.clip(np.rint(tile_1x), 0, 255).astype(np.uint8)

    ink_w = (max_x - min_x) / ss
    ink_h = (max_y - min_y) / ss
    x_offset = (min_x - origin_x) / ss
    y_offset = (baseline_y - min_y) / ss
    return tile_u8, ink_w, ink_h, x_offset, y_offset, advance_1x


def generate_sdf_atlas(
    font_path: str,
    render_size: int = 90,
    bold_dilate_4x: float = 1.4,
    atlas_size: int = ATLAS_SIZE,
    padding: int = PADDING,
) -> tuple[np.ndarray, dict[int, tuple[float, float, float, float, float, float, float, float]], dict[str, Any]]:
    """Generate a top-down SDF atlas and TMP_Glyph table with LRU caching."""
    abs_path = os.path.abspath(font_path)
    mtime = os.path.getmtime(abs_path)
    cache_key = (abs_path, mtime, int(render_size), round(float(bold_dilate_4x), 2), int(atlas_size), int(padding))
    if cache_key in _SDF_CACHE:
        return _SDF_CACHE[cache_key]  # type: ignore[return-value]

    font_4x = ImageFont.truetype(abs_path, render_size * SUPERSAMPLE)

    def _raw_bmp(ch: str) -> bytes:
        im = Image.new("L", (220, 220), 0)
        ImageDraw.Draw(im).text((80, 140), ch, fill=255, font=font_4x, anchor="ls")
        return im.tobytes()

    notdef_bmp = _raw_bmp("\u0378")

    codepoints, aliases = _collect_glyph_codepoints()
    atlas = np.zeros((atlas_size, atlas_size), dtype=np.uint8)
    glyphs: dict[int, tuple[float, float, float, float, float, float, float, float]] = {}

    shelf_x = 1
    shelf_y = 1
    shelf_h = 0

    for cp in codepoints:
        if cp == 0x0020:
            adv = max(14.0, round(font_4x.getlength(" ") / SUPERSAMPLE, 2))
            if adv < 14.0:
                adv = round(render_size * 0.25, 2)
            glyphs[cp] = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, adv, 1.0)
            continue

        render_cp = _ISOLATED_TO_BASE.get(cp, cp)
        render_ch = chr(render_cp)
        if _raw_bmp(render_ch) == notdef_bmp:
            # Skip gracefully if a custom font omits an optional glyph
            continue

        res = _render_sdf_glyph(font_4x, render_ch, render_size, bold_dilate_4x=bold_dilate_4x, padding=padding)
        if res is None:
            glyphs[cp] = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, round(render_size * 0.25, 2), 1.0)
            continue

        tile, ink_w, ink_h, x_off, y_off, adv = res
        th, tw = tile.shape
        if shelf_x + tw + 1 > atlas_size:
            shelf_x = 1
            shelf_y += shelf_h + 1
            shelf_h = 0
        if shelf_y + th + 1 > atlas_size:
            raise RuntimeError(
                f"مساحة الأطلس ممتلئة عند المحرف U+{cp:04X}! قلل حجم التصيير (الحالي {render_size})."
            )

        atlas[shelf_y : shelf_y + th, shelf_x : shelf_x + tw] = tile
        gx = float(shelf_x + padding)
        gy_top_down = float(shelf_y + padding)
        glyphs[cp] = (gx, gy_top_down, float(ink_w), float(ink_h), float(x_off), float(y_off), float(adv), 1.0)

        shelf_x += tw + 1
        shelf_h = max(shelf_h, th)

    for base_cp, iso_cp in aliases.items():
        if iso_cp in glyphs and base_cp not in glyphs:
            glyphs[base_cp] = glyphs[iso_cp]

    meta = {
        "glyph_count": len(glyphs),
        "packed_height": int(shelf_y + shelf_h),
        "atlas_size": int(atlas_size),
        "render_size": int(render_size),
        "bold_dilate": float(bold_dilate_4x),
    }

    _SDF_CACHE[cache_key] = (atlas, glyphs, meta)
    _SDF_CACHE_ORDER.append(cache_key)
    while len(_SDF_CACHE_ORDER) > _SDF_CACHE_MAX:
        old_key = _SDF_CACHE_ORDER.pop(0)
        _SDF_CACHE.pop(old_key, None)

    return atlas, glyphs, meta


def render_atlas_png(atlas_topdown: np.ndarray) -> bytes:
    buf = io.BytesIO()
    Image.fromarray(atlas_topdown, mode="L").save(buf, format="PNG")
    return buf.getvalue()


def render_sdf_preview_png(
    atlas_topdown: np.ndarray,
    glyphs: dict[int, tuple[float, float, float, float, float, float, float, float]],
    sample_text: str,
    max_chars: int = 42,
    enable_shaping: bool = True,
) -> bytes:
    """Simulate Unity TMP SDF rendering onto a dark canvas (#14161C)."""
    ress_bottom_up = np.flipud(atlas_topdown)
    gpu_top_down = np.flipud(ress_bottom_up)

    lines_in = [ln.strip() for ln in sample_text.replace("<br>", "\n").splitlines() if ln.strip()]
    if not lines_in:
        lines_in = ["أهلاً بك في استوديو تعريب الألعاب!"]

    visual_lines: list[str] = []
    for ln in lines_in:
        processed = process_arabic_text(
            ln,
            max_chars=max_chars,
            align_right=False,
            line_break="<br>",
            enable_shaping=enable_shaping,
        )
        visual_lines.extend(processed.split("<br>"))

    scale = 0.50
    line_step = 44.0
    img_w = 960
    img_h = max(200, int(70 + len(visual_lines) * line_step + 35))
    canvas = np.zeros((img_h, img_w, 3), dtype=np.uint8)
    canvas[:, :] = (20, 22, 28)

    space_glyph = glyphs.get(0x0020, (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 22.0, 1.0))
    line_y = 66.0

    for line in visual_lines:
        total_w = sum(glyphs.get(ord(ch), space_glyph)[6] * scale for ch in line)
        pen_x = img_w - 38.0 - total_w
        for ch in line:
            g = glyphs.get(ord(ch), space_glyph)
            gx, gy_td, gw, gh, xo, yo, xa, _ = g
            if gw > 0 and gh > 0:
                y_top = int(round(gy_td))
                y_bot = int(round(gy_td + gh))
                x0 = int(round(gx))
                x1 = int(round(gx + gw))
                patch = gpu_top_down[y_top:y_bot, x0:x1]
                if patch.size > 0:
                    dst_x = int(round(pen_x + xo * scale))
                    dst_y = int(round(line_y - yo * scale))
                    dst_w = max(1, int(round(gw * scale)))
                    dst_h = max(1, int(round(gh * scale)))
                    p_img = Image.fromarray(patch, mode="L").resize((dst_w, dst_h), Image.BILINEAR)
                    p_arr = np.asarray(p_img, dtype=np.float32)
                    alpha = np.clip((p_arr - 116.0) / 24.0, 0.0, 1.0)[:, :, None]
                    y_end = min(img_h, dst_y + dst_h)
                    x_end = min(img_w, dst_x + dst_w)
                    sy0 = max(0, -dst_y)
                    sx0 = max(0, -dst_x)
                    dy0 = max(0, dst_y)
                    dx0 = max(0, dst_x)
                    if y_end > dy0 and x_end > dx0:
                        a_crop = alpha[sy0 : sy0 + (y_end - dy0), sx0 : sx0 + (x_end - dx0)]
                        fg = np.array([238.0, 234.0, 224.0])
                        bg = canvas[dy0:y_end, dx0:x_end].astype(np.float32)
                        canvas[dy0:y_end, dx0:x_end] = np.clip(bg * (1.0 - a_crop) + fg * a_crop, 0, 255).astype(np.uint8)
            pen_x += xa * scale
        line_y += line_step

    buf = io.BytesIO()
    Image.fromarray(canvas, mode="RGB").save(buf, format="PNG")
    return buf.getvalue()


def render_ttf_preview_png(font_path: str, sample_text: str, font_size: int = 38, max_chars: int = 44) -> bytes:
    """Fast FreeType preview PNG onto a dark canvas (#14161C), safe even without libraqm."""
    font = ImageFont.truetype(font_path, font_size)
    raw_lines = [ln.strip() for ln in sample_text.replace("<br>", "\n").splitlines() if ln.strip()]
    if not raw_lines:
        raw_lines = ["أهلاً بك في استوديو تعريب الألعاب!"]

    visual_lines: list[str] = []
    for ln in raw_lines:
        processed = process_arabic_text(ln, max_chars=max_chars, align_right=False, line_break="<br>", enable_shaping=True)
        visual_lines.extend(processed.split("<br>"))

    # Replace isolated Presentation Forms-B with base chars only if font lacks them
    def _raw_bmp(ch: str) -> bytes:
        im = Image.new("L", (100, 100), 0)
        ImageDraw.Draw(im).text((35, 65), ch, fill=255, font=font, anchor="ls")
        return im.tobytes()

    notdef = _raw_bmp("\u0378")
    safe_lines: list[str] = []
    for vl in visual_lines:
        chars = []
        for ch in vl:
            cp = ord(ch)
            if cp in _ISOLATED_TO_BASE and _raw_bmp(ch) == notdef:
                chars.append(chr(_ISOLATED_TO_BASE[cp]))
            else:
                chars.append(ch)
        safe_lines.append("".join(chars))

    line_step = int(font_size * 1.48)
    img_w = 960
    img_h = max(200, 64 + len(safe_lines) * line_step + 32)
    im = Image.new("RGB", (img_w, img_h), (20, 22, 28))
    draw = ImageDraw.Draw(im)

    y = 60
    for sl in safe_lines:
        tw = font.getlength(sl)
        draw.text((img_w - 38 - tw, y), sl, fill=(238, 234, 224), font=font, anchor="ls")
        y += line_step

    buf = io.BytesIO()
    im.save(buf, format="PNG")
    return buf.getvalue()


def _read_monobehaviour_name(raw: bytes) -> str | None:
    try:
        if len(raw) < 36:
            return None
        nlen = struct.unpack_from("<I", raw, 28)[0]
        if nlen > 256 or 32 + nlen > len(raw):
            return None
        return raw[32 : 32 + nlen].decode("utf-8")
    except (UnicodeDecodeError, struct.error):
        return None


def _patch_tmp_fallback_asset(
    raw: bytes,
    glyphs: dict[int, tuple[float, float, float, float, float, float, float, float]],
    point_size: float,
    line_height: float,
    ascender: float,
    cap_height: float,
    descender: float,
    padding: int = PADDING,
    atlas_size: int = ATLAS_SIZE,
) -> bytes:
    p = 28
    nlen = struct.unpack_from("<I", raw, p)[0]
    p += 4 + ((nlen + 3) & ~3)
    p += 4 + 12 + 8
    fnlen = struct.unpack_from("<I", raw, p)[0]
    p += 4 + ((fnlen + 3) & ~3)

    fi_offset = p
    orig_fi = list(struct.unpack_from("<ffifffffffffffffff", raw, fi_offset))
    p += 18 * 4
    atlas_pptr = raw[p : p + 12]
    p += 12

    gc = struct.unpack_from("<i", raw, p)[0]
    p += 4 + gc * 36
    kc = struct.unpack_from("<i", raw, p)[0]
    p += 4 + kc * 12
    trailing_rest = raw[p:]

    orig_fi[0] = point_size
    orig_fi[1] = 1.0
    orig_fi[2] = len(glyphs)
    orig_fi[3] = line_height
    orig_fi[4] = 0.0
    orig_fi[5] = ascender
    orig_fi[6] = cap_height
    orig_fi[7] = descender
    orig_fi[15] = float(padding)
    orig_fi[16] = float(atlas_size)
    orig_fi[17] = float(atlas_size)

    out = bytearray(raw[:fi_offset])
    out.extend(struct.pack("<ffifffffffffffffff", *orig_fi))
    out.extend(atlas_pptr)
    out.extend(struct.pack("<i", len(glyphs)))
    for cp in sorted(glyphs):
        x, y, w, h, xo, yo, xa, sc = glyphs[cp]
        out.extend(struct.pack("<iffffffff", cp, x, y, w, h, xo, yo, xa, sc))
    out.extend(struct.pack("<i", 0))
    out.extend(trailing_rest)
    return bytes(out)


def _append_fallback_pptr(raw: bytes, fallback_pid: int) -> bytes:
    p = 28
    nlen = struct.unpack_from("<I", raw, p)[0]
    p += 4 + ((nlen + 3) & ~3)
    p += 4 + 12 + 8
    fnlen = struct.unpack_from("<I", raw, p)[0]
    p += 4 + ((fnlen + 3) & ~3)
    p += 18 * 4 + 12
    gc = struct.unpack_from("<i", raw, p)[0]
    p += 4 + gc * 36
    kc = struct.unpack_from("<i", raw, p)[0]
    p += 4 + kc * 12 + 12
    fb_count_off = p
    fbc = struct.unpack_from("<i", raw, fb_count_off)[0]
    p += 4
    existing = [struct.unpack_from("<iq", raw, p + i * 12) for i in range(fbc)]
    if any(pid == fallback_pid for _, pid in existing):
        return raw
    insert_at = p + fbc * 12
    out = bytearray(raw[:fb_count_off])
    out.extend(struct.pack("<i", fbc + 1))
    out.extend(raw[p:insert_at])
    out.extend(struct.pack("<iq", 0, fallback_pid))
    out.extend(raw[insert_at:])
    return bytes(out)


def patch_unity_tmp_bundle(
    bundle_bytes: bytes,
    body_atlas: np.ndarray,
    body_glyphs: dict[int, tuple[float, float, float, float, float, float, float, float]],
    title_atlas: np.ndarray,
    title_glyphs: dict[int, tuple[float, float, float, float, float, float, float, float]],
    lang_prefix: str = "russian",
) -> bytes:
    """Patch a UnityFS TMP font bundle by asset m_Name with PathID fallback for Silksong."""
    bundle = UnityFSBundle(bundle_bytes)
    if len(bundle.node_blobs) < 2:
        raise ValueError("حزمة الخط لا تحتوي على ملف .resS متوقع.")

    cab_name, cab_flags, cab_bytes = bundle.node_blobs[0]
    ress_name, ress_flags, ress_bytes = bundle.node_blobs[1]

    expected_ress = 2 * ATLAS_SIZE * ATLAS_SIZE
    if len(ress_bytes) < expected_ress:
        raise ValueError(f"حجم ملف .resS ({len(ress_bytes)}) أصغر من المتوقع لحزمتي 1024×1024 ({expected_ress}).")

    sf = SerializedFileV22(cab_bytes)
    by_pid = {o.path_id: o for o in sf.objects}
    by_name: dict[str, int] = {}
    for o in sf.objects:
        if o.class_id != 114:
            continue
        name = _read_monobehaviour_name(o.raw_data)
        if name:
            by_name[name] = o.path_id

    def resolve_pid(asset_name: str) -> int:
        if asset_name in by_name:
            return by_name[asset_name]
        fallback_pid = _SILKSONG_FALLBACK_PIDS.get(asset_name)
        if fallback_pid is not None and fallback_pid in by_pid:
            return fallback_pid
        raise KeyError(f"تعذر العثور على أصل الخط داخل الحزمة: {asset_name}")

    pid_body = resolve_pid(f"{lang_prefix}_body")
    pid_body_fb = resolve_pid(f"{lang_prefix}_body_fallback")
    pid_title = resolve_pid(f"{lang_prefix}_title")
    pid_title_fb = resolve_pid(f"{lang_prefix}_title_fallback")

    replacements = {
        pid_body_fb: _patch_tmp_fallback_asset(
            by_pid[pid_body_fb].raw_data,
            body_glyphs,
            point_size=64.0,
            line_height=76.0,
            ascender=56.0,
            cap_height=44.0,
            descender=-26.0,
        ),
        pid_title_fb: _patch_tmp_fallback_asset(
            by_pid[pid_title_fb].raw_data,
            title_glyphs,
            point_size=58.0,
            line_height=72.0,
            ascender=56.0,
            cap_height=44.0,
            descender=-26.0,
        ),
        pid_body: _append_fallback_pptr(by_pid[pid_body].raw_data, pid_body_fb),
        pid_title: _append_fallback_pptr(by_pid[pid_title].raw_data, pid_title_fb),
    }

    new_cab = sf.rebuild(replacements)
    ress_arr = bytearray(ress_bytes)
    title_bu = np.flipud(title_atlas).tobytes()
    body_bu = np.flipud(body_atlas).tobytes()
    expected_single = ATLAS_SIZE * ATLAS_SIZE
    if len(title_bu) != expected_single or len(body_bu) != expected_single:
        raise ValueError("أبعاد أطلس الـ SDF لا تطابق 1024×1024.")

    ress_arr[_RESS_OFFSET_TITLE_FALLBACK : _RESS_OFFSET_TITLE_FALLBACK + expected_single] = title_bu
    ress_arr[_RESS_OFFSET_BODY_FALLBACK : _RESS_OFFSET_BODY_FALLBACK + expected_single] = body_bu

    bundle.node_blobs[0] = (cab_name, cab_flags, new_cab)
    bundle.node_blobs[1] = (ress_name, ress_flags, bytes(ress_arr))
    return bundle.write()

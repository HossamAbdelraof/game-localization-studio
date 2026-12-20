"""Reusable Arabic Presentation Forms-B shaper and tag-aware multi-line RTL wrapper."""

from __future__ import annotations

import re

# Map Arabic base letters to (isolated, final, initial, medial) in Presentation Forms-B.
_ARABIC_FORMS: dict[int, tuple[int, int | None, int | None, int | None]] = {
    0x0621: (0xFE80, None, None, None),        # ء
    0x0622: (0xFE81, 0xFE82, None, None),      # آ
    0x0623: (0xFE83, 0xFE84, None, None),      # أ
    0x0624: (0xFE85, 0xFE86, None, None),      # ؤ
    0x0625: (0xFE87, 0xFE88, None, None),      # إ
    0x0626: (0xFE89, 0xFE8A, 0xFE8B, 0xFE8C),  # ئ
    0x0627: (0xFE8D, 0xFE8E, None, None),      # ا
    0x0628: (0xFE8F, 0xFE90, 0xFE91, 0xFE92),  # ب
    0x0629: (0xFE93, 0xFE94, None, None),      # ة
    0x062A: (0xFE95, 0xFE96, 0xFE97, 0xFE98),  # ت
    0x062B: (0xFE99, 0xFE9A, 0xFE9B, 0xFE9C),  # ث
    0x062C: (0xFE9D, 0xFE9E, 0xFE9F, 0xFEA0),  # ج
    0x062D: (0xFEA1, 0xFEA2, 0xFEA3, 0xFEA4),  # ح
    0x062E: (0xFEA5, 0xFEA6, 0xFEA7, 0xFEA8),  # خ
    0x062F: (0xFEA9, 0xFEAA, None, None),      # د
    0x0630: (0xFEAB, 0xFEAC, None, None),      # ذ
    0x0631: (0xFEAD, 0xFEAE, None, None),      # ر
    0x0632: (0xFEAF, 0xFEB0, None, None),      # ز
    0x0633: (0xFEB1, 0xFEB2, 0xFEB3, 0xFEB4),  # س
    0x0634: (0xFEB5, 0xFEB6, 0xFEB7, 0xFEB8),  # ش
    0x0635: (0xFEB9, 0xFEBA, 0xFEBB, 0xFEBC),  # ص
    0x0636: (0xFEBD, 0xFEBE, 0xFEBF, 0xFEC0),  # ض
    0x0637: (0xFEC1, 0xFEC2, 0xFEC3, 0xFEC4),  # ط
    0x0638: (0xFEC5, 0xFEC6, 0xFEC7, 0xFEC8),  # ظ
    0x0639: (0xFEC9, 0xFECA, 0xFECB, 0xFECC),  # ع
    0x063A: (0xFECD, 0xFECE, 0xFECF, 0xFED0),  # غ
    0x0640: (0x0640, 0x0640, 0x0640, 0x0640),  # ـ
    0x0641: (0xFED1, 0xFED2, 0xFED3, 0xFED4),  # ف
    0x0642: (0xFED5, 0xFED6, 0xFED7, 0xFED8),  # ق
    0x0643: (0xFED9, 0xFEDA, 0xFEDB, 0xFEDC),  # ك
    0x0644: (0xFEDD, 0xFEDE, 0xFEDF, 0xFEE0),  # ل
    0x0645: (0xFEE1, 0xFEE2, 0xFEE3, 0xFEE4),  # م
    0x0646: (0xFEE5, 0xFEE6, 0xFEE7, 0xFEE8),  # ن
    0x0647: (0xFEE9, 0xFEEA, 0xFEEB, 0xFEEC),  # ه
    0x0648: (0xFEED, 0xFEEE, None, None),      # و
    0x0649: (0xFEEF, 0xFEF0, None, None),      # ى
    0x064A: (0xFEF1, 0xFEF2, 0xFEF3, 0xFEF4),  # ي
}

_LAM_ALEF: dict[int, tuple[int, int]] = {
    0x0622: (0xFEF5, 0xFEF6),  # لآ
    0x0623: (0xFEF7, 0xFEF8),  # لأ
    0x0625: (0xFEF9, 0xFEFA),  # لإ
    0x0627: (0xFEFB, 0xFEFC),  # لا
}

_TASHKEEL = set(range(0x064B, 0x0660)) | {0x0670}
_HAS_ARABIC_RE = re.compile(r"[\u0600-\u06FF]")
_HAS_ARABIC_ANY_RE = re.compile(r"[\u0600-\u06FF\uFE70-\uFEFC]")
_HAS_TASHKEEL_RE = re.compile(r"[\u064B-\u065F\u0670]")
_LTR_RUN_RE = re.compile(
    r"(\{[^}]+\}|%[0-9]*\$?[sdif]|\\[A-Za-z]+\[[^\]]+\]|\[[^\]]+\]|[A-Za-z0-9][A-Za-z0-9'’._:/-]*(?:\s+[A-Za-z0-9][A-Za-z0-9'’._:/-]*)*)"
)
_DEFAULT_TAG_RE = re.compile(r"(<[^>]+>|\n)")

_MIRROR_PAIRS = {"(": ")", ")": "(", "[": "]", "]": "[", "«": "»", "»": "«"}


def contains_arabic(text: str) -> bool:
    return bool(text and _HAS_ARABIC_ANY_RE.search(text))


def contains_tashkeel(text: str) -> bool:
    return bool(text and _HAS_TASHKEEL_RE.search(text))


def strip_tashkeel(text: str) -> str:
    return "".join(ch for ch in text if ord(ch) not in _TASHKEEL)


def _joins_prev(cp: int) -> bool:
    forms = _ARABIC_FORMS.get(cp)
    return forms is not None and forms[1] is not None


def _joins_next(cp: int) -> bool:
    forms = _ARABIC_FORMS.get(cp)
    return forms is not None and forms[2] is not None


def shape_arabic(text: str) -> str:
    """Convert logical Arabic characters into contextual Presentation Forms-B."""
    clean = strip_tashkeel(text)
    tokens: list[tuple[int, int | None]] = []
    i = 0
    n = len(clean)
    while i < n:
        cp = ord(clean[i])
        if cp == 0x0644 and i + 1 < n and ord(clean[i + 1]) in _LAM_ALEF:
            tokens.append((cp, ord(clean[i + 1])))
            i += 2
        else:
            tokens.append((cp, None))
            i += 1

    out: list[str] = []
    m = len(tokens)
    for idx, (cp, alef_cp) in enumerate(tokens):
        prev_connects = idx > 0 and tokens[idx - 1][1] is None and _joins_next(tokens[idx - 1][0])
        if alef_cp is not None:
            iso_lig, fin_lig = _LAM_ALEF[alef_cp]
            out.append(chr(fin_lig if prev_connects else iso_lig))
            continue

        forms = _ARABIC_FORMS.get(cp)
        if forms is None:
            out.append(chr(cp))
            continue

        next_connects = idx + 1 < m and _joins_prev(tokens[idx + 1][0])
        iso, fin, ini, med = forms
        if prev_connects and next_connects and med is not None:
            out.append(chr(med))
        elif prev_connects and fin is not None:
            out.append(chr(fin))
        elif next_connects and ini is not None:
            out.append(chr(ini))
        else:
            out.append(chr(iso))
    return "".join(out)


def reverse_shaped_line(line: str) -> str:
    """Shape and visually reverse a single logical Arabic line while preserving LTR runs."""
    if not _HAS_ARABIC_RE.search(line):
        return line
    shaped = shape_arabic(line)
    visual_units: list[str] = []
    pos = 0
    for match in _LTR_RUN_RE.finditer(shaped):
        start, end = match.span()
        for ch in shaped[pos:start]:
            visual_units.append(_MIRROR_PAIRS.get(ch, ch))
        visual_units.append(match.group(0))
        pos = end
    for ch in shaped[pos:]:
        visual_units.append(_MIRROR_PAIRS.get(ch, ch))
    visual_units.reverse()
    return "".join(visual_units)


def wrap_logical_lines(segment: str, max_chars: int) -> list[str]:
    """Wrap logical text by word boundary up to max_chars per line."""
    if max_chars <= 0:
        return [segment.strip()] if segment.strip() else [""]
    words = segment.strip().split(" ")
    lines: list[str] = []
    cur: list[str] = []
    cur_len = 0
    for word in words:
        if not word:
            continue
        add_len = len(word) if not cur else len(word) + 1
        if cur and cur_len + add_len > max_chars:
            lines.append(" ".join(cur))
            cur = [word]
            cur_len = len(word)
        else:
            cur.append(word)
            cur_len += add_len
    if cur:
        lines.append(" ".join(cur))
    return lines if lines else [""]


def process_arabic_text(
    text: str,
    max_chars: int = 38,
    align_right: bool = False,
    line_break: str = "<br>",
    enable_shaping: bool = True,
    tag_pattern: re.Pattern[str] = _DEFAULT_TAG_RE,
) -> str:
    """Wrap, optionally shape, and visually reverse Arabic text while preserving engine tags."""
    if not text or not _HAS_ARABIC_RE.search(text):
        return text
    if not enable_shaping:
        if align_right and _HAS_ARABIC_ANY_RE.search(text):
            return f"<align=right>{text}</align>"
        return text

    parts = tag_pattern.split(text)
    out_parts: list[str] = []
    for part in parts:
        if not part:
            continue
        if tag_pattern.fullmatch(part):
            out_parts.append(part)
            continue
        wrapped = wrap_logical_lines(part, max_chars=max_chars)
        rtl_lines = [reverse_shaped_line(line) for line in wrapped]
        out_parts.append(line_break.join(rtl_lines))

    result = "".join(out_parts)
    if align_right and _HAS_ARABIC_ANY_RE.search(result):
        return f"<align=right>{result}</align>"
    return result

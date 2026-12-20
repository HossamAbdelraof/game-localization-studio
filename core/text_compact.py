"""Compact plain-text LLM protocol: wrapper stripping, HTML masking, hallucination guard, dynamic glossary."""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from typing import Any

# Strict HTML/XML/TMP tag matcher: NO whitespace immediately after '<' or '</'.
# This guarantees player strings like '< Press a key >' are NOT treated as tags!
_HTML_TAG_RE = re.compile(r"</?[A-Za-z][A-Za-z0-9_=#.\"'%,:-]*(?:\s+[^<>]*)?/?>")
_VAR_RE = re.compile(
    r"(\{\{[A-Za-z0-9_.:-]+\}\}|\{[A-Za-z0-9_.:-]*\}|%(?:[0-9]+\$)?[-+#0 ]*[0-9]*(?:\.[0-9]+)?(?:ll|l|h)?[sdifuxXo]|%%|\\[A-Za-z]+\[[^\]]*\]|\[[A-Za-z_][A-Za-z0-9_.]*(?:![A-Za-z]+)?\])"
)
_LEAD_TAG_RE = re.compile(r"^(?:</?[A-Za-z][A-Za-z0-9_=#.\"'%,:-]*(?:\s+[^<>]*)?/?>)+")
_TRAIL_TAG_RE = re.compile(r"(?:</?[A-Za-z][A-Za-z0-9_=#.\"'%,:-]*(?:\s+[^<>]*)?/?>)+$")

_THINK_RE = re.compile(
    r"(?:<think>[\s\S]*?</think>|<thought>[\s\S]*?</thought>|<\|thought\|>[\s\S]*?<\|end_of_thought\|>)",
    re.IGNORECASE,
)
_UNCLOSED_THINK_RE = re.compile(r"(?:<think>|<thought>|<\|thought\|>)[\s\S]*$", re.IGNORECASE)
_FENCE_RE = re.compile(r"```(?:[A-Za-z0-9_-]+)?\s*([\s\S]*?)```")
_DIGIT_TRANS = str.maketrans("٠١٢٣٤٥٦٧٨٩۰۱۲۳۴۵۶۷۸۹", "01234567890123456789")
_NUMBERED_LINE_RE = re.compile(r"^\s*(?:\*\*|\[)?([0-9٠-٩۰-۹]+)(?:\*\*|\])?\s*[\|\t]\s*(.*)$")
_ALT_NUMBERED_LINE_RE = re.compile(r"^\s*(?:\*\*|\[)?([0-9٠-٩۰-۹]+)(?:\*\*|\])?\s*(?::|\.(?!\d)|\)|-)\s+(.*)$")
_LITERAL_N_PREFIX_RE = re.compile(r"^\s*[Nn]\s*\|\s*(.*)$")
_BULLET_PREFIX_RE = re.compile(r"^\s*[-*•]\s+(.*)$")


def _normalize_digits(s: str) -> str:
    return s.translate(_DIGIT_TRANS)


def _strip_think_blocks(raw_text: str) -> str:
    cleaned = _THINK_RE.sub("", raw_text or "")
    # Only strip an unclosed trailing think tag if there is non-whitespace content before it
    m = _UNCLOSED_THINK_RE.search(cleaned)
    if m and cleaned[: m.start()].strip():
        cleaned = cleaned[: m.start()]
    return cleaned.strip()

_HAS_ARABIC_RE = re.compile(r"[\u0600-\u06FF]")
_FOREIGN_SCRIPT_RE = re.compile(r"[\u3040-\u30FF\u4E00-\u9FFF\uAC00-\uD7AF\u0400-\u04FF]")
_TASHKEEL_RE = re.compile(r"[\u064C-\u0652\u0670]")
_LINE_BLEED_RE = re.compile(r"(?:^|\n|\\n)\s*\d+\s*\|")
_BLOCK_MARKER_BLEED_RE = re.compile(r"<<<\s*\d+\s*>>>")
_NATURAL_SPLIT_RE = re.compile(r"(\d+)")
_CHATTER_RE = re.compile(
    r"(?:^sure[,!]?\s+here|^here\s+(?:is|are)\s+the\s+translation|as an ai\b|i cannot translate|بالتأكيد|إليك الترجمة|تفضل الترجمة)",
    re.IGNORECASE,
)


def natural_sort_key(text: str) -> list[Any]:
    """Sort keys like Line_1, Line_2, ..., Line_10 in natural human/scene order."""
    return [int(tok) if tok.isdigit() else tok.lower() for tok in _NATURAL_SPLIT_RE.split(text or "")]


def strip_tashkeel(text: str) -> str:
    """Remove Arabic diacritical marks (tashkeel) to keep game fonts crisp and clean."""
    return _TASHKEEL_RE.sub("", text or "")


def _is_strict_var(token: str, src_text: str) -> bool:
    """Return True if token is a real code placeholder rather than a CC speaker label like [May] or [squirrel]."""
    if not (token.startswith("[") and token.endswith("]")):
        return True
    inner = token[1:-1]
    # Code variables usually contain underscores, digits, dots, or short ALL-CAPS codes (e.g. [HP], [VAR_1])
    if "_" in inner or "." in inner or any(ch.isdigit() for ch in inner):
        return True
    is_cc_context = "CC:" in src_text or "NO_CC:" in src_text or src_text.lstrip().startswith("- [")
    if is_cc_context and inner.isalpha() and not (inner.isupper() and len(inner) <= 4):
        return False
    return True


@dataclass
class PreparedText:
    """Metadata needed to losslessly restore tags, whitespace, and newlines after LLM translation."""

    original: str
    lead_ws: str
    trail_ws: str
    lead_tags: str
    trail_tags: str
    clean_text: str
    masks: list[str] = field(default_factory=list)
    newline_style: str = "\n"


def is_translatable(text: str) -> bool:
    """Return False for empty strings, pure numbers, punctuation, tags-only, or single-letter codes."""
    if not text or not text.strip():
        return False
    stripped = _HTML_TAG_RE.sub("", text)
    stripped = _VAR_RE.sub("", stripped)
    return bool(re.search(r"[A-Za-z]{2,}", stripped))


def prepare_for_llm(raw: str) -> PreparedText:
    """Strip wrapper tags, mask inner HTML tags into §0§ tokens, keep variables intact, and escape newlines."""
    newline_style = "\r\n" if "\r\n" in raw else "\n"
    m_lead_ws = re.match(r"^\s*", raw)
    lead_ws = m_lead_ws.group(0) if m_lead_ws else ""
    rest = raw[len(lead_ws) :]
    m_trail_ws = re.search(r"\s*$", rest)
    trail_ws = m_trail_ws.group(0) if m_trail_ws else ""
    core = rest[: len(rest) - len(trail_ws)] if trail_ws else rest

    # Peel pure leading/trailing wrapper tags (e.g. <page=M> or <hpage> at start)
    m_lt = _LEAD_TAG_RE.match(core)
    lead_tags = m_lt.group(0) if m_lt else ""
    core = core[len(lead_tags) :]

    m_tt = _TRAIL_TAG_RE.search(core)
    trail_tags = m_tt.group(0) if m_tt else ""
    if trail_tags:
        core = core[: -len(trail_tags)]

    # Mask remaining inner HTML/RichText tags (keep variables like {Chapter}, %s untouched!)
    masks: list[str] = []

    def _mask(match: re.Match[str]) -> str:
        idx = len(masks)
        masks.append(match.group(0))
        return f"§{idx}§"

    masked = _HTML_TAG_RE.sub(_mask, core)
    # Normalize internal newlines to literal \n for single-line numbered transport
    clean = masked.replace("\r\n", "\\n").replace("\n", "\\n")
    return PreparedText(
        original=raw,
        lead_ws=lead_ws,
        trail_ws=trail_ws,
        lead_tags=lead_tags,
        trail_tags=trail_tags,
        clean_text=clean,
        masks=masks,
        newline_style=newline_style,
    )


def restore_from_llm(translated: str, prep: PreparedText, strip_diacritics: bool = False) -> str:
    """Restore masked HTML tags, escaped newlines, wrapper tags, and original leading/trailing whitespace."""
    out = translated.strip()
    if strip_diacritics:
        out = strip_tashkeel(out)
    out = out.replace("\\n", prep.newline_style)
    for idx, tag in enumerate(prep.masks):
        out = out.replace(f"§{idx}§", tag)
    return f"{prep.lead_ws}{prep.lead_tags}{out}{prep.trail_tags}{prep.trail_ws}"


def filter_glossary_for_batch(glossary: str, texts: list[str]) -> str:
    """Return only glossary entries whose source term appears in the current batch."""
    if not glossary or not glossary.strip():
        return ""
    haystack = "\n".join(texts).lower()
    matched: list[str] = []
    for raw_line in glossary.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        sep = "=" if "=" in line else (":" if ":" in line else None)
        if not sep:
            continue
        src_term = line.split(sep, 1)[0].strip()
        if src_term and src_term.lower() in haystack:
            matched.append(line)
    return "\n".join(matched)


def format_numbered_batch(lines: list[str]) -> str:
    """Encode a list of prepared single-line strings as '1|text\\n2|text...'."""
    return "\n".join(f"{idx}|{text}" for idx, text in enumerate(lines, start=1))


def parse_numbered_response(raw_text: str, expected_count: int = 0) -> dict[int, str]:
    """Parse '1|translated' plain-text output (with think strip, flexible formats, and JSON fallback)."""
    cleaned = _strip_think_blocks(raw_text)
    fence = _FENCE_RE.search(cleaned)
    if fence:
        cleaned = fence.group(1).strip()

    out: dict[int, str] = {}
    for line in cleaned.splitlines():
        m = _NUMBERED_LINE_RE.match(line)
        if m:
            out[int(_normalize_digits(m.group(1)))] = m.group(2)

    if not out:
        for line in cleaned.splitlines():
            m = _ALT_NUMBERED_LINE_RE.match(line)
            if m:
                out[int(_normalize_digits(m.group(1)))] = m.group(2)

    # Exact-line-count positional fallback (handles literal 'N|' or unnumbered/bulleted output)
    if not out and expected_count > 0:
        non_empty = [ln for ln in cleaned.splitlines() if ln.strip()]
        if len(non_empty) == expected_count:
            for idx, ln in enumerate(non_empty, start=1):
                m_n = _LITERAL_N_PREFIX_RE.match(ln)
                if m_n:
                    out[idx] = m_n.group(1)
                    continue
                m_b = _BULLET_PREFIX_RE.match(ln)
                if m_b:
                    out[idx] = m_b.group(1)
                    continue
                out[idx] = ln.strip()

    # Fallback if a stubborn model replied with JSON object despite plain-text instructions
    if not out and "{" in cleaned and "}" in cleaned:
        try:
            start = cleaned.find("{")
            end = cleaned.rfind("}")
            obj = json.loads(cleaned[start : end + 1])
            if isinstance(obj, dict):
                for k, v in obj.items():
                    nk = _normalize_digits(str(k))
                    if nk.isdigit() and v is not None:
                        out[int(nk)] = str(v)
        except ValueError:
            pass
    return out


def _clean_single_line_response(raw_text: str, expect_multiline: bool = False) -> str:
    cleaned = _strip_think_blocks(raw_text)
    fence = _FENCE_RE.search(cleaned)
    if fence:
        cleaned = fence.group(1).strip()
    non_empty = [ln.strip() for ln in cleaned.splitlines() if ln.strip()]
    if not non_empty:
        return ""
    first = non_empty[0]
    m = _NUMBERED_LINE_RE.match(first)
    if m:
        first = m.group(2).strip()
    else:
        m_n = _LITERAL_N_PREFIX_RE.match(first)
        if m_n:
            first = m_n.group(1).strip()
    if expect_multiline and len(non_empty) > 1:
        rest = non_empty[1:]
        return "\\n".join([first, *rest]).strip('"')
    return first.strip('"')


def check_translation_quality(src_clean: str, tr_clean: str, expected_masks: list[str]) -> tuple[bool, str]:
    """Hallucination guard: reject missing tokens/vars, foreign scripts, chatter, blow-ups, or untranslated text."""
    tr = (tr_clean or "").strip()
    if not tr:
        return False, "EMPTY"

    # 1. Verify all §N§ HTML mask tokens survived intact
    for idx in range(len(expected_masks)):
        tok = f"§{idx}§"
        if src_clean.count(tok) != tr.count(tok):
            return False, f"MISSING_MASK_{tok}"

    # 2. Verify all variable placeholders ({Chapter}, %s, [var], etc.) survived intact
    src_vars = sorted(v for v in _VAR_RE.findall(src_clean) if _is_strict_var(v, src_clean))
    tr_vars = sorted(v for v in _VAR_RE.findall(tr) if _is_strict_var(v, src_clean))
    if src_vars != tr_vars:
        return False, "VAR_MISMATCH"

    # 2b. Reject leaked batch numbering (e.g. '39|' or '<<<2>>>') inside a translation
    if _LINE_BLEED_RE.search(tr) and not _LINE_BLEED_RE.search(src_clean):
        return False, "LINE_BLEED"
    if _BLOCK_MARKER_BLEED_RE.search(tr):
        return False, "MARKER_BLEED"

    # 2c. Preserve standalone or paired CC: / NO_CC: subtitle prefixes whenever present in source
    if re.search(r"(?:^|\n|\\n)\s*CC\s*:", src_clean) and not re.search(r"(?:^|\n|\\n)\s*CC\s*:", tr):
        return False, "MISSING_CC_STRUCTURE"
    if re.search(r"(?:^|\n|\\n)\s*NO_CC\s*:", src_clean) and not re.search(r"(?:^|\n|\\n)\s*NO_CC\s*:", tr):
        return False, "MISSING_CC_STRUCTURE"

    # 3. Reject foreign script hallucinations (CJK / Hangul / Cyrillic)
    if _FOREIGN_SCRIPT_RE.search(tr) and not _FOREIGN_SCRIPT_RE.search(src_clean):
        return False, "FOREIGN_SCRIPT"

    # 4. Reject obvious LLM chatter / refusals
    if _CHATTER_RE.search(tr):
        return False, "LLM_CHATTER"

    # 5. Reject extreme length blow-ups or severe truncation
    src_no_tokens = _VAR_RE.sub("", re.sub(r"§\d+§", "", src_clean)).strip()
    tr_no_tokens = _VAR_RE.sub("", re.sub(r"§\d+§", "", tr)).strip()
    src_len = len(src_no_tokens)
    tr_len = len(tr_no_tokens)
    if src_len > 0 and tr_len > max(src_len * 3.5, src_len + 80):
        return False, "LENGTH_BLOWUP"
    if src_len >= 35 and tr_len < src_len * 0.22:
        return False, "TRUNCATED"

    # 6. If source has multiple English words, reject if translation has zero Arabic characters
    en_words = re.findall(r"[A-Za-z]{2,}", src_no_tokens)
    if len(en_words) >= 2 and not _HAS_ARABIC_RE.search(tr_no_tokens):
        return False, "UNTRANSLATED"

    return True, "OK"

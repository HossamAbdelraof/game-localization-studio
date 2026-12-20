"""Tag extraction and automated localization QA validator."""

from __future__ import annotations

import re
from collections import Counter
from typing import Any

from .arabic_shaper import contains_tashkeel
from .models import ValidationIssue

# Order matters: match specific game placeholders and rich-text tags.
_TAG_RE = re.compile(
    r"(<[^>]+>|\{[A-Za-z0-9_.:-]+\}|%[0-9]*\$?[sdif]|\\[A-Za-z]+\[[^\]]*\]|\\n|\[[A-Za-z_][A-Za-z0-9_.]*\]|\n)"
)

_PRESHAPED_RE = re.compile(r"[\uFE70-\uFEFC]")


def extract_tags(text: str) -> list[str]:
    """Return formatting tokens/placeholders found in text."""
    if not text:
        return []
    return _TAG_RE.findall(text)


def _comparable_tags(text: str) -> Counter[str]:
    # Ignore pure line breaks (<br> / \n) when validating strict tag parity?
    # Keep <page>, <color>, placeholders, and RPG Maker / Ren'Py variables strictly matched.
    tags = extract_tags(text)
    filtered = [t for t in tags if t not in ("\n", "\\n", "<br>", "<br/>", "<br />")]
    return Counter(filtered)


def validate_sheets(
    sheets: dict[str, list[dict[str, Any]]],
    check_tashkeel: bool = True,
    max_chars_warn: int = 0,
) -> dict[str, Any]:
    """Validate all sheets and return errors, warnings, and summary statistics."""
    errors: list[dict[str, Any]] = []
    warnings: list[dict[str, Any]] = []
    total = 0
    translated = 0

    for sheet_name, entries in sheets.items():
        for entry in entries:
            total += 1
            key = str(entry.get("key", ""))
            src = str(entry.get("source", "") or "")
            tr = str(entry.get("translation", "") or "")

            if not tr.strip():
                continue
            translated += 1

            # 1. Check strict tag/placeholder parity
            src_tags = _comparable_tags(src)
            tr_tags = _comparable_tags(tr)
            missing = src_tags - tr_tags
            extra = tr_tags - src_tags
            if missing:
                miss_list = ", ".join(f"{t}×{c}" if c > 1 else t for t, c in missing.items())
                errors.append(
                    ValidationIssue(
                        sheet=sheet_name,
                        key=key,
                        severity="error",
                        code="MISSING_TAG",
                        message_ar=f"وسوم أو متغيرات مفقودة في الترجمة: {miss_list}",
                    ).to_dict()
                )
            if extra:
                ext_list = ", ".join(f"{t}×{c}" if c > 1 else t for t, c in extra.items())
                warnings.append(
                    ValidationIssue(
                        sheet=sheet_name,
                        key=key,
                        severity="warning",
                        code="EXTRA_TAG",
                        message_ar=f"وسوم أو متغيرات إضافية غير موجودة في الأصل: {ext_list}",
                    ).to_dict()
                )

            # 2. Check for stray Tashkeel marks
            if check_tashkeel and contains_tashkeel(tr):
                warnings.append(
                    ValidationIssue(
                        sheet=sheet_name,
                        key=key,
                        severity="warning",
                        code="HAS_TASHKEEL",
                        message_ar="تحتوي الترجمة على تشكيل قد يكسر ربط الحروف في بعض الخطوط.",
                    ).to_dict()
                )

            # 3. Check for already-shaped Presentation Forms-B glyphs
            if _PRESHAPED_RE.search(tr):
                warnings.append(
                    ValidationIssue(
                        sheet=sheet_name,
                        key=key,
                        severity="warning",
                        code="PRESHAPED_GLYPHS",
                        message_ar="النص يبدو مشكّلاً مسبقاً؛ يُفضّل حفظ الترجمة كنص عربي منطقي خام.",
                    ).to_dict()
                )

            # 4. Check excessive length expansion
            src_len = len(src.strip())
            tr_len = len(tr.strip())
            if src_len >= 12 and tr_len > src_len * 2.2:
                warnings.append(
                    ValidationIssue(
                        sheet=sheet_name,
                        key=key,
                        severity="warning",
                        code="LENGTH_EXPANSION",
                        message_ar=f"طول الترجمة ({tr_len}) أطول بكثير من الأصل ({src_len}).",
                    ).to_dict()
                )

            # 5. Optional max line length warning
            if max_chars_warn > 0:
                longest = max((len(line) for line in tr.replace("<br>", "\n").splitlines()), default=0)
                if longest > max_chars_warn:
                    warnings.append(
                        ValidationIssue(
                            sheet=sheet_name,
                            key=key,
                            severity="warning",
                            code="LINE_TOO_LONG",
                            message_ar=f"يوجد سطر بطول {longest} حرفاً يتجاوز الحد المقترح ({max_chars_warn}).",
                        ).to_dict()
                    )

    return {
        "errors": errors,
        "warnings": warnings,
        "stats": {
            "total": total,
            "translated": translated,
            "untranslated": total - translated,
            "progress_pct": round((translated / total * 100.0), 1) if total else 0.0,
            "error_count": len(errors),
            "warning_count": len(warnings),
        },
    }

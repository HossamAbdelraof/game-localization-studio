"""Data models for Game Localization Studio."""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
from typing import Any


@dataclass
class EngineInfo:
    id: str
    name_en: str
    name_ar: str
    ease_score: float
    ease_label_ar: str
    ease_tier: str
    supports_new_language: str  # yes | partial | no
    new_language_note_ar: str
    native_arabic_rtl: str  # yes | partial | no
    default_shaping_required: bool
    formats: list[str]
    summary_ar: str
    details_ar: str
    tips_ar: list[str] = field(default_factory=list)

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass
class LanguageSlot:
    code: str
    label: str
    entry_count: int = 0
    file_count: int = 0
    has_isolated_font: bool = False
    font_info: str = ""
    recommended: bool = False
    files: list[str] = field(default_factory=list)

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass
class CandidateFile:
    path: str
    kind: str  # text | font | archive | metadata
    format: str
    size_bytes: int = 0

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass
class ScanResult:
    game_name: str
    game_path: str
    store: str
    version: str
    engine_id: str
    engine_detail: str
    profile_id: str | None = None
    profile_name: str | None = None
    can_add_new_language: bool = False
    new_language_note_ar: str = ""
    languages: list[LanguageSlot] = field(default_factory=list)
    candidates: list[CandidateFile] = field(default_factory=list)
    notes_ar: list[str] = field(default_factory=list)

    def to_dict(self) -> dict[str, Any]:
        return {
            "game_name": self.game_name,
            "game_path": self.game_path,
            "store": self.store,
            "version": self.version,
            "engine_id": self.engine_id,
            "engine_detail": self.engine_detail,
            "profile_id": self.profile_id,
            "profile_name": self.profile_name,
            "can_add_new_language": self.can_add_new_language,
            "new_language_note_ar": self.new_language_note_ar,
            "languages": [l.to_dict() for l in self.languages],
            "candidates": [c.to_dict() for c in self.candidates],
            "notes_ar": list(self.notes_ar),
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> ScanResult:
        return cls(
            game_name=data.get("game_name", ""),
            game_path=data.get("game_path", ""),
            store=data.get("store", "Manual"),
            version=data.get("version", ""),
            engine_id=data.get("engine_id", "custom"),
            engine_detail=data.get("engine_detail", ""),
            profile_id=data.get("profile_id"),
            profile_name=data.get("profile_name"),
            can_add_new_language=bool(data.get("can_add_new_language", False)),
            new_language_note_ar=data.get("new_language_note_ar", ""),
            languages=[LanguageSlot(**l) for l in data.get("languages", [])],
            candidates=[CandidateFile(**c) for c in data.get("candidates", [])],
            notes_ar=list(data.get("notes_ar", [])),
        )


@dataclass
class SheetEntry:
    key: str
    source: str
    translation: str = ""
    tags: list[str] = field(default_factory=list)
    context: str = ""

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass
class ValidationIssue:
    sheet: str
    key: str
    severity: str  # error | warning
    code: str
    message_ar: str

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

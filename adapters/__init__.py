"""Ordered chain of game engine adapters."""

from __future__ import annotations

from core.models import ScanResult

from .base import BaseEngineAdapter
from .godot_adapter import GodotAdapter
from .loose_text_adapter import LooseTextAdapter
from .renpy_adapter import RenPyAdapter
from .rpgmaker_adapter import RPGMakerAdapter
from .unity_adapter import UnityAdapter
from .unreal_adapter import UnrealAdapter

ADAPTERS: list[BaseEngineAdapter] = [
    UnityAdapter(),
    UnrealAdapter(),
    GodotAdapter(),
    RPGMakerAdapter(),
    RenPyAdapter(),
    LooseTextAdapter(),
]

_BY_ID: dict[str, BaseEngineAdapter] = {a.engine_id: a for a in ADAPTERS}


def get_adapter(engine_id: str) -> BaseEngineAdapter | None:
    return _BY_ID.get(engine_id)


def detect_engine(game_dir: str) -> tuple[BaseEngineAdapter | None, str]:
    for adapter in ADAPTERS:
        matched, detail = adapter.detect(game_dir)
        if matched:
            return adapter, detail
    return None, "Custom / Proprietary Engine"


def scan_directory(game_dir: str, name: str = "", store: str = "Manual", version: str = "") -> ScanResult:
    adapter, detail = detect_engine(game_dir)
    if adapter is not None:
        return adapter.scan(game_dir, name=name, store=store, version=version)
    return ScanResult(
        game_name=name,
        game_path=game_dir,
        store=store,
        version=version,
        engine_id="custom",
        engine_detail=detail,
        can_add_new_language=False,
        new_language_note_ar="لم يتم التعرف على محرك قياسي أو ملفات نصية مكشوفة.",
        languages=[],
        candidates=[],
        notes_ar=[
            "لم يطابق المجلد أي محرك قياسي مدعوم أو ملفات نصية صريحة.",
            "قد تكون النصوص مضغوطة داخل أرشيفات مغلقة أو بصيغة خاصة تحتاج Profile منفصل.",
        ],
    )

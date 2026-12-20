"""Base contract for game engine adapters."""

from __future__ import annotations

from abc import ABC, abstractmethod
from typing import Any

from core.models import ScanResult


class BaseEngineAdapter(ABC):
    engine_id: str = "custom"

    @abstractmethod
    def detect(self, game_dir: str) -> tuple[bool, str]:
        """Return (matched, engine_detail_string)."""

    @abstractmethod
    def scan(self, game_dir: str, name: str, store: str, version: str) -> ScanResult:
        """Scan game directory and return discovered languages and candidate files."""

    @abstractmethod
    def extract(
        self, game_dir: str, source_lang: str, scan_result: ScanResult
    ) -> dict[str, list[dict[str, Any]]]:
        """Extract logical text sheets for source_lang."""

    @abstractmethod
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
        """Return relative paths that patching will modify or create (for backups)."""

    @abstractmethod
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
        """Apply translations to target language files."""

"""Game-specific profiles for engines with custom serialization or encryption."""

from __future__ import annotations

from .silksong import SilksongProfile

PROFILES = [SilksongProfile()]


def find_unity_profile(game_dir: str):
    for profile in PROFILES:
        if profile.matches(game_dir):
            return profile
    return None

from typing import Dict, List, Optional
from dataclasses import dataclass

@dataclass
class TranslationEntry:
    key: str
    source: str
    context: str
    translation: Optional[str] = None
    sheet: str = ""
    validation_status: str = "untranslated"
    attempt_count: int = 0

@dataclass
class CharacterProfile:
    id: str
    source_name: str
    localized_name: str
    group_id: str
    accent_id: str
    register: str
    personality: str
    preferred_terms: List[str]
    terms_to_avoid: List[str]
    examples: List[str]
    accent_origin: str # e.g., 'Project', 'Group: Hunters', 'Character override'

@dataclass
class Manifest:
    schema_version: int = 1
    game_id: str
    game_build: Optional[str] = None
    locale: str
    project_dialect: Optional[str] = None
    release_identifier: str
    archive_sha256: str
    file_paths: List[Dict[str, str]] # relative path, sha256, byte_size

# Example usage:
# entry = TranslationEntry(key="PLAYER_NAME", source="Player", context="Main character dialogue", sheet="dialogue")
# profile = CharacterProfile(id="C001", source_name="Hunter", localized_name="صياد", group_id="Hunters", accent_id="natural_ar", register="formal", personality="stoic", preferred_terms=["scope"], terms_to_avoid=["cliché"], examples=["..."], accent_origin="Group: Hunters")
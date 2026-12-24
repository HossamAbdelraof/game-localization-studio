from typing import Dict, List
from .models import TranslationEntry

def validate_entry(entry: TranslationEntry) -> Dict[str, str]:
    """
    Performs core validation checks on a single translation entry.
    Returns a dictionary of validation findings (empty if valid).
    """
    findings = {}
    
    if not entry.translation or not entry.translation.strip():
        findings["translation_missing"] = "Target translation cannot be empty."
    
    # Check for key preservation (basic check)
    if not entry.key:
        findings["key_missing"] = "Translation entry must have a source key."
        
    # Placeholder check (simple regex/string check)
    if any(placeholder in entry.source for placeholder in ["{player_name}", "{item_id}"]):
        if not any(placeholder in entry.translation for placeholder in ["{player_name}", "{item_id}"]):
            findings["placeholder_missing"] = "Source placeholders must be preserved in the target translation."

    # Add more checks here (e.g., max character limits, formatting preservation)
    
    return findings

def validate_sheets(sheets: Dict[str, List[TranslationEntry]], check_tashkeel: bool = True, max_chars_warn: int = 0) -> Dict[str, Dict]:
    """
    Validates all entries across all sheets.
    Returns a summary dictionary {sheet_name: {count: N, errors: M}}.
    """
    summary = {}
    for sheet_name, entries in sheets.items():
        errors = 0
        for entry in entries:
            findings = validate_entry(entry)
            if findings:
                errors += 1
        summary[sheet_name] = {"count": len(entries), "errors": errors}
    return summary
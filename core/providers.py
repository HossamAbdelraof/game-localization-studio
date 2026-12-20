"""Model provider templates, local storage (with masked keys), and OpenAI-compatible model discovery."""

from __future__ import annotations

import json
import os
import re
import threading
import urllib.error
import urllib.request
import uuid
from typing import Any

PROVIDER_TEMPLATES: list[dict[str, Any]] = [
    {
        "id": "lmstudio",
        "name_ar": "LM Studio (محلي)",
        "kind": "local",
        "base_url": "http://localhost:1234/v1",
        "requires_api_key": False,
        "supports_discovery": True,
        "recommended_models": [],
        "note_ar": "يعمل مجاناً على جهازك — شغّل Local Server داخل LM Studio ثم اضغط «اكتشاف النماذج».",
    },
    {
        "id": "ollama",
        "name_ar": "Ollama (محلي)",
        "kind": "local",
        "base_url": "http://localhost:11434/v1",
        "requires_api_key": False,
        "supports_discovery": True,
        "recommended_models": ["qwen2.5:7b", "gemma3:4b"],
        "note_ar": "يعمل محلياً عبر واجهة Ollama المتوافقة مع OpenAI.",
    },
    {
        "id": "openrouter",
        "name_ar": "OpenRouter (سحابي — مئات النماذج)",
        "kind": "cloud",
        "base_url": "https://openrouter.ai/api/v1",
        "requires_api_key": True,
        "supports_discovery": True,
        "recommended_models": [
            "google/gemini-2.5-flash",
            "deepseek/deepseek-chat-v3-0324",
            "qwen/qwen3-235b-a22b",
            "anthropic/claude-sonnet-4",
            "openai/gpt-4o-mini",
        ],
        "note_ar": "يضم مئات النماذج؛ استخدم النماذج المقترحة أو مربع البحث بعد الاكتشاف.",
    },
    {
        "id": "gemini",
        "name_ar": "Google Gemini",
        "kind": "cloud",
        "base_url": "https://generativelanguage.googleapis.com/v1beta/openai",
        "requires_api_key": True,
        "supports_discovery": True,
        "recommended_models": ["gemini-2.5-flash", "gemini-2.5-pro", "gemini-2.0-flash"],
        "note_ar": "واجهة Gemini الرسمية المتوافقة مع OpenAI — سريعة وممتازة في العربية.",
    },
    {
        "id": "openai",
        "name_ar": "OpenAI (GPT)",
        "kind": "cloud",
        "base_url": "https://api.openai.com/v1",
        "requires_api_key": True,
        "supports_discovery": True,
        "recommended_models": ["gpt-4.1-mini", "gpt-4o-mini", "gpt-4.1"],
        "note_ar": "نماذج GPT الرسمية عبر OpenAI API.",
    },
    {
        "id": "xai",
        "name_ar": "xAI (Grok)",
        "kind": "cloud",
        "base_url": "https://api.x.ai/v1",
        "requires_api_key": True,
        "supports_discovery": True,
        "recommended_models": ["grok-3-mini", "grok-3"],
        "note_ar": "نماذج Grok الرسمية عبر xAI API.",
    },
    {
        "id": "custom",
        "name_ar": "مورّد مخصّص (OpenAI-Compatible)",
        "kind": "custom",
        "base_url": "",
        "requires_api_key": False,
        "supports_discovery": True,
        "recommended_models": [],
        "note_ar": "أي خادم محلي أو سحابي يدعم /v1/chat/completions و /v1/models.",
    },
]

_TEMPLATES_BY_ID = {t["id"]: t for t in PROVIDER_TEMPLATES}


def _mask_key(key: str) -> str:
    if not key:
        return ""
    if len(key) <= 8:
        return "••••"
    return f"{key[:4]}••••{key[-4:]}"


class ProviderStore:
    """Thread-safe local JSON store for model provider configurations."""

    def __init__(self, workspaces_dir: str) -> None:
        self.path = os.path.join(os.path.abspath(workspaces_dir), "_providers.json")
        self._lock = threading.Lock()
        os.makedirs(os.path.dirname(self.path), exist_ok=True)
        self._ensure_seed()

    def _read_raw(self) -> list[dict[str, Any]]:
        if not os.path.isfile(self.path):
            return []
        try:
            with open(self.path, "r", encoding="utf-8") as f:
                data = json.load(f)
            return data if isinstance(data, list) else []
        except (OSError, ValueError):
            return []

    def _write_raw(self, items: list[dict[str, Any]]) -> None:
        os.makedirs(os.path.dirname(self.path), exist_ok=True)
        with open(self.path, "w", encoding="utf-8") as f:
            json.dump(items, f, ensure_ascii=False, indent=2)

    def _ensure_seed(self) -> None:
        with self._lock:
            if not self._read_raw():
                self._write_raw(
                    [
                        {
                            "id": "lmstudio-default",
                            "template_id": "lmstudio",
                            "name": "LM Studio (محلي)",
                            "base_url": "http://localhost:1234/v1",
                            "api_key": "",
                            "model": "",
                        }
                    ]
                )

    def _sanitize(self, item: dict[str, Any], masked: bool) -> dict[str, Any]:
        out = dict(item)
        tpl = _TEMPLATES_BY_ID.get(out.get("template_id", "custom"), _TEMPLATES_BY_ID["custom"])
        out["kind"] = tpl["kind"]
        out["requires_api_key"] = tpl["requires_api_key"]
        out["has_api_key"] = bool(item.get("api_key", ""))
        if masked:
            out["api_key_masked"] = _mask_key(str(item.get("api_key", "")))
            out.pop("api_key", None)
        return out

    def list_providers(self, masked: bool = True) -> list[dict[str, Any]]:
        with self._lock:
            return [self._sanitize(i, masked=masked) for i in self._read_raw()]

    def get_provider(self, provider_id: str) -> dict[str, Any] | None:
        with self._lock:
            for item in self._read_raw():
                if item.get("id") == provider_id:
                    return dict(item)
        return None

    def save_provider(self, payload: dict[str, Any]) -> dict[str, Any]:
        template_id = str(payload.get("template_id") or "custom").strip()
        tpl = _TEMPLATES_BY_ID.get(template_id, _TEMPLATES_BY_ID["custom"])
        base_url = str(payload.get("base_url") or tpl["base_url"]).strip().rstrip("/")
        if not base_url:
            raise ValueError("يرجى إدخال رابط الخادم (Base URL).")
        if not re.match(r"^https?://", base_url, re.IGNORECASE):
            raise ValueError("رابط الخادم يجب أن يبدأ بـ http:// أو https://")

        name = str(payload.get("name") or tpl["name_ar"]).strip()
        model = str(payload.get("model") or "").strip()
        incoming_key = payload.get("api_key")
        pid = str(payload.get("id") or "").strip()

        with self._lock:
            items = self._read_raw()
            existing = next((i for i in items if i.get("id") == pid), None) if pid else None
            if existing is not None:
                existing["template_id"] = template_id
                existing["name"] = name
                existing["base_url"] = base_url
                existing["model"] = model
                # Preserve stored API key if caller sent blank
                if incoming_key is not None and str(incoming_key).strip() != "":
                    existing["api_key"] = str(incoming_key).strip()
                saved = existing
            else:
                new_id = pid or f"{template_id}-{uuid.uuid4().hex[:6]}"
                saved = {
                    "id": new_id,
                    "template_id": template_id,
                    "name": name,
                    "base_url": base_url,
                    "api_key": str(incoming_key or "").strip(),
                    "model": model,
                }
                items.append(saved)
            self._write_raw(items)
            return self._sanitize(saved, masked=True)

    def delete_provider(self, provider_id: str) -> bool:
        with self._lock:
            items = self._read_raw()
            filtered = [i for i in items if i.get("id") != provider_id]
            if len(filtered) == len(items):
                return False
            self._write_raw(filtered)
            return True


def discover_models(base_url: str, api_key: str = "", timeout: int = 15) -> list[dict[str, str]]:
    """Query an OpenAI-compatible /models endpoint and return sorted [{id, name}]."""
    clean_base = base_url.strip().rstrip("/")
    if not clean_base:
        raise ValueError("يرجى إدخال رابط الخادم (Base URL) أولاً.")
    url = f"{clean_base}/models"
    headers = {"Accept": "application/json", "User-Agent": "GameLocalizationStudio/0.1"}
    if api_key.strip():
        headers["Authorization"] = f"Bearer {api_key.strip()}"
    if "openrouter.ai" in clean_base.lower():
        headers["HTTP-Referer"] = "http://localhost:8765"
        headers["X-Title"] = "Game Localization Studio"

    req = urllib.request.Request(url, headers=headers, method="GET")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            data = json.loads(raw)
    except urllib.error.HTTPError as exc:
        if exc.code in (401, 403):
            raise RuntimeError("مفتاح API غير صالح أو مرفوض من المورّد (401/403).") from exc
        raise RuntimeError(f"فشل الاتصال بالمورّد (HTTP {exc.code}).") from exc
    except urllib.error.URLError as exc:
        raise RuntimeError(f"تعذر الوصول إلى {clean_base} — تأكد أن الخادم يعمل والرابط صحيح.") from exc
    except TimeoutError as exc:
        raise RuntimeError("انتهت مهلة الاتصال أثناء اكتشاف النماذج.") from exc
    except ValueError as exc:
        raise RuntimeError("الاستجابة من /models ليست بصيغة JSON صالحة.") from exc

    models: list[dict[str, str]] = []
    seen: set[str] = set()
    items = data.get("data") if isinstance(data, dict) else None
    if not isinstance(items, list) and isinstance(data, dict):
        items = data.get("models")
    if isinstance(items, list):
        for entry in items:
            if isinstance(entry, str):
                mid = entry.strip()
                mname = mid
            elif isinstance(entry, dict):
                mid = str(entry.get("id") or entry.get("name") or "").strip()
                mname = str(entry.get("name") or mid).strip()
            else:
                continue
            if mid and mid not in seen:
                seen.add(mid)
                models.append({"id": mid, "name": mname})

    models.sort(key=lambda m: m["id"].lower())
    return models


_DEFAULT_SETTINGS: dict[str, Any] = {
    "default_provider_id": "lmstudio-default",
    "default_batch_size": 30,
    "default_workers": 3,
    "default_chunk_size": 100,
    "default_style_preset": "natural_ar",
    "default_font_id": "studio:Amiri-Regular.ttf",
    "default_glossary": "",
    "default_skip_non_translatable": True,
    "default_disable_thinking": False,
}


class StudioSettingsStore:
    """Thread-safe local JSON store for Studio default preferences."""

    def __init__(self, workspaces_dir: str) -> None:
        self.path = os.path.join(os.path.abspath(workspaces_dir), "_settings.json")
        self._lock = threading.Lock()
        os.makedirs(os.path.dirname(self.path), exist_ok=True)

    def load(self) -> dict[str, Any]:
        with self._lock:
            out = dict(_DEFAULT_SETTINGS)
            if os.path.isfile(self.path):
                try:
                    with open(self.path, "r", encoding="utf-8") as f:
                        data = json.load(f)
                    if isinstance(data, dict):
                        out.update(data)
                except (OSError, ValueError):
                    pass
            return out

    def save(self, payload: dict[str, Any]) -> dict[str, Any]:
        with self._lock:
            cur = dict(_DEFAULT_SETTINGS)
            if os.path.isfile(self.path):
                try:
                    with open(self.path, "r", encoding="utf-8") as f:
                        data = json.load(f)
                    if isinstance(data, dict):
                        cur.update(data)
                except (OSError, ValueError):
                    pass

            if "default_provider_id" in payload:
                cur["default_provider_id"] = str(payload["default_provider_id"] or "").strip()
            if "default_batch_size" in payload:
                cur["default_batch_size"] = max(5, min(120, int(payload["default_batch_size"] or 40)))
            if "default_workers" in payload:
                cur["default_workers"] = max(1, min(16, int(payload["default_workers"] or 3)))
            if "default_chunk_size" in payload:
                cur["default_chunk_size"] = max(10, min(500, int(payload["default_chunk_size"] or 100)))
            if "default_style_preset" in payload:
                cur["default_style_preset"] = str(payload["default_style_preset"] or "natural_ar").strip()
            if "default_font_id" in payload:
                cur["default_font_id"] = str(payload["default_font_id"] or "studio:Amiri-Regular.ttf").strip()
            if "default_glossary" in payload:
                cur["default_glossary"] = str(payload["default_glossary"] or "")
            if "default_skip_non_translatable" in payload:
                cur["default_skip_non_translatable"] = bool(payload["default_skip_non_translatable"])
            if "default_disable_thinking" in payload:
                cur["default_disable_thinking"] = bool(payload["default_disable_thinking"])

            with open(self.path, "w", encoding="utf-8") as f:
                json.dump(cur, f, ensure_ascii=False, indent=2)
            return cur

"""Persistent workspace storage, SHA-256 backups, and 1-click restore script generation."""

from __future__ import annotations

import datetime
import hashlib
import json
import os
import re
import shutil
import threading
from typing import Any

from .models import ScanResult


def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def make_project_id(name: str, game_path: str) -> str:
    slug = re.sub(r"[^a-zA-Z0-9]+", "-", name).strip("-").lower()[:32] or "game"
    digest = hashlib.sha1(os.path.normcase(os.path.abspath(game_path)).encode("utf-8")).hexdigest()[:8]
    return f"{slug}-{digest}"


class ProjectStore:
    def __init__(self, workspaces_dir: str) -> None:
        self.workspaces_dir = os.path.abspath(workspaces_dir)
        self._io_lock = threading.RLock()
        os.makedirs(self.workspaces_dir, exist_ok=True)

    def _pdir(self, project_id: str) -> str:
        if not re.fullmatch(r"[a-zA-Z0-9_-]+", project_id):
            raise ValueError("Invalid project id")
        return os.path.join(self.workspaces_dir, project_id)

    def _project_json(self, project_id: str) -> str:
        return os.path.join(self._pdir(project_id), "project.json")

    def _sheets_json(self, project_id: str) -> str:
        return os.path.join(self._pdir(project_id), "sheets.json")

    def _backup_dir(self, project_id: str) -> str:
        return os.path.join(self._pdir(project_id), "backup")

    def _checksums_json(self, project_id: str) -> str:
        return os.path.join(self._backup_dir(project_id), "checksums.json")

    def list_projects(self) -> list[dict[str, Any]]:
        out: list[dict[str, Any]] = []
        with self._io_lock:
            if not os.path.isdir(self.workspaces_dir):
                return out
            for entry in os.listdir(self.workspaces_dir):
                pj = os.path.join(self.workspaces_dir, entry, "project.json")
                if os.path.isfile(pj):
                    try:
                        with open(pj, "r", encoding="utf-8") as f:
                            data = json.load(f)
                        out.append(data)
                    except (OSError, ValueError):
                        pass
        out.sort(key=lambda p: p.get("updated_at", ""), reverse=True)
        return out

    def load_project(self, project_id: str) -> dict[str, Any]:
        pj = self._project_json(project_id)
        with self._io_lock:
            if not os.path.isfile(pj):
                raise FileNotFoundError(f"Project not found: {project_id}")
            with open(pj, "r", encoding="utf-8") as f:
                return json.load(f)

    def save_project(self, project: dict[str, Any]) -> dict[str, Any]:
        project_id = project["id"]
        pj = self._project_json(project_id)
        with self._io_lock:
            os.makedirs(self._pdir(project_id), exist_ok=True)
            project["updated_at"] = datetime.datetime.now().isoformat(timespec="seconds")
            tmp = f"{pj}.{os.getpid()}.{threading.get_ident()}.tmp"
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump(project, f, ensure_ascii=False, indent=2)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, pj)
        return project

    def create_or_load_project(self, scan_result: ScanResult) -> dict[str, Any]:
        project_id = make_project_id(scan_result.game_name, scan_result.game_path)
        pj = self._project_json(project_id)
        now = datetime.datetime.now().isoformat(timespec="seconds")
        if os.path.isfile(pj):
            project = self.load_project(project_id)
            project["scan"] = scan_result.to_dict()
            return self.save_project(project)

        default_source = scan_result.languages[0].code if scan_result.languages else ""
        recommended = next((l.code for l in scan_result.languages if l.recommended), "")
        for l in scan_result.languages:
            if l.code.lower().startswith("en"):
                default_source = l.code
                break
        if not recommended:
            for l in scan_result.languages:
                if l.code != default_source:
                    recommended = l.code
                    break

        project = {
            "id": project_id,
            "created_at": now,
            "updated_at": now,
            "game_name": scan_result.game_name,
            "game_path": scan_result.game_path,
            "scan": scan_result.to_dict(),
            "source_lang": default_source,
            "target_lang": recommended or default_source,
            "create_new_lang": False,
            "new_lang_code": "arabic" if scan_result.engine_id == "renpy" else "ar",
            "extracted": False,
            "sheet_summary": [],
            "backup": {"files": {}, "created_at": None},
            "last_patch": None,
        }
        return self.save_project(project)

    def load_sheets(self, project_id: str) -> dict[str, list[dict[str, Any]]]:
        sj = self._sheets_json(project_id)
        with self._io_lock:
            if not os.path.isfile(sj):
                return {}
            with open(sj, "r", encoding="utf-8") as f:
                return json.load(f)

    def save_sheets(
        self, project_id: str, sheets: dict[str, list[dict[str, Any]]]
    ) -> list[dict[str, Any]]:
        sj = self._sheets_json(project_id)
        with self._io_lock:
            os.makedirs(self._pdir(project_id), exist_ok=True)
            tmp = f"{sj}.{os.getpid()}.{threading.get_ident()}.tmp"
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump(sheets, f, ensure_ascii=False, indent=2)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, sj)
            summary = []
            for name in sorted(sheets):
                entries = sheets[name]
                tr_count = sum(1 for e in entries if str(e.get("translation", "")).strip())
                summary.append(
                    {
                        "name": name,
                        "count": len(entries),
                        "translated": tr_count,
                        "progress_pct": round((tr_count / len(entries) * 100.0), 1) if entries else 0.0,
                    }
                )
            project = self.load_project(project_id)
            project["sheet_summary"] = summary
            project["extracted"] = bool(sheets)
            self.save_project(project)
        return summary

    def ensure_backup(self, project_id: str, game_dir: str, rel_files: list[str]) -> dict[str, Any]:
        """Copy original files into backup/ once (never overwrite an existing original backup)."""
        bdir = self._backup_dir(project_id)
        os.makedirs(bdir, exist_ok=True)
        cs_path = self._checksums_json(project_id)
        records: dict[str, Any] = {}
        if os.path.isfile(cs_path):
            records = json.load(open(cs_path, "r", encoding="utf-8"))

        created_files: list[str] = []
        for rel in rel_files:
            norm_rel = rel.replace("\\", "/").lstrip("/")
            if norm_rel in records:
                continue
            src = os.path.join(game_dir, *norm_rel.split("/"))
            if not os.path.isfile(src):
                # Track files that didn't exist originally (e.g. newly added language files)
                records[norm_rel] = {"existed": False, "sha256": None, "size": 0}
                created_files.append(norm_rel)
                continue
            dst = os.path.join(bdir, *norm_rel.split("/"))
            os.makedirs(os.path.dirname(dst), exist_ok=True)
            shutil.copy2(src, dst)
            records[norm_rel] = {
                "existed": True,
                "sha256": sha256_file(dst),
                "size": os.path.getsize(dst),
            }
            created_files.append(norm_rel)

        with self._io_lock:
            tmp = f"{cs_path}.{os.getpid()}.{threading.get_ident()}.tmp"
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump(records, f, ensure_ascii=False, indent=2)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, cs_path)

        # Write 1-click restore_original.bat
        bat_lines = [
            "@echo off",
            "chcp 65001 >nul",
            f'set "GAME_DIR={os.path.abspath(game_dir)}"',
            'set "BACKUP_DIR=%~dp0backup"',
            "echo Restoring original game files...",
        ]
        for norm_rel, info in sorted(records.items()):
            win_rel = norm_rel.replace("/", "\\")
            if info.get("existed"):
                bat_lines.append(f'copy /Y "%BACKUP_DIR%\\{win_rel}" "%GAME_DIR%\\{win_rel}" >nul')
            else:
                bat_lines.append(f'if exist "%GAME_DIR%\\{win_rel}" del /F /Q "%GAME_DIR%\\{win_rel}"')
        bat_lines.append("echo Done.")
        bat_lines.append("pause")
        with open(os.path.join(self._pdir(project_id), "restore_original.bat"), "w", encoding="utf-8") as f:
            f.write("\r\n".join(bat_lines) + "\r\n")

        project = self.load_project(project_id)
        project["backup"] = {
            "files": records,
            "created_at": project.get("backup", {}).get("created_at")
            or datetime.datetime.now().isoformat(timespec="seconds"),
        }
        self.save_project(project)
        return {"backup_files": records, "newly_backed_up": created_files}

    def restore_backup(self, project_id: str) -> dict[str, Any]:
        project = self.load_project(project_id)
        game_dir = project["game_path"]
        bdir = self._backup_dir(project_id)
        cs_path = self._checksums_json(project_id)
        if not os.path.isfile(cs_path):
            raise FileNotFoundError("لا توجد نسخة احتياطية محفوظة لهذا المشروع بعد.")

        with open(cs_path, "r", encoding="utf-8") as f:
            records: dict[str, Any] = json.load(f)
        restored: list[str] = []
        removed: list[str] = []
        verified: dict[str, bool] = {}

        for norm_rel, info in records.items():
            target = os.path.join(game_dir, *norm_rel.split("/"))
            if info.get("existed"):
                src = os.path.join(bdir, *norm_rel.split("/"))
                if not os.path.isfile(src):
                    raise FileNotFoundError(f"ملف النسخة الاحتياطية مفقود: {norm_rel}")
                os.makedirs(os.path.dirname(target), exist_ok=True)
                shutil.copy2(src, target)
                actual = sha256_file(target)
                verified[norm_rel] = actual == info.get("sha256")
                restored.append(norm_rel)
            else:
                if os.path.isfile(target):
                    os.remove(target)
                    removed.append(norm_rel)
                verified[norm_rel] = not os.path.isfile(target)

        return {
            "restored": restored,
            "removed": removed,
            "verified": verified,
            "all_ok": all(verified.values()) if verified else True,
        }

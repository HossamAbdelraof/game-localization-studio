"""Smart parallel batch AI translator using SSE streaming, instant socket abort, and hallucination guards."""

from __future__ import annotations

import datetime
import http.client
import json
import socket
import ssl
import threading
import urllib.parse
from typing import Any

from .categorizer import classify_entry
from .project_store import ProjectStore
from .text_compact import (
    _clean_single_line_response,
    check_translation_quality,
    filter_glossary_for_batch,
    format_numbered_batch,
    is_translatable,
    parse_numbered_response,
    prepare_for_llm,
    restore_from_llm,
)

STYLE_PRESETS: dict[str, dict[str, str]] = {
    "natural_ar": {
        "label_ar": "عربية طبيعية واضحة (موصى بها)",
        "prompt": "Rewrite into natural, expressive, modern, unified Arabic (light neutral spoken style—do NOT mix Levantine/Gulf/Egyptian randomly in the same scene). Capture tone, humor, urgency, and emotion rather than translating word-for-word. Keep UI labels short and punchy.",
    },
    "egyptian_light": {
        "label_ar": "لهجة مصرية خفيفة ودافئة",
        "prompt": "Rewrite dialogues into lively, warm, natural Egyptian colloquial Arabic (as real characters speak—never stiff or literal). Keep UI labels and button names clean, short, and clear.",
    },
    "msa_simple": {
        "label_ar": "فصحى مبسطة موحدة",
        "prompt": "Rewrite into smooth, idiomatic, easy-to-read Modern Standard Arabic with natural phrasing and emotion—avoid stiff literal calques. Keep UI labels concise.",
    },
    "custom": {
        "label_ar": "تعليمات مخصّصة",
        "prompt": "",
    },
}


class _JobCancelledError(Exception):
    """Raised internally when a job is stopped mid-flight."""


def _force_close_conn(conn: http.client.HTTPConnection) -> None:
    """Shutdown and close an HTTPConnection socket immediately so LM Studio halts GPU generation."""
    try:
        sock = conn.sock
        if sock is not None:
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            try:
                sock.close()
            except OSError:
                pass
    except (OSError, AttributeError):
        pass
    try:
        conn.close()
    except Exception:
        pass


def call_chat_completion(
    base_url: str,
    api_key: str,
    model: str,
    system_prompt: str,
    user_prompt: str,
    temperature: float = 0.15,
    timeout: int = 300,
    job: _JobState | None = None,
) -> str:
    """Call an OpenAI-compatible /chat/completions endpoint with SSE streaming & instant cancel support."""
    clean_base = base_url.strip().rstrip("/")
    full_url = f"{clean_base}/chat/completions"
    parsed_url = urllib.parse.urlparse(full_url)
    is_https = parsed_url.scheme.lower() == "https"
    host = parsed_url.hostname or "127.0.0.1"
    port = parsed_url.port or (443 if is_https else 80)
    req_path = parsed_url.path or "/v1/chat/completions"
    if parsed_url.query:
        req_path = f"{req_path}?{parsed_url.query}"

    headers = {
        "Content-Type": "application/json",
        "Accept": "text/event-stream, application/json",
        "User-Agent": "GameLocalizationStudio/0.1",
        "Connection": "close",
    }
    if api_key.strip():
        headers["Authorization"] = f"Bearer {api_key.strip()}"
    if "openrouter.ai" in clean_base.lower():
        headers["HTTP-Referer"] = "http://localhost:8765"
        headers["X-Title"] = "Game Localization Studio"

    payload: dict[str, Any] = {
        "model": model,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": user_prompt},
        ],
        "temperature": temperature,
        "stream": True,
    }
    data = json.dumps(payload, ensure_ascii=False).encode("utf-8")

    if job is not None and job.stop_flag:
        raise _JobCancelledError("Job stopped before sending request.")

    if is_https:
        conn: http.client.HTTPConnection = http.client.HTTPSConnection(
            host, port, timeout=timeout, context=ssl.create_default_context()
        )
    else:
        conn = http.client.HTTPConnection(host, port, timeout=timeout)

    if job is not None:
        job.register_conn(conn)

    try:
        conn.request("POST", req_path, body=data, headers=headers)
        if job is not None and job.stop_flag:
            raise _JobCancelledError("Job stopped while sending request.")

        resp = conn.getresponse()
        if resp.status >= 400:
            err_body = resp.read(512).decode("utf-8", errors="replace")[:260]
            raise RuntimeError(f"خطأ HTTP {resp.status} من النموذج: {err_body}")

        ctype = (resp.getheader("Content-Type") or "").lower()
        if "text/event-stream" in ctype:
            chunks: list[str] = []
            while True:
                if job is not None and job.stop_flag:
                    raise _JobCancelledError("Job stopped mid-stream.")
                raw_line = resp.readline()
                if not raw_line:
                    break
                line = raw_line.decode("utf-8", errors="replace").strip()
                if not line or line.startswith(":"):
                    continue
                if not line.startswith("data:"):
                    continue
                payload_str = line[5:].strip()
                if payload_str == "[DONE]":
                    break
                try:
                    ev = json.loads(payload_str)
                except ValueError:
                    continue
                choices = ev.get("choices") or []
                if not choices:
                    continue
                delta = choices[0].get("delta") or {}
                piece = delta.get("content")
                if piece:
                    chunks.append(str(piece))
                elif not delta:
                    # Fallback if a server sent message.content inside SSE
                    msg = choices[0].get("message") or {}
                    if msg.get("content"):
                        chunks.append(str(msg["content"]))
            if job is not None and job.stop_flag:
                raise _JobCancelledError("Job stopped after stream closed.")
            return "".join(chunks)

        # Non-streaming plain JSON response fallback
        raw_body = resp.read().decode("utf-8", errors="replace")
        if job is not None and job.stop_flag:
            raise _JobCancelledError("Job stopped after receiving response.")
        body = json.loads(raw_body)
        choices = body.get("choices") or []
        if not choices:
            raise RuntimeError("رد النموذج لا يحتوي على choices.")
        msg = choices[0].get("message") or {}
        return str(msg.get("content") or "")
    except _JobCancelledError:
        raise
    except (socket.timeout, TimeoutError) as exc:
        if job is not None and job.stop_flag:
            raise _JobCancelledError("Job stopped during timeout.") from exc
        raise RuntimeError("انتهت مهلة انتظار رد النموذج.") from exc
    except (OSError, http.client.HTTPException) as exc:
        if job is not None and job.stop_flag:
            raise _JobCancelledError("Job stopped via socket shutdown.") from exc
        raise RuntimeError(f"تعذر الاتصال بـ {clean_base}: {exc}") from exc
    finally:
        if job is not None:
            job.unregister_conn(conn)
        _force_close_conn(conn)


def _build_system_prompt(
    style_preset: str,
    custom_instructions: str,
    glossary_slice: str,
    single_line: bool = False,
    target_language: str = "Arabic",
) -> str:
    lang = (target_language or "Arabic").strip() or "Arabic"
    style_text = STYLE_PRESETS.get(style_preset, STYLE_PRESETS["natural_ar"])["prompt"]
    if single_line:
        parts = [
            f"You are a creative video game localizer, not a literal translator. Rewrite and adapt the line below into natural {lang} so it sounds genuinely spoken in-game.",
            f"Capture the real meaning, tone, idioms, and emotion instead of translating word-for-word. Output ONLY the {lang} translation.",
            f"Keep variables ({{var}}, %s, [var]), tokens (§0§), and literal \\n unchanged. No diacritics. Logical UTF-8 {lang}.",
        ]
    else:
        parts = [
            "You are a creative video game localizer, not a literal word-for-word translator.",
            f"Rewrite and adapt each numbered line below into natural, idiomatic {lang} that captures the true meaning, emotion, humor, and context as a native speaker would actually say it.",
            "Adapt idioms and reactions naturally; keep short UI labels crisp.",
            "Start every output line with its exact input number and a pipe (1|..., 2|..., 3|...).",
            "Rules: keep the exact line numbers, keep variables ({var}, %s, [var]), tokens (§0§), and literal \\n unchanged. No diacritics. Output ONLY the numbered lines.",
        ]
    if style_text:
        parts.append(f"Style: {style_text}")
    if custom_instructions.strip():
        parts.append(f"Extra: {custom_instructions.strip()}")
    if glossary_slice.strip():
        parts.append(f"Glossary:\n{glossary_slice.strip()}")
    return "\n".join(parts)


class _JobState:
    def __init__(self, project_id: str, model: str, workers: int = 1) -> None:
        self.project_id = project_id
        self.model = model
        self.workers = workers
        self.lock = threading.Lock()
        self.state = "running"  # running | paused | stopping | stopped | completed | error
        self.pause_event = threading.Event()
        self.pause_event.set()
        self.stop_flag = False
        self.coordinator_thread: threading.Thread | None = None
        self._active_conns: set[http.client.HTTPConnection] = set()
        self.total_unique = 0
        self.done_unique = 0
        self.updated_entries = 0
        self.skipped_non_translatable = 0
        self.batches_done = 0
        self.batches_total = 0
        self.retried_items = 0
        self.failed_items = 0
        self.error = ""
        self.recent_logs: list[str] = []

    def register_conn(self, conn: http.client.HTTPConnection) -> None:
        with self.lock:
            self._active_conns.add(conn)
            already_stopped = self.stop_flag
        if already_stopped:
            _force_close_conn(conn)

    def unregister_conn(self, conn: http.client.HTTPConnection) -> None:
        with self.lock:
            self._active_conns.discard(conn)

    def abort_connections(self) -> int:
        with self.lock:
            conns = list(self._active_conns)
            self._active_conns.clear()
        for c in conns:
            _force_close_conn(c)
        return len(conns)

    def log(self, msg: str) -> None:
        stamp = datetime.datetime.now().strftime("%H:%M:%S")
        self.recent_logs.append(f"[{stamp}] {msg}")
        if len(self.recent_logs) > 15:
            self.recent_logs = self.recent_logs[-15:]

    def to_dict(self) -> dict[str, Any]:
        with self.lock:
            pct = round((self.done_unique / self.total_unique * 100.0), 1) if self.total_unique else 0.0
            return {
                "project_id": self.project_id,
                "model": self.model,
                "workers": self.workers,
                "state": self.state,
                "total_unique": self.total_unique,
                "done_unique": self.done_unique,
                "progress_pct": pct,
                "updated_entries": self.updated_entries,
                "skipped_non_translatable": self.skipped_non_translatable,
                "batches_done": self.batches_done,
                "batches_total": self.batches_total,
                "retried_items": self.retried_items,
                "failed_items": self.failed_items,
                "error": self.error,
                "recent_logs": list(self.recent_logs),
            }


class BatchTranslationManager:
    """Manages parallel compact-text AI translation jobs with SSE cancel, guards, and safe restarts."""

    def __init__(self, store: ProjectStore) -> None:
        self.store = store
        self._lock = threading.Lock()
        self._jobs: dict[str, _JobState] = {}

    def get_status(self, project_id: str) -> dict[str, Any]:
        with self._lock:
            job = self._jobs.get(project_id)
            if job is None:
                return {"project_id": project_id, "state": "idle", "recent_logs": []}
            return job.to_dict()

    def control(self, project_id: str, action: str) -> dict[str, Any]:
        with self._lock:
            job = self._jobs.get(project_id)
            if job is None:
                raise ValueError("لا توجد مهمة ترجمة جارية لهذا المشروع.")
        if action == "pause":
            with job.lock:
                if job.state == "running":
                    job.pause_event.clear()
                    job.state = "paused"
                    job.log("تم إيقاف المهمة مؤقتاً.")
                elif job.state == "paused":
                    job.pause_event.set()
                    job.state = "running"
                    job.log("تم استئناف المهمة.")
        elif action == "stop":
            with job.lock:
                job.stop_flag = True
                job.pause_event.set()
                if job.state in ("running", "paused", "stopping"):
                    job.state = "stopping"
                job.log("جاري إيقاف النموذج وإغلاق الاتصالات النشطة...")
            aborted = job.abort_connections()
            with job.lock:
                if aborted > 0:
                    job.log(f"تم قطع {aborted} اتصال نشط مع النموذج فوراً.")
        else:
            raise ValueError(f"إجراء غير معروف: {action}")
        return job.to_dict()

    def start(
        self,
        project_id: str,
        base_url: str,
        api_key: str,
        model: str,
        selected_sheets: list[str] | None = None,
        batch_size: int = 30,
        max_entries: int = 0,
        deduplicate: bool = True,
        style_preset: str = "natural_ar",
        custom_instructions: str = "",
        glossary: str = "",
        workers: int = 1,
        skip_non_translatable: bool = True,
        disable_thinking: bool = False,
        categories: list[str] | None = None,
        target_language: str = "Arabic",
    ) -> dict[str, Any]:
        if not model.strip():
            raise ValueError("يرجى اختيار أو كتابة اسم النموذج أولاً.")
        batch_size = max(5, min(120, int(batch_size or 30)))
        max_entries = max(0, int(max_entries or 0))
        workers = max(1, min(16, int(workers or 1)))

        with self._lock:
            prev = self._jobs.get(project_id)
            if prev is not None and prev.coordinator_thread is not None and prev.coordinator_thread.is_alive():
                if prev.state in ("running", "paused"):
                    raise ValueError("هناك مهمة ترجمة جارية بالفعل لهذا المشروع.")
                prev_thread = prev.coordinator_thread
            else:
                prev_thread = None

        # Wait outside manager lock so previous stopping workers exit completely BEFORE loading fresh sheets
        if prev is not None and prev_thread is not None:
            prev.abort_connections()
            prev_thread.join(timeout=5.0)
            if prev_thread.is_alive():
                raise ValueError("جاري إيقاف المهمة السابقة، حاول مرة أخرى بعد ثوانٍ.")

        with self._lock:
            job = _JobState(project_id, model.strip(), workers=workers)
            thread = threading.Thread(
                target=self._run_job,
                args=(
                    job,
                    base_url,
                    api_key,
                    model.strip(),
                    set(selected_sheets or []),
                    batch_size,
                    max_entries,
                    deduplicate,
                    style_preset,
                    custom_instructions,
                    glossary,
                    workers,
                    skip_non_translatable,
                    disable_thinking,
                    set(categories) if categories else None,
                    str(target_language or "Arabic"),
                ),
                daemon=True,
            )
            job.coordinator_thread = thread
            self._jobs[project_id] = job
            thread.start()
        return job.to_dict()

    def _run_job(
        self,
        job: _JobState,
        base_url: str,
        api_key: str,
        model: str,
        wanted_sheets: set[str],
        batch_size: int,
        max_entries: int,
        deduplicate: bool,
        style_preset: str,
        custom_instructions: str,
        glossary: str,
        workers: int = 1,
        skip_non_translatable: bool = True,
        disable_thinking: bool = False,
        wanted_categories: set[str] | None = None,
        target_language: str = "Arabic",
    ) -> None:
        try:
            sheets = self.store.load_sheets(job.project_id)
            if not sheets:
                raise ValueError("لا توجد نصوص مستخرجة للمشروع.")

            groups: dict[str, list[dict[str, Any]]] = {}
            ordered_items: list[tuple[str, list[dict[str, Any]]]] = []
            collected_count = 0
            skipped_count = 0

            for sheet_name in sorted(sheets):
                if wanted_sheets and sheet_name not in wanted_sheets:
                    continue
                for entry in sheets[sheet_name]:
                    src = str(entry.get("source") or "")
                    tr = str(entry.get("translation") or "")
                    if tr.strip() or not src.strip():
                        continue
                    if wanted_categories is not None:
                        cat = classify_entry(
                            sheet_name,
                            str(entry.get("key", "")),
                            src,
                            str(entry.get("context", "")),
                        )
                        if cat not in wanted_categories:
                            continue
                    if skip_non_translatable and not is_translatable(src):
                        skipped_count += 1
                        continue
                    if max_entries > 0 and collected_count >= max_entries:
                        break
                    collected_count += 1
                    if deduplicate:
                        if src in groups:
                            groups[src].append(entry)
                        else:
                            groups[src] = [entry]
                            ordered_items.append((src, groups[src]))
                    else:
                        ordered_items.append((src, [entry]))
                if max_entries > 0 and collected_count >= max_entries:
                    break

            if not ordered_items:
                with job.lock:
                    job.skipped_non_translatable = skipped_count
                    job.state = "completed"
                    job.log("كل النصوص القابلة للترجمة مكتملة بالفعل!")
                return

            batches = [ordered_items[i : i + batch_size] for i in range(0, len(ordered_items), batch_size)]
            active_workers = min(workers, len(batches))
            saved_dupes = collected_count - len(ordered_items)
            with job.lock:
                job.workers = active_workers
                job.total_unique = len(ordered_items)
                job.batches_total = len(batches)
                job.skipped_non_translatable = skipped_count
                extras = []
                if saved_dupes > 0:
                    extras.append(f"وفّرنا {saved_dupes} مكرر")
                if skipped_count > 0:
                    extras.append(f"تخطينا {skipped_count} رمز/رقم")
                extra_txt = f" ({' · '.join(extras)})" if extras else ""
                job.log(
                    f"بدء نمط النص الصافي: {len(ordered_items)} سطر فريد في {len(batches)} دفعة "
                    f"({active_workers} عمال){extra_txt}."
                )

            next_idx = [0]
            consecutive_errors = [0]
            no_think_prefix = "/no_think\n" if disable_thinking else ""

            def _is_fatal_error(msg: str) -> bool:
                return any(tok in msg for tok in ("HTTP 401", "HTTP 403", "تعذر الاتصال"))

            def _process_sub_batch(
                worker_num: int,
                b_idx: int,
                sub_batch: list[tuple[str, list[dict[str, Any]]]],
                can_split: bool = True,
            ) -> tuple[dict[int, str], int, int]:
                if job.stop_flag:
                    raise _JobCancelledError()
                prepared = [prepare_for_llm(src) for src, _ in sub_batch]
                clean_lines = [p.clean_text for p in prepared]
                glossary_slice = filter_glossary_for_batch(glossary, [src for src, _ in sub_batch])
                sys_prompt = _build_system_prompt(
                    style_preset, custom_instructions, glossary_slice, single_line=False, target_language=target_language
                )
                user_prompt = no_think_prefix + format_numbered_batch(clean_lines)

                try:
                    raw = call_chat_completion(
                        base_url, api_key, model, sys_prompt, user_prompt, temperature=0.35, job=job
                    )
                except _JobCancelledError:
                    raise
                except Exception as exc:
                    is_timeout = "انتهت مهلة" in str(exc) or isinstance(exc, TimeoutError)
                    if is_timeout and can_split and len(sub_batch) >= 2 and not job.stop_flag:
                        mid = len(sub_batch) // 2
                        with job.lock:
                            job.log(
                                f"عامل {worker_num} · دفعة {b_idx}: انتهت المهلة — تقسيم تلقائي إلى نصفين ({mid} + {len(sub_batch) - mid})."
                            )
                        a1, r1, f1 = _process_sub_batch(worker_num, b_idx, sub_batch[:mid], can_split=False)
                        a2, r2, f2 = _process_sub_batch(worker_num, b_idx, sub_batch[mid:], can_split=False)
                        merged_acc = dict(a1)
                        for k, v in a2.items():
                            merged_acc[k + mid] = v
                        return merged_acc, r1 + r2, f1 + f2
                    raise

                parsed = parse_numbered_response(raw, expected_count=len(clean_lines))
                if not parsed and can_split and len(sub_batch) >= 4 and not job.stop_flag:
                    mid = len(sub_batch) // 2
                    preview = (raw or "").strip()[:80].replace("\n", " / ")
                    with job.lock:
                        job.log(
                            f"عامل {worker_num} · دفعة {b_idx}: تعذّر تحليل الرد ({preview!r}) — تقسيم تلقائي إلى نصفين ({mid} + {len(sub_batch) - mid})."
                        )
                    a1, r1, f1 = _process_sub_batch(worker_num, b_idx, sub_batch[:mid], can_split=False)
                    a2, r2, f2 = _process_sub_batch(worker_num, b_idx, sub_batch[mid:], can_split=False)
                    merged_acc = dict(a1)
                    for k, v in a2.items():
                        merged_acc[k + mid] = v
                    return merged_acc, r1 + r2, f1 + f2

                accepted: dict[int, str] = {}
                rejected: list[tuple[int, str]] = []
                for idx, prep in enumerate(prepared):
                    cand = parsed.get(idx + 1, "")
                    ok, reason = check_translation_quality(prep.clean_text, cand, prep.masks)
                    if ok:
                        accepted[idx] = restore_from_llm(cand, prep)
                    else:
                        rejected.append((idx, reason))

                retried_here = 0
                failed_here = 0
                if rejected and not job.stop_flag:
                    retried_here = len(rejected)
                    reasons = ", ".join(sorted({r for _, r in rejected}))
                    with job.lock:
                        job.log(f"عامل {worker_num} · دفعة {b_idx}: إعادة فردية لـ {retried_here} سطر ({reasons}).")
                    for idx, _ in rejected:
                        if job.stop_flag:
                            break
                        prep = prepared[idx]
                        s_glossary = filter_glossary_for_batch(glossary, [prep.original])
                        s_sys = _build_system_prompt(
                            style_preset, custom_instructions, s_glossary, single_line=True, target_language=target_language
                        )
                        s_user = no_think_prefix + prep.clean_text
                        try:
                            raw_s = call_chat_completion(
                                base_url, api_key, model, s_sys, s_user, temperature=0.15, job=job
                            )
                            cand_s = _clean_single_line_response(
                                raw_s, expect_multiline=("\\n" in prep.clean_text)
                            )
                            ok_s, _ = check_translation_quality(prep.clean_text, cand_s, prep.masks)
                            if ok_s:
                                accepted[idx] = restore_from_llm(cand_s, prep)
                            else:
                                failed_here += 1
                        except _JobCancelledError:
                            break
                        except Exception:
                            failed_here += 1
                return accepted, retried_here, failed_here

            def worker_loop(worker_num: int) -> None:
                while True:
                    if job.stop_flag:
                        break
                    job.pause_event.wait()
                    with job.lock:
                        if job.stop_flag or next_idx[0] >= len(batches):
                            break
                        b_idx = next_idx[0] + 1
                        batch = batches[next_idx[0]]
                        next_idx[0] += 1

                    try:
                        accepted, retried_here, failed_here = _process_sub_batch(worker_num, b_idx, batch, can_split=True)
                        if not accepted and job.stop_flag:
                            break
                        with job.lock:
                            for idx, tr_val in accepted.items():
                                _, targets = batch[idx]
                                for entry in targets:
                                    entry["translation"] = tr_val
                                    job.updated_entries += 1
                            job.retried_items += retried_here
                            job.failed_items += failed_here
                            job.done_unique += len(batch)
                            job.batches_done += 1
                            consecutive_errors[0] = 0
                            self.store.save_sheets(job.project_id, sheets)
                            job.log(
                                f"عامل {worker_num} · اكتملت الدفعة {b_idx}/{len(batches)} — قُبِل {len(accepted)}/{len(batch)}."
                            )
                    except _JobCancelledError:
                        break
                    except Exception as exc:
                        err_msg = str(exc)
                        fatal = False
                        with job.lock:
                            if job.stop_flag:
                                break
                            consecutive_errors[0] += 1
                            fatal = _is_fatal_error(err_msg) or consecutive_errors[0] >= 3
                            if fatal:
                                if not job.error:
                                    job.error = err_msg
                                job.stop_flag = True
                                job.log(f"عامل {worker_num} · خطأ متكرر/حرج، تم الإيقاف: {err_msg}")
                            else:
                                job.failed_items += len(batch)
                                job.done_unique += len(batch)
                                job.batches_done += 1
                                job.log(
                                    f"عامل {worker_num} · تجاوز الدفعة {b_idx} بعد خطأ مؤقت ({consecutive_errors[0]}/3): {err_msg}"
                                )
                        if fatal:
                            job.abort_connections()
                            break

            threads = [
                threading.Thread(target=worker_loop, args=(w + 1,), daemon=True)
                for w in range(active_workers)
            ]
            for t in threads:
                t.start()
            for t in threads:
                t.join()

            job.abort_connections()
            with job.lock:
                if job.error:
                    job.state = "error"
                elif job.stop_flag:
                    job.state = "stopped"
                    job.log(f"توقفت المهمة بأمان — حُفظ {job.updated_entries} بنداً مترجماً.")
                else:
                    job.state = "completed"
                    job.log(f"انتهت المهمة! حُدّث {job.updated_entries} بنداً وحُفظت جميع التعديلات.")
        except Exception as exc:
            job.abort_connections()
            with job.lock:
                job.state = "error"
                job.error = str(exc)
                job.log(f"خطأ: {exc}")

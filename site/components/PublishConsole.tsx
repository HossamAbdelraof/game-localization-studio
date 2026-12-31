"use client";

import { useEffect, useRef, useState, type FormEvent } from "react";
import Link from "next/link";
import {
  AlertTriangle,
  CheckCircle2,
  FileArchive,
  KeyRound,
  Loader2,
  Server,
  Upload,
  X,
} from "lucide-react";
import type { PackSummary } from "@/lib/types";
import { formatBytes } from "@/lib/i18n";
import { CopyButton } from "./CopyButton";
import { usePreferences } from "./PreferencesProvider";

export function PublishConsole({
  mode,
  publishEnabled,
  maxArchiveBytes,
}: {
  mode: "postgres" | "demo";
  publishEnabled: boolean;
  maxArchiveBytes: number;
}) {
  const { lang, t } = usePreferences();
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [origin, setOrigin] = useState("https://your-site.vercel.app");

  const [file, setFile] = useState<File | null>(null);
  const [dragActive, setDragActive] = useState(false);
  const [token, setToken] = useState("");
  const [engine, setEngine] = useState("");
  const [authorName, setAuthorName] = useState("");
  const [description, setDescription] = useState("");
  const [tags, setTags] = useState("");

  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [published, setPublished] = useState<{
    pack: PackSummary;
    detail_url: string;
  } | null>(null);

  useEffect(() => {
    setOrigin(window.location.origin);
  }, []);

  function selectFile(next: File | null) {
    setError(null);
    setPublished(null);
    if (!next) {
      setFile(null);
      return;
    }
    if (!next.name.toLowerCase().endsWith(".zip")) {
      setError(t.publish.fileTypeInvalid);
      return;
    }
    if (next.size > maxArchiveBytes) {
      setError(t.publish.fileTooLarge);
      return;
    }
    setFile(next);
  }

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    setError(null);

    if (!file) {
      setError(t.publish.fileRequired);
      return;
    }
    if (file.size > maxArchiveBytes) {
      setError(t.publish.fileTooLarge);
      return;
    }
    if (!token.trim()) {
      setError(t.publish.tokenRequired);
      return;
    }

    const formData = new FormData();
    formData.append("file", file);
    if (engine.trim()) formData.append("engine", engine.trim());
    if (authorName.trim()) formData.append("author_name", authorName.trim());
    if (description.trim()) formData.append("description", description.trim());
    if (tags.trim()) formData.append("tags", tags.trim());

    setSubmitting(true);
    try {
      const res = await fetch("/api/library/publish", {
        method: "POST",
        headers: {
          Authorization: `Bearer ${token.trim()}`,
        },
        body: formData,
      });

      const body = (await res.json().catch(() => null)) as
        | { pack?: PackSummary; detail_url?: string; error?: string }
        | null;

      if (!res.ok) {
        setError(body?.error || `${t.publish.genericError} (HTTP ${res.status})`);
        return;
      }

      if (body?.pack && body.detail_url) {
        setPublished({ pack: body.pack, detail_url: body.detail_url });
        setFile(null);
        setToken("");
        if (fileInputRef.current) fileInputRef.current.value = "";
      } else {
        setError(t.publish.genericError);
      }
    } catch {
      setError(t.publish.genericError);
    } finally {
      setSubmitting(false);
    }
  }

  const canSubmit = mode === "postgres" && publishEnabled && !submitting;

  return (
    <div className="mx-auto max-w-7xl px-4 py-12 sm:px-6 lg:px-8">
      <div>
        <span className="inline-flex items-center gap-2 rounded-full border border-accent/30 bg-accent/10 px-3 py-1 text-xs font-semibold text-accent">
          <Upload className="h-3.5 w-3.5" />
          {t.publish.eyebrow}
        </span>
        <h1 className="mt-3 text-3xl font-extrabold tracking-tight text-ink sm:text-4xl">
          {t.publish.title}
        </h1>
        <p className="mt-2 max-w-2xl text-sm text-muted sm:text-base">
          {t.publish.subtitle}
        </p>
      </div>

      {mode === "demo" ? (
        <div className="mt-6 flex items-start gap-3 rounded-2xl border border-warn/35 bg-warn/10 p-4 text-sm text-warn">
          <AlertTriangle className="mt-0.5 h-5 w-5 shrink-0" />
          <div>
            <div className="font-bold">{t.publish.demoWarningTitle}</div>
            <p className="mt-1 text-xs text-ink-soft sm:text-sm">
              {t.publish.demoWarningText}
            </p>
          </div>
        </div>
      ) : !publishEnabled ? (
        <div className="mt-6 flex items-start gap-3 rounded-2xl border border-warn/35 bg-warn/10 p-4 text-sm text-warn">
          <AlertTriangle className="mt-0.5 h-5 w-5 shrink-0" />
          <div>
            <div className="font-bold">{t.publish.disabledTitle}</div>
            <p className="mt-1 text-xs text-ink-soft sm:text-sm">
              {t.publish.disabledText}
            </p>
          </div>
        </div>
      ) : null}

      <div className="mt-8 grid gap-6 lg:grid-cols-12">
        {/* Upload Form */}
        <div className="card-surface rounded-3xl p-6 sm:p-8 lg:col-span-7">
          <h2 className="text-xl font-bold text-ink">{t.publish.formTitle}</h2>
          <p className="mt-1 text-sm text-muted">{t.publish.formSubtitle}</p>

          {published ? (
            <div className="mt-6 rounded-2xl border border-ok/35 bg-ok/10 p-6">
              <div className="flex items-start gap-3">
                <CheckCircle2 className="mt-0.5 h-6 w-6 shrink-0 text-ok" />
                <div className="min-w-0 flex-1">
                  <h3 className="text-lg font-bold text-ink">
                    {t.publish.successTitle}
                  </h3>
                  <p className="mt-1 text-sm text-ink-soft">
                    {t.publish.successText}
                  </p>
                  <div className="mt-3 rounded-xl border border-border bg-bg-elev px-3 py-2 text-xs">
                    <div className="font-bold text-ink">
                      <bdi dir="auto">{published.pack.game_title}</bdi>
                    </div>
                    <div className="font-mono-data mt-1 text-muted">
                      <bdi dir="ltr">
                        {published.pack.pack_id} · v{published.pack.latest_version} ·{" "}
                        {formatBytes(published.pack.archive_bytes, lang)}
                      </bdi>
                    </div>
                  </div>
                  <div className="mt-4 flex flex-wrap gap-3">
                    <Link href={published.detail_url} className="btn-primary px-4 py-2 text-sm">
                      {t.publish.openPack}
                    </Link>
                    <button
                      type="button"
                      onClick={() => setPublished(null)}
                      className="btn-secondary cursor-pointer px-4 py-2 text-sm"
                    >
                      {t.publish.uploadAnother}
                    </button>
                  </div>
                </div>
              </div>
            </div>
          ) : (
            <form onSubmit={handleSubmit} className="mt-6 space-y-5">
              {/* Drag & Drop */}
              <div
                onDragOver={(e) => {
                  e.preventDefault();
                  setDragActive(true);
                }}
                onDragLeave={() => setDragActive(false)}
                onDrop={(e) => {
                  e.preventDefault();
                  setDragActive(false);
                  const dropped = e.dataTransfer.files?.[0] ?? null;
                  selectFile(dropped);
                }}
                onClick={() => fileInputRef.current?.click()}
                role="button"
                tabIndex={0}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    fileInputRef.current?.click();
                  }
                }}
                className={`cursor-pointer rounded-2xl border-2 border-dashed p-6 text-center transition ${
                  dragActive
                    ? "border-accent bg-accent/10"
                    : "border-border-strong bg-bg-elev hover:border-accent/70"
                }`}
              >
                <input
                  ref={fileInputRef}
                  type="file"
                  accept=".zip,application/zip"
                  className="hidden"
                  onChange={(e) => selectFile(e.target.files?.[0] ?? null)}
                />
                {file ? (
                  <div className="flex items-center justify-between gap-3 text-start">
                    <div className="flex min-w-0 items-center gap-3">
                      <FileArchive className="h-8 w-8 shrink-0 text-accent" />
                      <div className="min-w-0">
                        <div className="text-xs text-muted">
                          {t.publish.selectedFile}
                        </div>
                        <div className="font-mono-data truncate text-sm font-semibold text-ink">
                          <bdi dir="ltr">{file.name}</bdi>
                        </div>
                        <div className="font-mono-data text-xs text-muted">
                          <bdi dir="ltr">{formatBytes(file.size, lang)}</bdi>
                        </div>
                      </div>
                    </div>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        selectFile(null);
                        if (fileInputRef.current) fileInputRef.current.value = "";
                      }}
                      className="btn-secondary cursor-pointer px-2.5 py-1.5 text-xs"
                    >
                      <X className="h-3.5 w-3.5" />
                      <span>{t.publish.removeFile}</span>
                    </button>
                  </div>
                ) : (
                  <div className="flex flex-col items-center gap-2">
                    <div className="flex h-12 w-12 items-center justify-center rounded-2xl bg-accent/15 text-accent">
                      <Upload className="h-6 w-6" />
                    </div>
                    <div className="text-sm font-semibold text-ink">
                      {t.publish.dropTitle}
                    </div>
                    <div className="text-xs text-muted">{t.publish.dropHint}</div>
                  </div>
                )}
              </div>

              <div>
                <label className="mb-1.5 flex items-center gap-1.5 text-sm font-medium text-ink">
                  <KeyRound className="h-4 w-4 text-accent" />
                  <span>{t.publish.tokenLabel}</span>
                </label>
                <input
                  type="password"
                  autoComplete="off"
                  value={token}
                  onChange={(e) => setToken(e.target.value)}
                  placeholder={t.publish.tokenPlaceholder}
                  className="input-field font-mono-data h-11 w-full px-3.5 text-sm"
                />
                <p className="mt-1.5 text-xs text-muted">{t.publish.tokenHint}</p>
              </div>

              <div className="grid gap-4 sm:grid-cols-2">
                <div>
                  <label className="mb-1.5 block text-sm font-medium text-ink">
                    {t.publish.engineLabel}
                  </label>
                  <input
                    type="text"
                    value={engine}
                    onChange={(e) => setEngine(e.target.value)}
                    placeholder={t.publish.enginePlaceholder}
                    className="input-field h-11 w-full px-3.5 text-sm"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-sm font-medium text-ink">
                    {t.publish.authorLabel}
                  </label>
                  <input
                    type="text"
                    value={authorName}
                    onChange={(e) => setAuthorName(e.target.value)}
                    placeholder={t.publish.authorPlaceholder}
                    className="input-field h-11 w-full px-3.5 text-sm"
                  />
                </div>
              </div>

              <div>
                <label className="mb-1.5 block text-sm font-medium text-ink">
                  {t.publish.descLabel}
                </label>
                <textarea
                  rows={3}
                  value={description}
                  onChange={(e) => setDescription(e.target.value)}
                  placeholder={t.publish.descPlaceholder}
                  className="input-field w-full p-3.5 text-sm"
                />
              </div>

              <div>
                <label className="mb-1.5 block text-sm font-medium text-ink">
                  {t.publish.tagsLabel}
                </label>
                <input
                  type="text"
                  value={tags}
                  onChange={(e) => setTags(e.target.value)}
                  placeholder={t.publish.tagsPlaceholder}
                  className="input-field h-11 w-full px-3.5 text-sm"
                />
              </div>

              {error ? (
                <div className="rounded-xl border border-bad/35 bg-bad/10 px-4 py-3 text-sm text-bad">
                  {error}
                </div>
              ) : null}

              <button
                type="submit"
                disabled={!canSubmit}
                className="btn-primary w-full cursor-pointer px-5 py-3 text-sm disabled:cursor-not-allowed disabled:opacity-50"
              >
                {submitting ? (
                  <>
                    <Loader2 className="h-4 w-4 animate-spin" />
                    <span>{t.publish.submitting}</span>
                  </>
                ) : (
                  <>
                    <Upload className="h-4 w-4" />
                    <span>{t.publish.submit}</span>
                  </>
                )}
              </button>
            </form>
          )}
        </div>

        {/* Connect Studio Sidebar */}
        <div className="card-surface flex flex-col gap-5 rounded-3xl p-6 sm:p-8 lg:col-span-5">
          <div>
            <div className="flex h-11 w-11 items-center justify-center rounded-2xl bg-info/15 text-info">
              <Server className="h-5 w-5" />
            </div>
            <h2 className="mt-4 text-xl font-bold text-ink">
              {t.publish.studioTitle}
            </h2>
            <p className="mt-1.5 text-sm text-muted">
              {t.publish.studioSubtitle}
            </p>
          </div>

          <div>
            <div className="mb-1.5 text-xs font-semibold text-muted">
              {t.publish.catalogUrlLabel}
            </div>
            <div className="flex items-center justify-between gap-2 rounded-xl border border-border bg-bg-elev px-3 py-2.5">
              <code className="font-mono-data truncate text-xs text-ink">
                <bdi dir="ltr">{origin}</bdi>
              </code>
              <CopyButton
                value={origin}
                label={t.downloads.copy}
                copiedLabel={t.downloads.copied}
                size="xs"
              />
            </div>
          </div>

          <div>
            <div className="mb-2 text-xs font-semibold text-muted">
              {t.publish.endpointsLabel}
            </div>
            <div className="space-y-2">
              {[
                ["GET /v1/packs", `${origin}/v1/packs`],
                ["POST /v1/packs", `${origin}/v1/packs`],
                ["GET /api/health", `${origin}/api/health`],
              ].map(([label, url]) => (
                <div
                  key={label}
                  className="flex items-center justify-between gap-2 rounded-xl border border-border bg-bg-elev px-3 py-2"
                >
                  <code className="font-mono-data truncate text-xs text-ink-soft">
                    <bdi dir="ltr">{label}</bdi>
                  </code>
                  <CopyButton
                    value={url}
                    label={t.downloads.copy}
                    copiedLabel={t.downloads.copied}
                    size="xs"
                  />
                </div>
              ))}
            </div>
          </div>

          <ol className="space-y-3 border-t border-border pt-5 text-sm text-ink-soft">
            {t.publish.studioSteps.map((step, i) => (
              <li key={step} className="flex items-start gap-3">
                <span className="font-mono-data flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-surface-2 text-xs font-bold text-accent">
                  <bdi dir="ltr">{i + 1}</bdi>
                </span>
                <span className="pt-0.5 leading-relaxed">{step}</span>
              </li>
            ))}
          </ol>
        </div>
      </div>
    </div>
  );
}

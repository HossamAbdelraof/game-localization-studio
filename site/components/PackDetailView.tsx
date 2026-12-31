"use client";

import { useEffect, useRef, useState } from "react";
import Link from "next/link";
import {
  AlertCircle,
  ArrowLeft,
  ArrowRight,
  Check,
  Download,
  Eye,
  EyeOff,
  FileCode2,
  History,
  Layers,
  Lock,
  MessageSquareQuote,
  PackageCheck,
  ShieldCheck,
  Sparkles,
  Users,
} from "lucide-react";
import type { PackCharacterEntry, PackDetailResponse } from "@/lib/types";
import {
  formatBytes,
  formatDate,
  formatNumber,
  getDialectInfo,
  getDialectLabel,
  getDialectTone,
  getEngineTone,
} from "@/lib/i18n";
import { CopyButton } from "./CopyButton";
import { usePreferences } from "./PreferencesProvider";

const WIKIMEDIA_AVATAR_HOSTS = new Set([
  "upload.wikimedia.org",
  "thumb.wikimedia.org",
]);

const TRUSTED_AVATAR_HOSTS = new Set([
  "upload.wikimedia.org",
  "thumb.wikimedia.org",
  "static.wikia.nocookie.net",
  "images.wikia.com",
  "vignette.wikia.nocookie.net",
]);

function safeClientAvatarUrl(url: string | null | undefined): string | null {
  if (!url || url.length > 512) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol !== "https:") return null;
    if (parsed.username !== "" || parsed.password !== "") return null;
    if (parsed.port !== "") return null;
    if (!TRUSTED_AVATAR_HOSTS.has(parsed.hostname.toLowerCase())) return null;
    const normalized = parsed.toString();
    return normalized.length <= 512 ? normalized : null;
  } catch {
    return null;
  }
}

function getAvatarCandidates(rawUrl: string | null | undefined): string[] {
  const valid = safeClientAvatarUrl(rawUrl);
  if (!valid) return [];
  const proxyUrl = `/api/wiki/image?url=${encodeURIComponent(valid)}`;
  let host = "";
  try {
    host = new URL(valid).hostname.toLowerCase();
  } catch {
    return [];
  }
  // Wikimedia thumbnails proxy cleanly server-side (proxy first, direct fallback).
  if (WIKIMEDIA_AVATAR_HOSTS.has(host)) {
    return [proxyUrl, valid];
  }
  // Fandom/Wikia CDNs challenge server-side fetch() via Cloudflare; load direct in browser first.
  return [valid, proxyUrl];
}

function getInitials(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return "?";
  if (words.length === 1) return Array.from(words[0]).slice(0, 2).join("").toUpperCase();
  return `${Array.from(words[0])[0] ?? ""}${Array.from(words[1])[0] ?? ""}`.toUpperCase();
}

function CharacterAvatar({
  character,
  resolvedAvatarUrl,
  size = "md",
}: {
  character: PackCharacterEntry;
  resolvedAvatarUrl?: string | null;
  size?: "md" | "lg";
}) {
  const effectiveUrl = safeClientAvatarUrl(character.avatar_url) ?? safeClientAvatarUrl(resolvedAvatarUrl);
  const candidates = getAvatarCandidates(effectiveUrl);
  const candidateKey = effectiveUrl ?? "";
  const [attempt, setAttempt] = useState<{ key: string; index: number }>({
    key: candidateKey,
    index: 0,
  });
  const [loadedSrc, setLoadedSrc] = useState<string | null>(null);

  const attemptIndex = attempt.key === candidateKey ? attempt.index : 0;
  const currentSrc = candidates[attemptIndex] ?? null;
  const isLoaded = Boolean(currentSrc && loadedSrc === currentSrc);
  const tone = getDialectTone(character.dialect);
  const dims = size === "lg" ? "h-16 w-16 text-lg" : "h-11 w-11 text-sm";

  return (
    <span
      data-tone={tone}
      className={`tone-pill relative ${dims} flex shrink-0 items-center justify-center overflow-hidden rounded-2xl border border-border font-bold`}
    >
      <span aria-hidden="true">{getInitials(character.name)}</span>
      {currentSrc ? (
        <img
          key={currentSrc}
          src={currentSrc}
          alt={character.name}
          referrerPolicy="no-referrer"
          loading="lazy"
          decoding="async"
          onLoad={() => setLoadedSrc(currentSrc)}
          onError={() =>
            setAttempt((prev) => ({
              key: candidateKey,
              index: prev.key === candidateKey ? prev.index + 1 : 1,
            }))
          }
          className={`absolute inset-0 h-full w-full object-cover transition-opacity duration-300 ${
            isLoaded ? "opacity-100" : "opacity-0"
          }`}
        />
      ) : null}
    </span>
  );
}

export function PackDetailView({ data }: { data: PackDetailResponse }) {
  const { lang, dir, t } = usePreferences();
  const { pack, manifest, versions, mode } = data;
  const BackArrow = dir === "rtl" ? ArrowRight : ArrowLeft;
  const latestDownloadUrl = `/v1/packs/${encodeURIComponent(pack.pack_id)}/versions/${pack.latest_version}/archive`;
  const characters = manifest.characters ?? [];
  const files = manifest.files ?? [];
  const engineTone = getEngineTone(pack.engine);
  const dialectTone = getDialectTone(pack.dialect);

  const [selectedCharIdx, setSelectedCharIdx] = useState(0);
  const [showSource, setShowSource] = useState(false);
  const [resolvedAvatars, setResolvedAvatars] = useState<Record<string, string | null>>({});
  const requestedAvatarsRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    const gameTitle = pack.game_title;
    const queue: { key: string; name: string }[] = [];
    const queuedKeys = new Set<string>();

    for (const ch of characters) {
      if (safeClientAvatarUrl(ch.avatar_url)) continue;
      const trimmedName = ch.name.trim();
      if (!trimmedName) continue;
      const key = `${gameTitle}\0${trimmedName}`;
      if (requestedAvatarsRef.current.has(key) || queuedKeys.has(key)) continue;
      queuedKeys.add(key);
      requestedAvatarsRef.current.add(key);
      queue.push({ key, name: trimmedName });
    }

    if (queue.length === 0) return;

    const controller = new AbortController();
    let cancelled = false;
    let nextIndex = 0;
    const concurrency = Math.min(4, queue.length);

    async function worker() {
      while (!cancelled) {
        const idx = nextIndex++;
        if (idx >= queue.length) break;
        const item = queue[idx];
        try {
          const url =
            `/api/wiki/avatar?game=${encodeURIComponent(gameTitle)}` +
            `&character=${encodeURIComponent(item.name)}`;
          const res = await fetch(url, { signal: controller.signal });
          if (!res.ok) {
            if (!cancelled) {
              setResolvedAvatars((prev) => ({ ...prev, [item.key]: null }));
            }
            continue;
          }
          const json = (await res.json()) as {
            avatar_url?: string | null;
            proxy_url?: string | null;
          };
          const validAvatarUrl = safeClientAvatarUrl(json?.avatar_url);
          if (!cancelled) {
            setResolvedAvatars((prev) => ({ ...prev, [item.key]: validAvatarUrl }));
          }
        } catch {
          if (controller.signal.aborted) {
            requestedAvatarsRef.current.delete(item.key);
            break;
          }
          if (!cancelled) {
            setResolvedAvatars((prev) => ({ ...prev, [item.key]: null }));
          }
        }
      }
    }

    for (let i = 0; i < concurrency; i++) {
      void worker();
    }

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [pack.game_title, characters]);

  const activeCharacter = characters[selectedCharIdx] ?? characters[0] ?? null;
  const activeSamples = activeCharacter?.dialogue_samples ?? [];
  const activeDialectInfo = getDialectInfo(activeCharacter?.dialect);

  return (
    <div className="mx-auto max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
      <Link
        href="/library"
        className="inline-flex items-center gap-2 text-sm font-medium text-muted transition hover:text-ink"
      >
        <BackArrow className="h-4 w-4" />
        <span>{t.detail.backToLibrary}</span>
      </Link>

      {mode === "demo" ? (
        <div className="mt-5 flex items-start gap-3 rounded-2xl border border-warn/35 bg-warn/10 px-4 py-3 text-xs text-warn sm:text-sm">
          <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
          <span>{t.library.demoBannerText}</span>
        </div>
      ) : null}

      {/* Header */}
      <div className="card-surface mt-5 rounded-3xl p-6 sm:p-8">
        <div className="flex flex-col justify-between gap-6 lg:flex-row lg:items-start">
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <span
                data-tone={engineTone}
                className="tone-pill inline-flex items-center gap-1 rounded-full px-3 py-1 text-xs font-semibold"
              >
                <Layers className="h-3.5 w-3.5" />
                <bdi dir="auto">{pack.engine || t.pack.unknownEngine}</bdi>
              </span>
              <span
                data-tone={dialectTone}
                className="tone-pill inline-flex items-center rounded-full px-3 py-1 text-xs font-semibold"
              >
                {getDialectLabel(pack.dialect, lang)}
              </span>
              <span className="font-mono-data rounded-full border border-border bg-surface-2 px-3 py-1 text-xs font-medium text-ink-soft">
                <bdi dir="ltr">
                  {pack.locale} · v{pack.latest_version}
                </bdi>
              </span>
              <span className="inline-flex items-center gap-1 rounded-full border border-ok/35 bg-ok/15 px-2.5 py-1 text-xs font-semibold text-ok">
                <ShieldCheck className="h-3.5 w-3.5" />
                {t.security.badge}
              </span>
              {pack.featured ? (
                <span className="inline-flex items-center gap-1 rounded-full border border-accent/30 bg-accent/15 px-2.5 py-1 text-xs font-semibold text-accent">
                  <Sparkles className="h-3.5 w-3.5" />
                  {t.pack.featuredBadge}
                </span>
              ) : null}
            </div>

            <h1 className="mt-4 text-3xl font-extrabold tracking-tight text-ink sm:text-4xl">
              <bdi dir="auto">{pack.game_title}</bdi>
            </h1>

            {pack.description ? (
              <p className="mt-3 max-w-3xl text-sm leading-relaxed text-ink-soft sm:text-base">
                {pack.description}
              </p>
            ) : null}

            {pack.tags.length > 0 ? (
              <div className="mt-4 flex flex-wrap gap-2">
                {pack.tags.map((tag) => (
                  <span
                    key={tag}
                    className="rounded-lg border border-border bg-bg-elev px-2.5 py-1 text-xs text-muted"
                  >
                    <bdi dir="ltr">#{tag}</bdi>
                  </span>
                ))}
              </div>
            ) : null}
          </div>

          <div className="flex w-full shrink-0 flex-col gap-3 lg:w-80">
            <a href={latestDownloadUrl} className="btn-primary w-full px-5 py-3.5 text-sm">
              <Download className="h-4 w-4" />
              <span>{t.detail.downloadLatest}</span>
            </a>

            <div className="grid grid-cols-3 gap-2 rounded-2xl border border-border bg-bg-elev p-3 text-center text-xs">
              <div>
                <div className="font-mono-data text-base font-bold text-ink">
                  <bdi dir="ltr">{formatBytes(pack.archive_bytes, lang)}</bdi>
                </div>
                <div className="text-[11px] text-muted">{t.pack.size}</div>
              </div>
              <div className="border-x border-border">
                <div className="font-mono-data text-base font-bold text-ink">
                  <bdi dir="ltr">{formatNumber(pack.file_count, lang)}</bdi>
                </div>
                <div className="text-[11px] text-muted">{t.pack.files}</div>
              </div>
              <div>
                <div className="font-mono-data text-base font-bold text-accent">
                  <bdi dir="ltr">{formatNumber(pack.download_count, lang)}</bdi>
                </div>
                <div className="text-[11px] text-muted">{t.pack.downloads}</div>
              </div>
            </div>

            <div className="rounded-2xl border border-border bg-bg-elev p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-[11px] font-medium text-muted">
                  {t.detail.checksumTitle}
                </span>
                <CopyButton
                  value={pack.sha256}
                  label={t.downloads.copy}
                  copiedLabel={t.downloads.copied}
                  size="xs"
                />
              </div>
              <code className="font-mono-data mt-2 block break-all text-[11px] text-ink-soft">
                <bdi dir="ltr">{pack.sha256}</bdi>
              </code>
            </div>
          </div>
        </div>
      </div>

      {/* Security Verified */}
      <div className="card-surface mt-6 rounded-2xl border border-ok/30 bg-ok/5 p-6">
        <div className="flex flex-col items-start justify-between gap-3 sm:flex-row sm:items-center">
          <div>
            <h2 className="flex items-center gap-2 text-lg font-bold text-ok">
              <ShieldCheck className="h-5 w-5" />
              <span>{t.security.badge}</span>
            </h2>
            <p className="mt-1 text-xs text-ink-soft sm:text-sm">
              {t.security.studioOnlyNote}
            </p>
          </div>
          <span className="inline-flex shrink-0 items-center gap-1.5 rounded-full border border-ok/30 bg-surface px-3 py-1 text-xs font-semibold text-ok">
            <Lock className="h-3.5 w-3.5" />
            <span>{t.security.items[0]?.title}</span>
          </span>
        </div>

        <div className="mt-4 grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
          {t.security.items.map((item) => (
            <div
              key={item.title}
              className="rounded-xl border border-border bg-surface/90 p-3.5"
            >
              <div className="flex items-center gap-2 text-xs font-bold text-ink">
                <Check className="h-3.5 w-3.5 shrink-0 text-ok" />
                <span>{item.title}</span>
              </div>
              <p className="mt-1 text-[11px] leading-relaxed text-muted">
                {item.desc}
              </p>
            </div>
          ))}
        </div>
      </div>

      {/* Interactive Character Dialogue Review */}
      <div className="card-surface mt-6 rounded-2xl p-6">
        <div className="flex flex-col items-start justify-between gap-3 sm:flex-row sm:items-center">
          <div>
            <h2 className="flex items-center gap-2 text-lg font-bold text-ink">
              <Users className="h-5 w-5 text-accent" />
              <span>{t.detail.charactersTitle}</span>
            </h2>
            <p className="mt-1 text-xs text-muted sm:text-sm">
              {t.detail.charactersSubtitle}
            </p>
          </div>
          <span className="font-mono-data rounded-full bg-surface-2 px-3 py-1 text-xs font-medium text-muted">
            <bdi dir="ltr">{characters.length}</bdi> {t.pack.characters}
          </span>
        </div>

        {characters.length > 0 && activeCharacter ? (
          <div className="mt-5 grid gap-5 lg:grid-cols-12">
            {/* Character selector cards */}
            <div className="space-y-2.5 lg:col-span-4">
              {characters.map((ch, idx) => {
                const isSelected = idx === selectedCharIdx;
                const sampleCount = ch.dialogue_samples?.length ?? 0;
                return (
                  <button
                    key={`${ch.name}-${idx}`}
                    type="button"
                    onClick={() => setSelectedCharIdx(idx)}
                    className={`flex w-full cursor-pointer items-center gap-3 rounded-2xl border p-3 text-start transition ${
                      isSelected
                        ? "border-accent bg-accent/10 shadow-[0_10px_26px_-14px_rgba(79,140,255,0.55)]"
                        : "border-border bg-bg-elev hover:border-border-strong hover:bg-surface-hover"
                    }`}
                    aria-pressed={isSelected}
                  >
                    <CharacterAvatar
                      character={ch}
                      resolvedAvatarUrl={resolvedAvatars[`${pack.game_title}\0${ch.name.trim()}`] ?? null}
                      size="md"
                    />
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center justify-between gap-2">
                        <span className="truncate text-sm font-bold text-ink">
                          <bdi dir="auto">{ch.name}</bdi>
                        </span>
                        {sampleCount > 0 ? (
                          <span className="font-mono-data shrink-0 rounded-md bg-surface-2 px-1.5 py-0.5 text-[10px] font-semibold text-muted">
                            <bdi dir="ltr">{sampleCount}</bdi>
                          </span>
                        ) : null}
                      </div>
                      <div className="mt-1 flex flex-wrap items-center gap-1.5">
                        <span
                          data-tone={getDialectTone(ch.dialect)}
                          className="tone-pill inline-flex rounded-full px-2 py-0.5 text-[10px] font-semibold"
                        >
                          {getDialectLabel(ch.dialect, lang)}
                        </span>
                        {ch.group ? (
                          <span className="truncate rounded bg-surface-2 px-1.5 py-0.5 text-[10px] text-ink-soft">
                            <bdi dir="auto">{ch.group}</bdi>
                          </span>
                        ) : null}
                      </div>
                    </div>
                  </button>
                );
              })}
            </div>

            {/* Selected character profile & dialogue review */}
            <div className="rounded-2xl border border-border bg-bg-elev p-5 lg:col-span-8">
              <div className="flex flex-col gap-4 border-b border-border pb-4 sm:flex-row sm:items-center sm:justify-between">
                <div className="flex items-center gap-4">
                  <CharacterAvatar
                    character={activeCharacter}
                    resolvedAvatarUrl={
                      resolvedAvatars[`${pack.game_title}\0${activeCharacter.name.trim()}`] ?? null
                    }
                    size="lg"
                  />
                  <div className="min-w-0">
                    <h3 className="text-xl font-extrabold text-ink">
                      <bdi dir="auto">{activeCharacter.name}</bdi>
                    </h3>
                    <div className="mt-1.5 flex flex-wrap items-center gap-2">
                      <span
                        data-tone={getDialectTone(activeCharacter.dialect)}
                        className="tone-pill inline-flex rounded-full px-2.5 py-0.5 text-xs font-semibold"
                      >
                        {getDialectLabel(activeCharacter.dialect, lang)}
                      </span>
                      {activeCharacter.group ? (
                        <span className="rounded-lg border border-border bg-surface px-2 py-0.5 text-xs text-ink-soft">
                          <bdi dir="auto">{activeCharacter.group}</bdi>
                        </span>
                      ) : null}
                    </div>
                    {activeCharacter.notes ? (
                      <p className="mt-2 text-xs leading-relaxed text-muted sm:text-sm">
                        {activeCharacter.notes}
                      </p>
                    ) : null}
                  </div>
                </div>

                {activeSamples.some((s) => Boolean(s.source)) ? (
                  <button
                    type="button"
                    onClick={() => setShowSource((prev) => !prev)}
                    className={`inline-flex shrink-0 cursor-pointer items-center gap-2 rounded-xl border px-3.5 py-2 text-xs font-semibold transition ${
                      showSource
                        ? "border-accent bg-accent/15 text-accent"
                        : "border-border bg-surface text-ink-soft hover:border-border-strong hover:text-ink"
                    }`}
                    aria-pressed={showSource}
                  >
                    {showSource ? (
                      <EyeOff className="h-4 w-4" />
                    ) : (
                      <Eye className="h-4 w-4" />
                    )}
                    <span>{showSource ? t.detail.hideSource : t.detail.showSource}</span>
                  </button>
                ) : null}
              </div>

              {activeSamples.length > 0 ? (
                <div className="mt-4">
                  <div className="mb-3 flex items-center justify-between text-xs font-semibold text-muted">
                    <span className="inline-flex items-center gap-1.5">
                      <MessageSquareQuote className="h-4 w-4 text-accent" />
                      <span>{t.detail.dialogueSamplesTitle}</span>
                    </span>
                    <span className="font-mono-data">
                      <bdi dir="ltr">{activeSamples.length}</bdi> {t.detail.sampleCount}
                    </span>
                  </div>

                  <div className="space-y-3">
                    {activeSamples.map((sample, sIdx) => (
                      <div
                        key={`${selectedCharIdx}-${sIdx}`}
                        className="rounded-2xl border border-border bg-surface p-4"
                      >
                        <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                          <span className="font-semibold text-accent">
                            {t.detail.translatedLabel}
                          </span>
                          {sample.scene ? (
                            <span className="rounded-md border border-border bg-bg-elev px-2 py-0.5 text-muted">
                              {t.detail.sceneLabel}: <bdi dir="auto">{sample.scene}</bdi>
                            </span>
                          ) : null}
                        </div>

                        <p
                          dir="rtl"
                          className="font-amiri mt-2 text-lg leading-relaxed text-ink sm:text-xl"
                          style={{ textAlign: "right" }}
                        >
                          «{sample.translated}»
                        </p>

                        {showSource && sample.source ? (
                          <div className="mt-3 rounded-xl border border-border/80 bg-bg-elev px-3.5 py-2.5">
                            <div className="text-[10px] font-semibold uppercase tracking-wide text-muted">
                              {t.detail.originalLabel}
                            </div>
                            <p
                              dir="ltr"
                              className="mt-1 text-xs leading-relaxed text-ink-soft sm:text-sm"
                              style={{ textAlign: "left" }}
                            >
                              “{sample.source}”
                            </p>
                          </div>
                        ) : null}
                      </div>
                    ))}
                  </div>
                </div>
              ) : (
                <div className="mt-4 rounded-2xl border border-dashed border-border-strong bg-surface/60 p-6 text-center">
                  <MessageSquareQuote className="mx-auto h-6 w-6 text-muted" />
                  <p className="mt-2 text-sm font-semibold text-ink">
                    {t.detail.dialogueSamplesEmpty}
                  </p>
                  <p className="mt-1 text-xs text-muted">
                    {t.detail.dialogueSamplesEmptyHint}
                  </p>
                  {activeDialectInfo ? (
                    <div className="mx-auto mt-4 max-w-md rounded-xl border border-border bg-bg-elev p-3.5">
                      <p
                        dir="rtl"
                        className="font-amiri text-base text-ink"
                        style={{ textAlign: "center" }}
                      >
                        «{activeDialectInfo.sampleAr}»
                      </p>
                      <p className="mt-1 text-[11px] text-muted">
                        {lang === "ar"
                          ? activeDialectInfo.rolesAr
                          : activeDialectInfo.rolesEn}
                      </p>
                    </div>
                  ) : null}
                </div>
              )}
            </div>
          </div>
        ) : (
          <p className="mt-3 text-sm text-muted">{t.detail.charactersEmpty}</p>
        )}
      </div>

      {/* Metadata + Install Guide */}
      <div className="mt-6 grid gap-6 lg:grid-cols-12">
        <div className="card-surface rounded-2xl p-6 lg:col-span-7">
          <h2 className="flex items-center gap-2 text-lg font-bold text-ink">
            <PackageCheck className="h-5 w-5 text-ok" />
            <span>{t.detail.installGuideTitle}</span>
          </h2>
          <ol className="mt-4 space-y-3 text-sm text-ink-soft">
            {t.detail.installSteps.map((step, idx) => (
              <li key={step} className="flex items-start gap-3">
                <span className="font-mono-data flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-accent/15 text-xs font-bold text-accent">
                  <bdi dir="ltr">{idx + 1}</bdi>
                </span>
                <span className="pt-0.5 leading-relaxed">{step}</span>
              </li>
            ))}
          </ol>
          <div className="mt-5 flex flex-wrap gap-2">
            <Link href="/#downloads" className="btn-secondary px-4 py-2 text-xs">
              <Download className="h-3.5 w-3.5" />
              <span>{t.downloads.installer.cta}</span>
            </Link>
          </div>
        </div>

        <div className="card-surface rounded-2xl p-6 lg:col-span-5">
          <h2 className="flex items-center gap-2 text-lg font-bold text-ink">
            <ShieldCheck className="h-5 w-5 text-accent" />
            <span>{t.detail.metadataTitle}</span>
          </h2>
          <dl className="mt-4 space-y-2.5 text-sm">
            {[
              [t.detail.packId, pack.pack_id, true],
              [t.detail.gameId, pack.game_id, true],
              [t.detail.engine, pack.engine || t.pack.unknownEngine, false],
              [t.detail.locale, pack.locale, true],
              [t.detail.dialect, getDialectLabel(pack.dialect, lang), false],
              [t.detail.release, pack.release || `v${pack.latest_version}`, true],
              [t.detail.gameBuild, pack.game_build || "—", true],
              [t.detail.author, pack.author_name || "—", false],
              [t.pack.updated, formatDate(pack.updated_at, lang), false],
            ].map(([label, val, mono]) => (
              <div
                key={String(label)}
                className="flex items-center justify-between gap-4 border-b border-border/60 pb-2 last:border-b-0 last:pb-0"
              >
                <dt className="text-muted">{label}</dt>
                <dd
                  className={`truncate font-medium text-ink ${
                    mono ? "font-mono-data text-xs" : ""
                  }`}
                >
                  <bdi dir={mono ? "ltr" : "auto"}>{val}</bdi>
                </dd>
              </div>
            ))}
          </dl>
        </div>
      </div>

      {/* Files & Binary Patches */}
      <div className="card-surface mt-6 rounded-2xl p-6">
        <div className="flex items-center justify-between gap-2">
          <h2 className="flex items-center gap-2 text-lg font-bold text-ink">
            <FileCode2 className="h-5 w-5 text-ok" />
            <span>{t.detail.filesTitle}</span>
          </h2>
          <span className="font-mono-data rounded-full bg-surface-2 px-2.5 py-0.5 text-xs text-muted">
            <bdi dir="ltr">{files.length}</bdi>
          </span>
        </div>

        <div className="mt-4 overflow-x-auto">
          <table className="w-full min-w-[680px] border-collapse text-sm">
            <thead>
              <tr className="border-b border-border text-xs text-muted">
                <th className="py-2.5 pe-4 text-start font-semibold">
                  {t.detail.filesPath}
                </th>
                <th className="px-4 py-2.5 text-start font-semibold">
                  {t.detail.filesType}
                </th>
                <th className="px-4 py-2.5 text-start font-semibold">
                  {t.detail.filesSize}
                </th>
                <th className="py-2.5 ps-4 text-start font-semibold">
                  {t.detail.filesHash}
                </th>
              </tr>
            </thead>
            <tbody>
              {files.map((file) => {
                const isPatch = Boolean(file.patch);
                return (
                  <tr
                    key={file.path}
                    className="border-b border-border/60 last:border-b-0"
                  >
                    <td className="font-mono-data py-3 pe-4 text-xs text-ink">
                      <bdi dir="ltr">{file.path}</bdi>
                    </td>
                    <td className="px-4 py-3">
                      <span
                        className={`inline-flex rounded-full px-2.5 py-0.5 text-[11px] font-semibold ${
                          isPatch
                            ? "border border-info/30 bg-info/15 text-info"
                            : "border border-ok/30 bg-ok/15 text-ok"
                        }`}
                      >
                        {isPatch ? t.detail.typePatch : t.detail.typeNew}
                      </span>
                    </td>
                    <td className="font-mono-data px-4 py-3 text-xs text-ink-soft">
                      <bdi dir="ltr">
                        {formatBytes(file.size, lang)}
                        {file.patch
                          ? ` → ${formatBytes(file.patch.result_size, lang)}`
                          : ""}
                      </bdi>
                    </td>
                    <td className="font-mono-data py-3 ps-4 text-[11px] text-muted">
                      <bdi dir="ltr">{file.sha256.slice(0, 16)}…</bdi>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>

      {/* Version History */}
      <div className="card-surface mt-6 rounded-2xl p-6">
        <h2 className="flex items-center gap-2 text-lg font-bold text-ink">
          <History className="h-5 w-5 text-info" />
          <span>{t.detail.versionsTitle}</span>
        </h2>

        <div className="mt-4 overflow-x-auto">
          <table className="w-full min-w-[680px] border-collapse text-sm">
            <thead>
              <tr className="border-b border-border text-xs text-muted">
                <th className="py-2.5 pe-4 text-start font-semibold">
                  {t.detail.versionsVersion}
                </th>
                <th className="px-4 py-2.5 text-start font-semibold">
                  {t.detail.versionsRelease}
                </th>
                <th className="px-4 py-2.5 text-start font-semibold">
                  {t.detail.versionsBuild}
                </th>
                <th className="px-4 py-2.5 text-start font-semibold">
                  {t.detail.versionsSize}
                </th>
                <th className="px-4 py-2.5 text-start font-semibold">
                  {t.detail.versionsDownloads}
                </th>
                <th className="px-4 py-2.5 text-start font-semibold">
                  {t.detail.versionsDate}
                </th>
                <th className="py-2.5 ps-4 text-end font-semibold">
                  {t.detail.versionsAction}
                </th>
              </tr>
            </thead>
            <tbody>
              {versions.map((ver) => (
                <tr
                  key={ver.version}
                  className="border-b border-border/60 last:border-b-0"
                >
                  <td className="font-mono-data py-3 pe-4 font-bold text-ink">
                    <bdi dir="ltr">v{ver.version}</bdi>
                  </td>
                  <td className="font-mono-data px-4 py-3 text-xs text-ink-soft">
                    <bdi dir="ltr">{ver.release || "—"}</bdi>
                  </td>
                  <td className="font-mono-data px-4 py-3 text-xs text-muted">
                    <bdi dir="ltr">{ver.game_build || "—"}</bdi>
                  </td>
                  <td className="font-mono-data px-4 py-3 text-xs text-ink-soft">
                    <bdi dir="ltr">{formatBytes(ver.archive_bytes, lang)}</bdi>
                  </td>
                  <td className="font-mono-data px-4 py-3 text-xs text-ink-soft">
                    <bdi dir="ltr">{formatNumber(ver.download_count, lang)}</bdi>
                  </td>
                  <td className="px-4 py-3 text-xs text-muted">
                    {formatDate(ver.published_at, lang)}
                  </td>
                  <td className="py-3 ps-4 text-end">
                    <a
                      href={ver.download_url}
                      className="btn-secondary px-3 py-1.5 text-xs"
                    >
                      <Download className="h-3.5 w-3.5" />
                      <span>{t.detail.download}</span>
                    </a>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}

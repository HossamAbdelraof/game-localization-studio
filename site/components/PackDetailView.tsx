"use client";

import Link from "next/link";
import {
  AlertCircle,
  ArrowLeft,
  ArrowRight,
  Download,
  FileCode2,
  History,
  Layers,
  PackageCheck,
  ShieldCheck,
  Sparkles,
  Users,
} from "lucide-react";
import type { PackDetailResponse } from "@/lib/types";
import {
  formatBytes,
  formatDate,
  formatNumber,
  getDialectLabel,
  getDialectTone,
  getEngineTone,
} from "@/lib/i18n";
import { CopyButton } from "./CopyButton";
import { usePreferences } from "./PreferencesProvider";

export function PackDetailView({ data }: { data: PackDetailResponse }) {
  const { lang, dir, t } = usePreferences();
  const { pack, manifest, versions, mode } = data;
  const BackArrow = dir === "rtl" ? ArrowRight : ArrowLeft;
  const latestDownloadUrl = `/v1/packs/${encodeURIComponent(pack.pack_id)}/versions/${pack.latest_version}/archive`;
  const characters = manifest.characters ?? [];
  const files = manifest.files ?? [];
  const engineTone = getEngineTone(pack.engine);
  const dialectTone = getDialectTone(pack.dialect);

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
                    #{tag}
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

      {/* Characters */}
      <div className="card-surface mt-6 rounded-2xl p-6">
        <div className="flex items-center justify-between gap-2">
          <h2 className="flex items-center gap-2 text-lg font-bold text-ink">
            <Users className="h-5 w-5 text-accent" />
            <span>{t.detail.charactersTitle}</span>
          </h2>
          <span className="font-mono-data rounded-full bg-surface-2 px-2.5 py-0.5 text-xs text-muted">
            <bdi dir="ltr">{characters.length}</bdi>
          </span>
        </div>

        {characters.length > 0 ? (
          <div className="mt-4 overflow-x-auto">
            <table className="w-full min-w-[540px] border-collapse text-sm">
              <thead>
                <tr className="border-b border-border text-xs text-muted">
                  <th className="py-2.5 pe-4 text-start font-semibold">
                    {t.detail.characterName}
                  </th>
                  <th className="px-4 py-2.5 text-start font-semibold">
                    {t.detail.characterDialect}
                  </th>
                  <th className="py-2.5 ps-4 text-start font-semibold">
                    {t.detail.characterRole}
                  </th>
                </tr>
              </thead>
              <tbody>
                {characters.map((ch, idx) => (
                  <tr
                    key={`${ch.name}-${idx}`}
                    className="border-b border-border/60 last:border-b-0"
                  >
                    <td className="py-3 pe-4 font-semibold text-ink">
                      <bdi dir="auto">{ch.name}</bdi>
                    </td>
                    <td className="px-4 py-3">
                      <span
                        data-tone={getDialectTone(ch.dialect)}
                        className="tone-pill inline-flex rounded-full px-2.5 py-0.5 text-xs font-semibold"
                      >
                        {getDialectLabel(ch.dialect, lang)}
                      </span>
                    </td>
                    <td className="py-3 ps-4 text-muted">
                      {ch.group ? (
                        <span className="me-2 rounded bg-surface-2 px-1.5 py-0.5 text-[11px] text-ink-soft">
                          <bdi dir="auto">{ch.group}</bdi>
                        </span>
                      ) : null}
                      <span>{ch.notes || "—"}</span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <p className="mt-3 text-sm text-muted">{t.detail.charactersEmpty}</p>
        )}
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

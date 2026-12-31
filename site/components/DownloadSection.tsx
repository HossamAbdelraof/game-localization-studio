"use client";

import {
  AlertTriangle,
  CheckCircle2,
  Download,
  ExternalLink,
  FileCheck2,
  Monitor,
  PackageOpen,
  Wrench,
} from "lucide-react";
import type { LatestReleaseInfo, ReleaseAsset } from "@/lib/types";
import { formatBytes, formatDate, formatNumber } from "@/lib/i18n";
import { CopyButton } from "./CopyButton";
import { usePreferences } from "./PreferencesProvider";

function AssetCard({
  kind,
  asset,
  release,
}: {
  kind: "studio" | "installer";
  asset: ReleaseAsset;
  release: LatestReleaseInfo;
}) {
  const { lang, t } = usePreferences();
  const copy = kind === "studio" ? t.downloads.studio : t.downloads.installer;
  const Icon = kind === "studio" ? Wrench : PackageOpen;
  const isPrimary = kind === "installer";

  return (
    <div
      className={`card-surface relative flex h-full flex-col overflow-hidden rounded-2xl p-6 sm:p-7 ${
        isPrimary ? "border-accent/45" : ""
      }`}
    >
      <div
        className={`pointer-events-none absolute -top-24 h-48 w-48 rounded-full blur-3xl ${
          isPrimary ? "end-[-3rem] bg-accent/20" : "start-[-3rem] bg-ok/15"
        }`}
      />

      <div className="relative flex items-start justify-between gap-4">
        <div className="flex items-center gap-3.5">
          <div
            className={`flex h-12 w-12 shrink-0 items-center justify-center rounded-2xl border ${
              isPrimary
                ? "border-accent/35 bg-accent/15 text-accent"
                : "border-ok/35 bg-ok/15 text-ok"
            }`}
          >
            <Icon className="h-6 w-6" />
          </div>
          <div>
            <h3 className="text-xl font-bold text-ink">{copy.name}</h3>
            <p className="text-sm text-muted">{copy.role}</p>
          </div>
        </div>
        <span className="font-mono-data shrink-0 rounded-full border border-border-strong bg-surface-2 px-2.5 py-1 text-xs font-medium text-ink-soft">
          <bdi dir="ltr">{release.tag_name}</bdi>
        </span>
      </div>

      <div className="relative mt-5 flex flex-wrap items-center gap-x-5 gap-y-2 rounded-xl border border-border bg-bg-elev px-4 py-3 text-xs text-muted">
        <div>
          <span className="block text-[11px]">{t.downloads.size}</span>
          <span className="font-mono-data font-semibold text-ink">
            <bdi dir="ltr">
              {asset.size ? formatBytes(asset.size, lang) : "—"}
            </bdi>
          </span>
        </div>
        <div className="h-6 w-px bg-border" />
        <div>
          <span className="block text-[11px]">{t.downloads.downloads}</span>
          <span className="font-mono-data font-semibold text-ink">
            <bdi dir="ltr">
              {asset.download_count !== null
                ? formatNumber(asset.download_count, lang)
                : "—"}
            </bdi>
          </span>
        </div>
        <div className="h-6 w-px bg-border" />
        <div>
          <span className="block text-[11px]">{t.downloads.published}</span>
          <span className="font-semibold text-ink">
            {formatDate(release.published_at, lang)}
          </span>
        </div>
      </div>

      <ul className="relative mt-5 space-y-2.5 text-sm text-ink-soft">
        {copy.highlights.map((item) => (
          <li key={item} className="flex items-start gap-2.5">
            <CheckCircle2
              className={`mt-0.5 h-4 w-4 shrink-0 ${
                isPrimary ? "text-accent" : "text-ok"
              }`}
            />
            <span>{item}</span>
          </li>
        ))}
      </ul>

      <div className="relative mt-auto pt-6">
        <a
          href={asset.download_url}
          className={`w-full px-5 py-3 text-sm ${
            isPrimary ? "btn-primary" : "btn-secondary"
          }`}
        >
          <Download className="h-4 w-4 shrink-0" />
          <span>{copy.cta}</span>
          <span className="font-mono-data text-xs opacity-80">
            <bdi dir="ltr">({copy.file})</bdi>
          </span>
        </a>

        {asset.sha256 ? (
          <div className="mt-3 flex items-center justify-between gap-2 rounded-xl border border-border bg-bg-elev px-3 py-2">
            <div className="min-w-0">
              <span className="block text-[10px] font-medium uppercase tracking-wide text-muted">
                {t.downloads.checksum}
              </span>
              <code className="font-mono-data block truncate text-[11px] text-ink-soft">
                <bdi dir="ltr">{asset.sha256}</bdi>
              </code>
            </div>
            <CopyButton
              value={asset.sha256}
              label={t.downloads.copy}
              copiedLabel={t.downloads.copied}
              size="xs"
            />
          </div>
        ) : null}
      </div>
    </div>
  );
}

export function DownloadSection({ release }: { release: LatestReleaseInfo }) {
  const { t } = usePreferences();

  return (
    <section
      id="downloads"
      className="mx-auto max-w-7xl scroll-mt-20 px-4 py-20 sm:px-6 lg:px-8"
    >
      <div className="mx-auto max-w-3xl text-center">
        <span className="inline-flex items-center gap-2 rounded-full border border-accent/30 bg-accent/10 px-3 py-1 text-xs font-semibold text-accent">
          <Monitor className="h-3.5 w-3.5" />
          {t.downloads.eyebrow}
        </span>
        <h2
          className="mt-4 text-3xl font-bold tracking-tight text-ink sm:text-4xl"
          style={{ textAlign: "center" }}
        >
          {t.downloads.title}
        </h2>
        <p
          className="mt-3 text-base leading-relaxed text-muted"
          style={{ textAlign: "center" }}
        >
          {t.downloads.subtitle}
        </p>
      </div>

      {release.fallback ? (
        <div className="mx-auto mt-6 max-w-2xl rounded-xl border border-warn/30 bg-warn/10 px-4 py-3 text-center text-xs text-warn">
          {t.downloads.fallbackNote}
        </div>
      ) : null}

      <div className="mt-10 grid gap-6 lg:grid-cols-2">
        <AssetCard kind="installer" asset={release.assets.installer} release={release} />
        <AssetCard kind="studio" asset={release.assets.lab} release={release} />
      </div>

      <div className="mt-6 grid gap-4 md:grid-cols-2">
        <div className="card-surface flex items-start gap-3.5 rounded-2xl p-4 sm:p-5">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-warn/15 text-warn">
            <AlertTriangle className="h-5 w-5" />
          </div>
          <div className="text-xs leading-relaxed sm:text-sm">
            <h3 className="font-semibold text-ink">
              {t.downloads.smartScreenTitle}
            </h3>
            <p className="mt-1 text-muted">{t.downloads.smartScreenText}</p>
          </div>
        </div>

        <div className="card-surface flex flex-col justify-between gap-3 rounded-2xl p-4 sm:flex-row sm:items-center sm:p-5">
          <div className="flex items-start gap-3.5">
            <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-info/15 text-info">
              <FileCheck2 className="h-5 w-5" />
            </div>
            <div className="text-xs leading-relaxed sm:text-sm">
              <h3 className="font-semibold text-ink">
                {t.downloads.requirementsTitle}
              </h3>
              <p className="mt-1 text-muted">{t.downloads.requirementsText}</p>
            </div>
          </div>

          <div className="flex shrink-0 flex-wrap gap-2">
            <a
              href={release.assets.checksums.download_url}
              className="btn-secondary px-3 py-1.5 text-xs"
            >
              <bdi dir="ltr">{t.downloads.checksumFile}</bdi>
            </a>
            <a
              href={release.html_url}
              target="_blank"
              rel="noreferrer"
              className="btn-secondary px-3 py-1.5 text-xs"
            >
              <span>{t.downloads.releaseNotes}</span>
              <ExternalLink className="h-3.5 w-3.5" />
            </a>
          </div>
        </div>
      </div>
    </section>
  );
}

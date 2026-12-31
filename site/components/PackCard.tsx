"use client";

import Link from "next/link";
import {
  ArrowLeft,
  ArrowRight,
  Download,
  FileCode2,
  Layers,
  Sparkles,
  Users,
} from "lucide-react";
import type { WebPackItem } from "@/lib/types";
import {
  formatBytes,
  formatNumber,
  getDialectLabel,
  getDialectTone,
  getEngineTone,
} from "@/lib/i18n";
import { usePreferences } from "./PreferencesProvider";

export function PackCard({
  pack,
  isDemo = false,
}: {
  pack: WebPackItem;
  isDemo?: boolean;
}) {
  const { lang, dir, t } = usePreferences();
  const dialectTone = getDialectTone(pack.dialect);
  const engineTone = getEngineTone(pack.engine);
  const downloadHref = `/v1/packs/${encodeURIComponent(pack.pack_id)}/versions/${pack.latest_version}/archive`;
  const detailHref = `/library/${encodeURIComponent(pack.pack_id)}`;
  const ArrowIcon = dir === "rtl" ? ArrowLeft : ArrowRight;

  return (
    <article className="card-interactive flex h-full flex-col rounded-2xl p-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          <span
            data-tone={engineTone}
            className="tone-pill inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] font-semibold"
          >
            <Layers className="h-3 w-3" />
            <bdi dir="auto">{pack.engine || t.pack.unknownEngine}</bdi>
          </span>
          <span
            data-tone={dialectTone}
            className="tone-pill inline-flex items-center rounded-full px-2.5 py-0.5 text-[11px] font-semibold"
          >
            {getDialectLabel(pack.dialect, lang)}
          </span>
          {pack.featured ? (
            <span className="inline-flex items-center gap-1 rounded-full border border-accent/30 bg-accent/15 px-2 py-0.5 text-[11px] font-semibold text-accent">
              <Sparkles className="h-3 w-3" />
              {t.pack.featuredBadge}
            </span>
          ) : null}
          {isDemo ? (
            <span className="rounded-full border border-warn/30 bg-warn/15 px-2 py-0.5 text-[11px] font-medium text-warn">
              {t.pack.demoBadge}
            </span>
          ) : null}
        </div>

        <span className="font-mono-data rounded-md border border-border bg-surface-2 px-2 py-0.5 text-[11px] text-ink-soft">
          <bdi dir="ltr">
            {pack.locale} · v{pack.latest_version}
          </bdi>
        </span>
      </div>

      <div className="mt-4">
        <Link href={detailHref} className="group block">
          <h3 className="text-lg font-bold leading-snug text-ink transition group-hover:text-accent">
            <bdi dir="auto">{pack.game_title}</bdi>
          </h3>
        </Link>
        {pack.description ? (
          <p className="mt-2 line-clamp-2 text-sm leading-relaxed text-muted">
            {pack.description}
          </p>
        ) : null}
      </div>

      {pack.tags && pack.tags.length > 0 ? (
        <div className="mt-3 flex flex-wrap gap-1.5">
          {pack.tags.slice(0, 3).map((tag) => (
            <span
              key={tag}
              className="rounded-md bg-bg-elev px-2 py-0.5 text-[11px] text-muted"
            >
              #{tag}
            </span>
          ))}
        </div>
      ) : null}

      <div className="mt-auto pt-5">
        <div className="grid grid-cols-3 gap-2 rounded-xl border border-border/80 bg-bg-elev px-3 py-2.5 text-center text-xs">
          <div className="flex flex-col items-center gap-0.5">
            <span className="inline-flex items-center gap-1 text-muted">
              <FileCode2 className="h-3.5 w-3.5" />
              <span className="tabular-nums font-semibold text-ink">
                <bdi dir="ltr">{formatNumber(pack.file_count, lang)}</bdi>
              </span>
            </span>
            <span className="text-[11px] text-muted">{t.pack.files}</span>
          </div>
          <div className="flex flex-col items-center gap-0.5 border-x border-border/70">
            <span className="inline-flex items-center gap-1 text-muted">
              <Users className="h-3.5 w-3.5" />
              <span className="tabular-nums font-semibold text-ink">
                <bdi dir="ltr">{formatNumber(pack.character_count, lang)}</bdi>
              </span>
            </span>
            <span className="text-[11px] text-muted">{t.pack.characters}</span>
          </div>
          <div className="flex flex-col items-center gap-0.5">
            <span className="inline-flex items-center gap-1 text-muted">
              <Download className="h-3.5 w-3.5" />
              <span className="tabular-nums font-semibold text-ink">
                <bdi dir="ltr">{formatNumber(pack.download_count, lang)}</bdi>
              </span>
            </span>
            <span className="text-[11px] text-muted">{t.pack.downloads}</span>
          </div>
        </div>

        <div className="mt-3 flex items-center justify-between gap-2 text-xs text-muted">
          <span className="tabular-nums">
            <bdi dir="ltr">{formatBytes(pack.archive_bytes, lang)}</bdi>
          </span>
          {pack.author_name ? (
            <span className="truncate">
              {t.pack.author} <bdi dir="auto">{pack.author_name}</bdi>
            </span>
          ) : null}
        </div>

        <div className="mt-3 flex items-center gap-2">
          <a
            href={downloadHref}
            className="btn-primary flex-1 px-3 py-2 text-xs sm:text-sm"
          >
            <Download className="h-4 w-4 shrink-0" />
            <span className="truncate">{t.pack.downloadZip}</span>
          </a>
          <Link
            href={detailHref}
            className="btn-secondary px-3 py-2 text-xs sm:text-sm"
          >
            <span>{t.pack.details}</span>
            <ArrowIcon className="h-3.5 w-3.5 shrink-0" />
          </Link>
        </div>
      </div>
    </article>
  );
}

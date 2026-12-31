"use client";

import { useEffect, useRef, useState } from "react";
import Link from "next/link";
import {
  AlertCircle,
  BookOpen,
  ChevronLeft,
  ChevronRight,
  Download,
  Loader2,
  Search,
  ShieldCheck,
  SlidersHorizontal,
  X,
} from "lucide-react";
import type { LibraryListResponse } from "@/lib/types";
import { formatNumber, getDialectLabel } from "@/lib/i18n";
import { PackCard } from "./PackCard";
import { usePreferences } from "./PreferencesProvider";

export interface LibraryInitialFilters {
  q: string;
  engine: string;
  locale: string;
  dialect: string;
  sort: "updated" | "downloads" | "title" | "newest";
  page: number;
}

export function LibraryExplorer({
  initialData,
  initialFilters,
}: {
  initialData: LibraryListResponse;
  initialFilters: LibraryInitialFilters;
}) {
  const { lang, dir, t } = usePreferences();
  const [data, setData] = useState<LibraryListResponse>(initialData);
  const [searchInput, setSearchInput] = useState(initialFilters.q);
  const [query, setQuery] = useState(initialFilters.q);
  const [engine, setEngine] = useState(initialFilters.engine);
  const [locale, setLocale] = useState(initialFilters.locale);
  const [dialect, setDialect] = useState(initialFilters.dialect);
  const [sort, setSort] = useState<LibraryInitialFilters["sort"]>(
    initialFilters.sort,
  );
  const [page, setPage] = useState(initialFilters.page);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const didMount = useRef(false);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      const trimmed = searchInput.trim();
      setQuery((prev) => {
        if (prev !== trimmed) {
          setPage(1);
          return trimmed;
        }
        return prev;
      });
    }, 260);
    return () => window.clearTimeout(timer);
  }, [searchInput]);

  useEffect(() => {
    if (!didMount.current) {
      didMount.current = true;
      return;
    }

    const controller = new AbortController();
    const params = new URLSearchParams();
    if (query) params.set("q", query);
    if (engine) params.set("engine", engine);
    if (locale) params.set("locale", locale);
    if (dialect) params.set("dialect", dialect);
    if (sort) params.set("sort", sort);
    params.set("page", String(page));
    params.set("limit", String(initialData.limit || 24));

    const urlQuery = params.toString();
    window.history.replaceState(null, "", urlQuery ? `/library?${urlQuery}` : "/library");

    setLoading(true);
    setError(null);

    fetch(`/api/library/packs?${urlQuery}`, {
      signal: controller.signal,
      cache: "no-store",
    })
      .then(async (res) => {
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        return (await res.json()) as LibraryListResponse;
      })
      .then((json) => {
        setData(json);
        setLoading(false);
      })
      .catch((err) => {
        if (err instanceof DOMException && err.name === "AbortError") return;
        setError(t.library.errorText);
        setLoading(false);
      });

    return () => controller.abort();
  }, [query, engine, locale, dialect, sort, page, initialData.limit, t.library.errorText]);

  const hasFilters = Boolean(query || engine || locale || dialect);
  const totalPages = Math.max(1, Math.ceil(data.total / Math.max(1, data.limit)));
  const PrevIcon = dir === "rtl" ? ChevronRight : ChevronLeft;
  const NextIcon = dir === "rtl" ? ChevronLeft : ChevronRight;

  function clearFilters() {
    setSearchInput("");
    setQuery("");
    setEngine("");
    setLocale("");
    setDialect("");
    setSort("updated");
    setPage(1);
  }

  return (
    <div className="mx-auto max-w-7xl px-4 py-12 sm:px-6 lg:px-8">
      <div className="flex flex-col items-start justify-between gap-4 sm:flex-row sm:items-end">
        <div>
          <span className="inline-flex items-center gap-2 rounded-full border border-accent/30 bg-accent/10 px-3 py-1 text-xs font-semibold text-accent">
            <BookOpen className="h-3.5 w-3.5" />
            {t.library.eyebrow}
          </span>
          <h1 className="mt-3 text-3xl font-extrabold tracking-tight text-ink sm:text-4xl">
            {t.library.title}
          </h1>
          <p className="mt-2 max-w-2xl text-sm text-muted sm:text-base">
            {t.library.subtitle}
          </p>
        </div>

        <Link href="/#downloads" className="btn-secondary shrink-0 px-4 py-2.5 text-sm">
          <Download className="h-4 w-4" />
          <span>{t.library.studioOnlyCta}</span>
        </Link>
      </div>

      <div className="mt-5 flex items-start gap-3 rounded-2xl border border-ok/30 bg-ok/5 px-4 py-3 text-xs text-ink-soft sm:text-sm">
        <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0 text-ok" />
        <span>{t.library.studioOnlyNote}</span>
      </div>

      {data.mode === "demo" ? (
        <div className="mt-6 flex items-start gap-3 rounded-2xl border border-warn/35 bg-warn/10 px-4 py-3.5 text-sm text-warn">
          <AlertCircle className="mt-0.5 h-5 w-5 shrink-0" />
          <div>
            <div className="font-bold">{t.library.demoBannerTitle}</div>
            <p className="mt-0.5 text-xs text-ink-soft sm:text-sm">
              {t.library.demoBannerText}
            </p>
          </div>
        </div>
      ) : null}

      {/* Filter toolbar */}
      <div className="card-surface mt-6 rounded-2xl p-4 sm:p-5">
        <div className="grid gap-3 md:grid-cols-12">
          <div className="relative md:col-span-5">
            <Search className="pointer-events-none absolute top-1/2 h-4 w-4 -translate-y-1/2 text-muted start-3.5" />
            <input
              type="search"
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
              placeholder={t.library.searchPlaceholder}
              className="input-field h-11 w-full ps-10 pe-4 text-sm"
            />
          </div>

          <div className="md:col-span-2">
            <select
              value={engine}
              onChange={(e) => {
                setEngine(e.target.value);
                setPage(1);
              }}
              className="input-field h-11 w-full px-3 text-sm"
              aria-label={t.library.allEngines}
            >
              <option value="">{t.library.allEngines}</option>
              {data.facets.engines.map((opt) => (
                <option key={opt} value={opt}>
                  {opt}
                </option>
              ))}
            </select>
          </div>

          <div className="md:col-span-2">
            <select
              value={locale}
              onChange={(e) => {
                setLocale(e.target.value);
                setPage(1);
              }}
              className="input-field h-11 w-full px-3 text-sm"
              aria-label={t.library.allLocales}
            >
              <option value="">{t.library.allLocales}</option>
              {data.facets.locales.map((opt) => (
                <option key={opt} value={opt}>
                  {opt}
                </option>
              ))}
            </select>
          </div>

          <div className="md:col-span-3">
            <select
              value={dialect}
              onChange={(e) => {
                setDialect(e.target.value);
                setPage(1);
              }}
              className="input-field h-11 w-full px-3 text-sm"
              aria-label={t.library.allDialects}
            >
              <option value="">{t.library.allDialects}</option>
              {data.facets.dialects.map((opt) => (
                <option key={opt} value={opt}>
                  {getDialectLabel(opt, lang)}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div className="mt-3 flex flex-wrap items-center justify-between gap-3 border-t border-border/70 pt-3">
          <div className="flex items-center gap-2 text-xs text-muted">
            <SlidersHorizontal className="h-3.5 w-3.5" />
            <span>
              <strong className="font-mono-data text-ink">
                <bdi dir="ltr">{formatNumber(data.total, lang)}</bdi>
              </strong>{" "}
              {t.library.resultsCount}
            </span>
            {loading ? (
              <span className="inline-flex items-center gap-1.5 text-accent">
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                {t.library.loading}
              </span>
            ) : null}
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {hasFilters ? (
              <button
                type="button"
                onClick={clearFilters}
                className="inline-flex cursor-pointer items-center gap-1 rounded-lg border border-border bg-surface-2 px-2.5 py-1.5 text-xs font-medium text-ink-soft transition hover:border-border-strong hover:text-ink"
              >
                <X className="h-3.5 w-3.5" />
                <span>{t.library.clearFilters}</span>
              </button>
            ) : null}

            <select
              value={sort}
              onChange={(e) => {
                setSort(e.target.value as LibraryInitialFilters["sort"]);
                setPage(1);
              }}
              className="input-field h-9 px-3 text-xs font-medium"
              aria-label="Sort"
            >
              <option value="updated">{t.library.sortUpdated}</option>
              <option value="downloads">{t.library.sortDownloads}</option>
              <option value="newest">{t.library.sortNewest}</option>
              <option value="title">{t.library.sortTitle}</option>
            </select>
          </div>
        </div>
      </div>

      {error ? (
        <div className="mt-6 rounded-2xl border border-bad/35 bg-bad/10 px-4 py-3 text-sm text-bad">
          {error}
        </div>
      ) : null}

      {data.items.length > 0 ? (
        <div
          className={`mt-6 grid gap-5 md:grid-cols-2 lg:grid-cols-3 transition-opacity ${
            loading ? "opacity-60" : "opacity-100"
          }`}
        >
          {data.items.map((pack) => (
            <PackCard key={pack.pack_id} pack={pack} isDemo={data.mode === "demo"} />
          ))}
        </div>
      ) : (
        <div className="card-surface mt-8 rounded-2xl px-6 py-16 text-center">
          <p className="text-lg font-bold text-ink" style={{ textAlign: "center" }}>
            {t.library.emptyTitle}
          </p>
          <p className="mt-2 text-sm text-muted" style={{ textAlign: "center" }}>
            {t.library.emptySubtitle}
          </p>
          {hasFilters ? (
            <button
              type="button"
              onClick={clearFilters}
              className="btn-secondary mt-5 cursor-pointer px-4 py-2 text-sm"
            >
              {t.library.clearFilters}
            </button>
          ) : null}
        </div>
      )}

      {totalPages > 1 ? (
        <div className="mt-10 flex items-center justify-center gap-3">
          <button
            type="button"
            disabled={page <= 1 || loading}
            onClick={() => setPage((p) => Math.max(1, p - 1))}
            className="btn-secondary cursor-pointer px-4 py-2 text-sm disabled:cursor-not-allowed disabled:opacity-45"
          >
            <PrevIcon className="h-4 w-4" />
            <span>{t.library.prev}</span>
          </button>
          <span className="font-mono-data text-sm text-muted">
            {t.library.pageOf
              .replace("{page}", String(page))
              .replace("{total}", String(totalPages))}
          </span>
          <button
            type="button"
            disabled={page >= totalPages || loading}
            onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
            className="btn-secondary cursor-pointer px-4 py-2 text-sm disabled:cursor-not-allowed disabled:opacity-45"
          >
            <span>{t.library.next}</span>
            <NextIcon className="h-4 w-4" />
          </button>
        </div>
      ) : null}
    </div>
  );
}

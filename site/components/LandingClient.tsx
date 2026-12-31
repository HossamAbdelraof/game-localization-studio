"use client";

import { useState } from "react";
import Link from "next/link";
import {
  AlertCircle,
  ArrowLeft,
  ArrowRight,
  BookOpen,
  Check,
  ChevronDown,
  Cpu,
  Download,
  Gauge,
  Languages,
  Layers,
  Lock,
  ShieldCheck,
  Sparkles,
  X,
} from "lucide-react";
import type {
  LatestReleaseInfo,
  LibraryStatsResponse,
  WebPackItem,
} from "@/lib/types";
import {
  DIALECTS,
  ENGINES,
  formatNumber,
} from "@/lib/i18n";
import { DownloadSection } from "./DownloadSection";
import { PackCard } from "./PackCard";
import { usePreferences } from "./PreferencesProvider";

export function LandingClient({
  stats,
  featuredPacks,
  release,
  mode,
}: {
  stats: LibraryStatsResponse;
  featuredPacks: WebPackItem[];
  release: LatestReleaseInfo;
  mode: "postgres" | "demo";
}) {
  const { lang, dir, t } = usePreferences();
  const [activeStep, setActiveStep] = useState(0);
  const [showUnsupported, setShowUnsupported] = useState(false);
  const ArrowIcon = dir === "rtl" ? ArrowLeft : ArrowRight;

  return (
    <div>
      {/* HERO */}
      <section className="hero-backdrop relative overflow-hidden border-b border-border/70">
        <div className="mx-auto max-w-7xl px-4 pb-16 pt-14 sm:px-6 sm:pb-24 sm:pt-20 lg:px-8">
          <div className="grid items-center gap-12 lg:grid-cols-12">
            <div className="lg:col-span-7">
              <div className="inline-flex items-center gap-2 rounded-full border border-accent/30 bg-accent/10 px-3.5 py-1.5 text-xs font-semibold text-accent">
                <Sparkles className="h-3.5 w-3.5" />
                <span>{t.hero.eyebrow}</span>
              </div>

              <h1 className="mt-6 text-4xl font-extrabold leading-[1.18] tracking-tight text-ink sm:text-5xl lg:text-6xl">
                {t.hero.titleStart}{" "}
                <span
                  className={
                    lang === "ar"
                      ? "font-amiri text-accent text-[1.12em] font-bold"
                      : "text-accent"
                  }
                >
                  {t.hero.titleAccent}
                </span>{" "}
                {t.hero.titleEnd}
              </h1>

              <p className="mt-5 max-w-2xl text-base leading-relaxed text-ink-soft sm:text-lg">
                {t.hero.subtitle}
              </p>

              <div className="mt-8 flex flex-wrap items-center gap-3">
                <a href="#downloads" className="btn-primary px-6 py-3.5 text-sm sm:text-base">
                  <Download className="h-4 w-4" />
                  <span>{t.hero.ctaDownload}</span>
                </a>
                <Link href="/library" className="btn-secondary px-6 py-3.5 text-sm sm:text-base">
                  <BookOpen className="h-4 w-4" />
                  <span>{t.hero.ctaLibrary}</span>
                  <ArrowIcon className="h-4 w-4" />
                </Link>
              </div>

              <div className="mt-7 flex flex-wrap items-center gap-x-5 gap-y-2 text-xs font-medium text-muted">
                <span className="inline-flex items-center gap-1.5">
                  <ShieldCheck className="h-4 w-4 text-ok" />
                  {t.hero.badgeZeroMod}
                </span>
                <span className="inline-flex items-center gap-1.5">
                  <Gauge className="h-4 w-4 text-info" />
                  {t.hero.badgeZeroFps}
                </span>
                <span className="inline-flex items-center gap-1.5">
                  <Layers className="h-4 w-4 text-accent" />
                  {t.hero.badgeBinaryDiff}
                </span>
              </div>
            </div>

            {/* Hero comparison visual */}
            <div className="lg:col-span-5">
              <div className="card-surface rounded-3xl p-5 sm:p-6">
                <div className="flex items-center justify-between gap-2 border-b border-border pb-4">
                  <div>
                    <h2 className="text-base font-bold text-ink">
                      {t.hero.compareTitle}
                    </h2>
                    <p className="text-xs text-muted">{t.hero.compareSubtitle}</p>
                  </div>
                  <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-accent/15 text-accent">
                    <Gauge className="h-5 w-5" />
                  </span>
                </div>

                <div className="mt-4 rounded-2xl border border-ok/30 bg-ok/5 p-4">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-sm font-bold text-ink">
                      <bdi dir="ltr">{t.hero.compareNativeLabel}</bdi>
                    </span>
                    <span className="rounded-full bg-ok/20 px-2.5 py-0.5 text-[11px] font-semibold text-ok">
                      {t.hero.compareNativeBadge}
                    </span>
                  </div>
                  <ul className="mt-3 space-y-2 text-xs leading-relaxed text-ink-soft">
                    {t.hero.compareNativeItems.map((line) => (
                      <li key={line} className="flex items-start gap-2">
                        <Check className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" />
                        <span>{line}</span>
                      </li>
                    ))}
                  </ul>
                </div>

                <div className="mt-3 rounded-2xl border border-border bg-bg-elev p-4">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-sm font-semibold text-muted">
                      {t.hero.compareModLabel}
                    </span>
                    <span className="rounded-full bg-bad/15 px-2.5 py-0.5 text-[11px] font-semibold text-bad">
                      {t.hero.compareModBadge}
                    </span>
                  </div>
                  <ul className="mt-3 space-y-2 text-xs leading-relaxed text-muted">
                    {t.hero.compareModItems.map((line) => (
                      <li key={line} className="flex items-start gap-2">
                        <X className="mt-0.5 h-3.5 w-3.5 shrink-0 text-bad" />
                        <span>{line}</span>
                      </li>
                    ))}
                  </ul>
                </div>
              </div>
            </div>
          </div>

          {/* Live stats */}
          <div className="mt-12 grid grid-cols-2 gap-3 sm:grid-cols-4 sm:gap-4">
            <div className="card-surface rounded-2xl p-4 sm:p-5">
              <div className="font-mono-data text-2xl font-bold text-ink sm:text-3xl">
                <bdi dir="ltr">{formatNumber(stats.total_packs, lang)}</bdi>
              </div>
              <div className="mt-1 text-xs text-muted sm:text-sm">
                {t.hero.statPacks}
              </div>
            </div>
            <div className="card-surface rounded-2xl p-4 sm:p-5">
              <div className="font-mono-data text-2xl font-bold text-ink sm:text-3xl">
                <bdi dir="ltr">{formatNumber(stats.total_games, lang)}</bdi>
              </div>
              <div className="mt-1 text-xs text-muted sm:text-sm">
                {t.hero.statGames}
              </div>
            </div>
            <div className="card-surface rounded-2xl p-4 sm:p-5">
              <div className="font-mono-data text-2xl font-bold text-accent sm:text-3xl">
                <bdi dir="ltr">{formatNumber(stats.total_downloads, lang)}</bdi>
              </div>
              <div className="mt-1 text-xs text-muted sm:text-sm">
                {t.hero.statDownloads}
              </div>
            </div>
            <div className="card-surface rounded-2xl p-4 sm:p-5">
              <div className="font-mono-data text-2xl font-bold text-ok sm:text-3xl">
                <bdi dir="ltr">{ENGINES.length}</bdi>
              </div>
              <div className="mt-1 text-xs text-muted sm:text-sm">
                {t.hero.statEngines}
              </div>
            </div>
          </div>

          {mode === "demo" ? (
            <p className="mt-4 inline-flex items-center gap-2 text-xs text-warn">
              <AlertCircle className="h-3.5 w-3.5 shrink-0" />
              <span>{t.hero.demoNote}</span>
            </p>
          ) : null}
        </div>
      </section>

      {/* DOWNLOADS */}
      <DownloadSection release={release} />

      {/* FEATURED LIBRARY */}
      <section className="border-y border-border/70 bg-bg-elev/60 py-20">
        <div className="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
          <div className="flex flex-col items-start justify-between gap-4 sm:flex-row sm:items-end">
            <div>
              <span className="inline-flex items-center gap-2 rounded-full border border-ok/30 bg-ok/10 px-3 py-1 text-xs font-semibold text-ok">
                <BookOpen className="h-3.5 w-3.5" />
                {t.featured.eyebrow}
              </span>
              <h2 className="mt-3 text-3xl font-bold tracking-tight text-ink">
                {t.featured.title}
              </h2>
              <p className="mt-2 max-w-2xl text-sm text-muted sm:text-base">
                {t.featured.subtitle}
              </p>
            </div>
            <Link href="/library" className="btn-secondary shrink-0 px-4 py-2.5 text-sm">
              <span>{t.featured.viewAll}</span>
              <ArrowIcon className="h-4 w-4" />
            </Link>
          </div>

          {featuredPacks.length > 0 ? (
            <div className="mt-8 grid gap-5 md:grid-cols-2 lg:grid-cols-3">
              {featuredPacks.map((pack) => (
                <PackCard key={pack.pack_id} pack={pack} isDemo={mode === "demo"} />
              ))}
            </div>
          ) : (
            <div className="card-surface mt-8 rounded-2xl p-10 text-center text-sm text-muted">
              {t.featured.empty}
            </div>
          )}
        </div>
      </section>

      {/* 6-STEP WORKFLOW */}
      <section className="mx-auto max-w-7xl px-4 py-20 sm:px-6 lg:px-8">
        <div className="mx-auto max-w-3xl text-center">
          <span className="inline-flex items-center gap-2 rounded-full border border-info/30 bg-info/10 px-3 py-1 text-xs font-semibold text-info">
            <Cpu className="h-3.5 w-3.5" />
            {t.workflow.eyebrow}
          </span>
          <h2
            className="mt-4 text-3xl font-bold tracking-tight text-ink sm:text-4xl"
            style={{ textAlign: "center" }}
          >
            {t.workflow.title}
          </h2>
          <p
            className="mt-3 text-base text-muted"
            style={{ textAlign: "center" }}
          >
            {t.workflow.subtitle}
          </p>
        </div>

        <div className="mt-10 grid gap-4 md:grid-cols-2 lg:grid-cols-3">
          {t.workflow.steps.map((step, index) => {
            const isSelected = activeStep === index;
            return (
              <button
                key={step.num}
                type="button"
                onClick={() => setActiveStep(index)}
                className={`cursor-pointer rounded-2xl border p-5 text-start transition ${
                  isSelected
                    ? "border-accent bg-surface-hover shadow-[0_12px_30px_-14px_rgba(79,140,255,0.45)]"
                    : "border-border bg-surface hover:border-border-strong"
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <span
                    className={`font-mono-data rounded-lg px-2.5 py-1 text-xs font-bold ${
                      isSelected
                        ? "bg-accent text-white"
                        : "bg-surface-2 text-accent"
                    }`}
                  >
                    <bdi dir="ltr">{step.num}</bdi>
                  </span>
                </div>
                <h3 className="mt-4 text-base font-bold text-ink">
                  {step.title}
                </h3>
                <p className="mt-2 text-sm leading-relaxed text-ink-soft">
                  {step.desc}
                </p>
                <p className="mt-2 text-xs leading-relaxed text-muted">
                  {step.detail}
                </p>
              </button>
            );
          })}
        </div>
      </section>

      {/* 12 DIALECTS */}
      <section className="border-y border-border/70 bg-bg-elev/60 py-20">
        <div className="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
          <div className="mx-auto max-w-3xl text-center">
            <span className="inline-flex items-center gap-2 rounded-full border border-accent/30 bg-accent/10 px-3 py-1 text-xs font-semibold text-accent">
              <Languages className="h-3.5 w-3.5" />
              {t.dialectsSection.eyebrow}
            </span>
            <h2
              className="mt-4 text-3xl font-bold tracking-tight text-ink sm:text-4xl"
              style={{ textAlign: "center" }}
            >
              {t.dialectsSection.title}
            </h2>
            <p
              className="mt-3 text-base text-muted"
              style={{ textAlign: "center" }}
            >
              {t.dialectsSection.subtitle}
            </p>
          </div>

          <div className="mt-10 grid gap-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
            {DIALECTS.map((dialect) => (
              <div
                key={dialect.id}
                data-tone={dialect.tone}
                className="card-surface flex h-full flex-col rounded-2xl p-4"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="tone-pill rounded-full px-2.5 py-0.5 text-xs font-semibold">
                    {lang === "ar" ? dialect.ar : dialect.en}
                  </span>
                  <span className="font-mono-data text-[11px] text-muted">
                    <bdi dir="ltr">{dialect.locale}</bdi>
                  </span>
                </div>
                <p
                  className="font-amiri mt-3 text-lg leading-relaxed text-ink"
                  dir="rtl"
                  style={{ textAlign: "right" }}
                >
                  «{dialect.sampleAr}»
                </p>
                <p className="mt-auto pt-3 text-xs text-muted">
                  <span className="font-medium text-ink-soft">
                    {t.dialectsSection.rolesLabel}:
                  </span>{" "}
                  {lang === "ar" ? dialect.rolesAr : dialect.rolesEn}
                </p>
              </div>
            ))}
          </div>
        </div>
      </section>

      {/* SUPPORTED ENGINES */}
      <section className="mx-auto max-w-7xl px-4 py-20 sm:px-6 lg:px-8">
        <div className="mx-auto max-w-3xl text-center">
          <span className="inline-flex items-center gap-2 rounded-full border border-border-strong bg-surface px-3 py-1 text-xs font-semibold text-ink-soft">
            <Layers className="h-3.5 w-3.5 text-accent" />
            {t.enginesSection.eyebrow}
          </span>
          <h2
            className="mt-4 text-3xl font-bold tracking-tight text-ink sm:text-4xl"
            style={{ textAlign: "center" }}
          >
            {t.enginesSection.title}
          </h2>
          <p
            className="mt-3 text-base text-muted"
            style={{ textAlign: "center" }}
          >
            {t.enginesSection.subtitle}
          </p>
        </div>

        <div className="mt-10 grid gap-5 md:grid-cols-2 lg:grid-cols-3">
          {ENGINES.map((engine) => (
            <div
              key={engine.id}
              data-tone={engine.tone}
              className="card-surface flex h-full flex-col rounded-2xl p-5"
            >
              <div className="flex items-start justify-between gap-2">
                <h3 className="text-lg font-bold text-ink">
                  <bdi dir="ltr">{engine.name}</bdi>
                </h3>
                <span className="tone-pill shrink-0 rounded-full px-2.5 py-0.5 text-[11px] font-semibold">
                  <bdi dir="ltr">{engine.id.toUpperCase()}</bdi>
                </span>
              </div>
              <div className="mt-2 font-mono-data text-xs text-accent">
                <bdi dir="ltr">{engine.formats}</bdi>
              </div>
              <p className="mt-3 text-sm leading-relaxed text-ink-soft">
                {lang === "ar" ? engine.ar : engine.en}
              </p>
              <p className="mt-auto pt-3 text-xs text-muted">
                {lang === "ar" ? engine.noteAr : engine.noteEn}
              </p>
            </div>
          ))}
        </div>

        <div className="card-surface mt-6 rounded-2xl">
          <button
            type="button"
            onClick={() => setShowUnsupported((prev) => !prev)}
            className="flex w-full cursor-pointer items-center justify-between gap-3 px-5 py-4 text-start"
            aria-expanded={showUnsupported}
          >
            <span className="inline-flex items-center gap-2.5 text-sm font-semibold text-warn">
              <AlertCircle className="h-4 w-4 shrink-0" />
              {t.enginesSection.unsupportedTitle}
            </span>
            <ChevronDown
              className={`h-4 w-4 shrink-0 text-muted transition ${
                showUnsupported ? "rotate-180" : ""
              }`}
            />
          </button>
          {showUnsupported ? (
            <ul className="space-y-2 border-t border-border px-5 py-4 text-sm text-muted">
              {t.enginesSection.unsupportedItems.map((item) => (
                <li key={item} className="flex items-start gap-2">
                  <span className="mt-2 h-1.5 w-1.5 shrink-0 rounded-full bg-warn" />
                  <span>{item}</span>
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      </section>

      {/* SECURITY VERIFIED SECTION */}
      <section className="mx-auto max-w-7xl px-4 pb-8 sm:px-6 lg:px-8">
        <div className="card-surface rounded-3xl border border-ok/30 bg-ok/5 p-6 sm:p-10">
          <div className="flex flex-col items-start justify-between gap-4 sm:flex-row sm:items-center">
            <div>
              <span className="inline-flex items-center gap-2 rounded-full border border-ok/35 bg-ok/15 px-3 py-1 text-xs font-semibold text-ok">
                <ShieldCheck className="h-3.5 w-3.5" />
                <span>{t.security.badge}</span>
              </span>
              <h2 className="mt-3 text-2xl font-bold text-ink sm:text-3xl">
                {t.security.title}
              </h2>
              <p className="mt-2 max-w-3xl text-sm leading-relaxed text-ink-soft">
                {t.security.subtitle}
              </p>
            </div>
            <span className="inline-flex shrink-0 items-center gap-2 rounded-2xl border border-ok/35 bg-surface px-4 py-2.5 text-xs font-semibold text-ok">
              <Lock className="h-4 w-4" />
              <span>{t.security.badge}</span>
            </span>
          </div>

          <div className="mt-6 grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
            {t.security.items.map((item) => (
              <div
                key={item.title}
                className="rounded-2xl border border-border bg-surface p-4"
              >
                <div className="flex items-center gap-2">
                  <Check className="h-4 w-4 shrink-0 text-ok" />
                  <h3 className="text-sm font-bold text-ink">{item.title}</h3>
                </div>
                <p className="mt-1.5 text-xs leading-relaxed text-muted">
                  {item.desc}
                </p>
              </div>
            ))}
          </div>
        </div>
      </section>

      {/* TRUST & LEGAL STRIP */}
      <section className="mx-auto max-w-7xl px-4 pb-6 sm:px-6 lg:px-8">
        <div className="card-surface rounded-3xl p-6 sm:p-10">
          <h2 className="text-2xl font-bold text-ink">{t.trust.title}</h2>
          <div className="mt-6 grid gap-5 sm:grid-cols-2 lg:grid-cols-4">
            {t.trust.items.map((item) => (
              <div
                key={item.title}
                className="rounded-2xl border border-border bg-bg-elev p-4"
              >
                <ShieldCheck className="h-5 w-5 text-ok" />
                <h3 className="mt-3 text-sm font-bold text-ink">
                  {item.title}
                </h3>
                <p className="mt-1.5 text-xs leading-relaxed text-muted">
                  {item.desc}
                </p>
              </div>
            ))}
          </div>
        </div>
      </section>
    </div>
  );
}

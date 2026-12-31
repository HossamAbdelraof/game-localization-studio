"use client";

import Link from "next/link";
import { ExternalLink, ShieldCheck } from "lucide-react";
import { LICENSE_URL, RELEASES_URL, REPO_URL } from "@/lib/i18n";
import { BrandMark } from "./BrandMark";
import { usePreferences } from "./PreferencesProvider";

export function SiteFooter() {
  const { t, lang } = usePreferences();

  return (
    <footer className="mt-20 border-t border-border bg-bg-elev">
      <div className="mx-auto max-w-7xl px-4 py-12 sm:px-6 lg:px-8">
        <div className="grid gap-10 md:grid-cols-12">
          <div className="md:col-span-5">
            <Link href="/" className="inline-flex items-center gap-3 text-ink">
              <span className="text-accent">
                <BrandMark className="h-8 w-8" />
              </span>
              <span className="text-base font-bold">{t.brandName}</span>
            </Link>
            <p className="mt-4 max-w-md text-sm leading-relaxed text-muted">
              {t.footer.tagline}
            </p>
            <div className="mt-5 inline-flex items-start gap-2.5 rounded-xl border border-border bg-surface px-3.5 py-2.5 text-xs text-ink-soft">
              <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0 text-ok" />
              <span>{t.footer.legalNote}</span>
            </div>
          </div>

          <div className="md:col-span-3 md:col-start-7">
            <h3 className="text-sm font-semibold text-ink">
              {t.footer.productTitle}
            </h3>
            <ul className="mt-4 space-y-2.5 text-sm text-muted">
              <li>
                <Link href="/" className="transition hover:text-ink">
                  {t.nav.home}
                </Link>
              </li>
              <li>
                <Link href="/library" className="transition hover:text-ink">
                  {t.nav.library}
                </Link>
              </li>
              <li>
                <Link href="/#downloads" className="transition hover:text-ink">
                  {t.nav.downloads}
                </Link>
              </li>
              <li>
                <Link href="/publish" className="transition hover:text-ink">
                  {t.nav.publish}
                </Link>
              </li>
            </ul>
          </div>

          <div className="md:col-span-3">
            <h3 className="text-sm font-semibold text-ink">
              {t.footer.resourcesTitle}
            </h3>
            <ul className="mt-4 space-y-2.5 text-sm text-muted">
              <li>
                <a
                  href={REPO_URL}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex items-center gap-1.5 transition hover:text-ink"
                >
                  <span>GitHub</span>
                  <ExternalLink className="h-3.5 w-3.5" />
                </a>
              </li>
              <li>
                <a
                  href={RELEASES_URL}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex items-center gap-1.5 transition hover:text-ink"
                >
                  <span>{lang === "ar" ? "الإصدارات" : "Releases"}</span>
                  <ExternalLink className="h-3.5 w-3.5" />
                </a>
              </li>
              <li>
                <a
                  href={LICENSE_URL}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex items-center gap-1.5 transition hover:text-ink"
                >
                  <span>{t.footer.license}</span>
                  <ExternalLink className="h-3.5 w-3.5" />
                </a>
              </li>
              <li>
                <Link
                  href="/api/health"
                  className="font-mono-data text-xs transition hover:text-ink"
                >
                  <bdi dir="ltr">/api/health</bdi>
                </Link>
              </li>
            </ul>
          </div>
        </div>

        <div className="mt-10 flex flex-col items-start justify-between gap-3 border-t border-border pt-6 text-xs text-muted sm:flex-row sm:items-center">
          <span>{t.footer.copyright}</span>
          <span>
            <bdi dir="ltr">v0.1.0 · MIT · Next.js + Rust</bdi>
          </span>
        </div>
      </div>
    </footer>
  );
}

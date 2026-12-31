"use client";

import { useState } from "react";
import Link from "next/link";
import { usePathname } from "next/navigation";
import {
  Github,
  Globe,
  Menu,
  Moon,
  Sun,
  X,
} from "lucide-react";
import { REPO_URL } from "@/lib/i18n";
import { BrandMark } from "./BrandMark";
import { usePreferences } from "./PreferencesProvider";

export function SiteHeader() {
  const pathname = usePathname();
  const { lang, theme, t, toggleLang, toggleTheme } = usePreferences();
  const [mobileOpen, setMobileOpen] = useState(false);

  const links = [
    { href: "/", label: t.nav.home, active: pathname === "/" },
    {
      href: "/library",
      label: t.nav.library,
      active: pathname.startsWith("/library"),
    },
    {
      href: "/#downloads",
      label: t.nav.downloads,
      active: false,
    },
    {
      href: "/publish",
      label: t.nav.publish,
      active: pathname.startsWith("/publish"),
    },
  ];

  return (
    <header className="site-header sticky top-0 z-50">
      <div className="mx-auto flex h-16 max-w-7xl items-center justify-between gap-4 px-4 sm:px-6 lg:px-8">
        <Link
          href="/"
          className="group flex min-w-0 items-center gap-3 text-ink"
          onClick={() => setMobileOpen(false)}
        >
          <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl text-accent transition group-hover:scale-105">
            <BrandMark className="h-9 w-9" />
          </span>
          <span className="flex min-w-0 flex-col leading-tight">
            <span className="truncate text-sm font-bold tracking-tight sm:text-base">
              {t.brandName}
            </span>
            <span className="hidden truncate text-[11px] text-muted sm:block">
              <bdi dir="auto">{t.brandSub}</bdi>
            </span>
          </span>
        </Link>

        <nav className="hidden items-center gap-1 md:flex" aria-label="Primary">
          {links.map((item) => (
            <Link
              key={item.href}
              href={item.href}
              className={`rounded-lg px-3 py-2 text-sm font-medium transition ${
                item.active
                  ? "bg-accent/15 text-accent"
                  : "text-ink-soft hover:bg-surface-2 hover:text-ink"
              }`}
            >
              {item.label}
            </Link>
          ))}
        </nav>

        <div className="flex items-center gap-2">
          <a
            href={REPO_URL}
            target="_blank"
            rel="noreferrer"
            className="hidden h-9 items-center gap-1.5 rounded-lg border border-border bg-surface px-3 text-xs font-medium text-ink-soft transition hover:border-border-strong hover:text-ink sm:inline-flex"
            aria-label={t.nav.github}
          >
            <Github className="h-4 w-4" />
            <span className="hidden lg:inline">{t.nav.github}</span>
          </a>

          <button
            type="button"
            onClick={toggleTheme}
            className="inline-flex h-9 w-9 cursor-pointer items-center justify-center rounded-lg border border-border bg-surface text-ink-soft transition hover:border-border-strong hover:text-ink"
            aria-label={theme === "dark" ? t.nav.themeLight : t.nav.themeDark}
            title={theme === "dark" ? t.nav.themeLight : t.nav.themeDark}
          >
            {theme === "dark" ? (
              <Sun className="h-4 w-4" />
            ) : (
              <Moon className="h-4 w-4" />
            )}
          </button>

          <button
            type="button"
            onClick={toggleLang}
            className="inline-flex h-9 cursor-pointer items-center gap-1.5 rounded-lg border border-border bg-surface px-3 text-xs font-semibold text-ink transition hover:border-accent hover:text-accent"
            title={t.nav.langSwitchTitle}
            aria-label={t.nav.langSwitchTitle}
          >
            <Globe className="h-3.5 w-3.5" />
            <span>{t.nav.langSwitch}</span>
          </button>

          <button
            type="button"
            onClick={() => setMobileOpen((prev) => !prev)}
            className="inline-flex h-9 w-9 cursor-pointer items-center justify-center rounded-lg border border-border bg-surface text-ink-soft transition hover:border-border-strong hover:text-ink md:hidden"
            aria-label={t.nav.menu}
            aria-expanded={mobileOpen}
          >
            {mobileOpen ? (
              <X className="h-4 w-4" />
            ) : (
              <Menu className="h-4 w-4" />
            )}
          </button>
        </div>
      </div>

      {mobileOpen ? (
        <div className="border-t border-border bg-bg-elev px-4 py-3 md:hidden">
          <nav className="flex flex-col gap-1" aria-label="Mobile">
            {links.map((item) => (
              <Link
                key={item.href}
                href={item.href}
                onClick={() => setMobileOpen(false)}
                className={`rounded-lg px-3 py-2.5 text-sm font-medium transition ${
                  item.active
                    ? "bg-accent/15 text-accent"
                    : "text-ink-soft hover:bg-surface-2 hover:text-ink"
                }`}
              >
                {item.label}
              </Link>
            ))}
            <a
              href={REPO_URL}
              target="_blank"
              rel="noreferrer"
              onClick={() => setMobileOpen(false)}
              className="mt-1 inline-flex items-center gap-2 rounded-lg border border-border bg-surface px-3 py-2.5 text-sm font-medium text-ink-soft"
            >
              <Github className="h-4 w-4" />
              <span>{lang === "ar" ? "المستودع على GitHub" : "Repository on GitHub"}</span>
            </a>
          </nav>
        </div>
      ) : null}
    </header>
  );
}

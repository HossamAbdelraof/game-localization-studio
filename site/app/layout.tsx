import type { Metadata } from "next";
import { cookies } from "next/headers";
import type { ReactNode } from "react";
import { PreferencesProvider } from "@/components/PreferencesProvider";
import { SiteFooter } from "@/components/SiteFooter";
import { SiteHeader } from "@/components/SiteHeader";
import type { Lang, Theme } from "@/lib/i18n";
import "./globals.css";

export const metadata: Metadata = {
  title: "استوديو ترجمة الألعاب | Game Translation Lab",
  description:
    "منصة مفتوحة المصدر لتعريب الألعاب إلى العربية و12 لهجة بدون مودات وبدون تأثير على الأداء — Zero-mod Arabic game localization studio, installer, and translation library.",
  openGraph: {
    title: "استوديو ترجمة الألعاب | Game Translation Lab",
    description:
      "ترجمة الألعاب إلى العربية واللهجات بدون مودات وبصفر تأثير على الإطارات. نزّل الاستديو والمثبّت أو تصفّح مكتبة الترجمات.",
    type: "website",
  },
};

export default async function RootLayout({
  children,
}: {
  children: ReactNode;
}) {
  const cookieStore = await cookies();
  const langCookie = cookieStore.get("gtl_lang")?.value;
  const themeCookie = cookieStore.get("gtl_theme")?.value;

  const initialLang: Lang = langCookie === "en" ? "en" : "ar";
  const initialTheme: Theme = themeCookie === "light" ? "light" : "dark";
  const initialDir = initialLang === "ar" ? "rtl" : "ltr";

  return (
    <html
      lang={initialLang}
      dir={initialDir}
      data-theme={initialTheme}
      suppressHydrationWarning
    >
      <body className="flex min-h-screen flex-col bg-bg text-ink antialiased">
        <PreferencesProvider
          initialLang={initialLang}
          initialTheme={initialTheme}
        >
          <SiteHeader />
          <main className="flex-1">{children}</main>
          <SiteFooter />
        </PreferencesProvider>
      </body>
    </html>
  );
}

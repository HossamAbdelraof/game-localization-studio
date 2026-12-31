"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { DICTIONARY, type Dictionary, type Lang, type Theme } from "@/lib/i18n";

interface PreferencesContextValue {
  lang: Lang;
  dir: "rtl" | "ltr";
  theme: Theme;
  t: Dictionary;
  setLang: (next: Lang) => void;
  toggleLang: () => void;
  setTheme: (next: Theme) => void;
  toggleTheme: () => void;
}

const PreferencesContext = createContext<PreferencesContextValue | null>(null);

const LANG_COOKIE = "gtl_lang";
const THEME_COOKIE = "gtl_theme";

function writeCookie(name: string, value: string) {
  document.cookie = `${name}=${encodeURIComponent(value)}; path=/; max-age=31536000; SameSite=Lax`;
}

export function PreferencesProvider({
  initialLang = "ar",
  initialTheme = "dark",
  children,
}: {
  initialLang?: Lang;
  initialTheme?: Theme;
  children: ReactNode;
}) {
  const [lang, setLangState] = useState<Lang>(initialLang);
  const [theme, setThemeState] = useState<Theme>(initialTheme);

  useEffect(() => {
    try {
      const savedLang = window.localStorage.getItem(LANG_COOKIE);
      if ((savedLang === "ar" || savedLang === "en") && savedLang !== lang) {
        setLangState(savedLang);
        writeCookie(LANG_COOKIE, savedLang);
      }
      const savedTheme = window.localStorage.getItem(THEME_COOKIE);
      if ((savedTheme === "dark" || savedTheme === "light") && savedTheme !== theme) {
        setThemeState(savedTheme);
        writeCookie(THEME_COOKIE, savedTheme);
      }
    } catch {
      // Ignore storage access errors in restricted contexts.
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const dir = lang === "ar" ? "rtl" : "ltr";
    document.documentElement.lang = lang;
    document.documentElement.dir = dir;
  }, [lang]);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  const setLang = useCallback((next: Lang) => {
    setLangState(next);
    try {
      window.localStorage.setItem(LANG_COOKIE, next);
    } catch {
      // ignore
    }
    writeCookie(LANG_COOKIE, next);
  }, []);

  const toggleLang = useCallback(() => {
    setLang(lang === "ar" ? "en" : "ar");
  }, [lang, setLang]);

  const setTheme = useCallback((next: Theme) => {
    setThemeState(next);
    try {
      window.localStorage.setItem(THEME_COOKIE, next);
    } catch {
      // ignore
    }
    writeCookie(THEME_COOKIE, next);
  }, []);

  const toggleTheme = useCallback(() => {
    setTheme(theme === "dark" ? "light" : "dark");
  }, [theme, setTheme]);

  const value = useMemo<PreferencesContextValue>(
    () => ({
      lang,
      dir: lang === "ar" ? "rtl" : "ltr",
      theme,
      t: DICTIONARY[lang],
      setLang,
      toggleLang,
      setTheme,
      toggleTheme,
    }),
    [lang, theme, setLang, toggleLang, setTheme, toggleTheme],
  );

  return (
    <PreferencesContext.Provider value={value}>
      {children}
    </PreferencesContext.Provider>
  );
}

export function usePreferences(): PreferencesContextValue {
  const ctx = useContext(PreferencesContext);
  if (!ctx) {
    throw new Error("usePreferences must be used within PreferencesProvider");
  }
  return ctx;
}

import { createContext, useContext, useMemo, type ReactNode } from "react";
import type { AppLanguage } from "../lib/types";
import { cs } from "./cs";
import { en, type Dictionary } from "./en";

type DotPaths<T> = {
  [K in keyof T & string]: T[K] extends string ? K : `${K}.${DotPaths<T[K]>}`;
}[keyof T & string];

export type TranslationKey = DotPaths<Dictionary>;
export type TranslateParams = Record<string, string | number>;
export type Translate = (key: TranslationKey, params?: TranslateParams) => string;

const dictionaries: Record<AppLanguage, Dictionary> = { en, cs };

function lookup(dictionary: Dictionary, key: string): string | undefined {
  let current: unknown = dictionary;
  for (const part of key.split(".")) {
    if (current !== null && typeof current === "object" && part in (current as object)) {
      current = (current as Record<string, unknown>)[part];
    } else {
      return undefined;
    }
  }
  return typeof current === "string" ? current : undefined;
}

/** Pure translator — falls back to English, then to the key itself. */
export function translate(
  language: AppLanguage,
  key: TranslationKey,
  params?: TranslateParams,
): string {
  const template =
    lookup(dictionaries[language] ?? en, key) ?? lookup(en, key) ?? (key as string);
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) => {
    const value = params[name];
    return value === undefined ? match : String(value);
  });
}

interface I18nValue {
  language: AppLanguage;
  t: Translate;
}

const I18nContext = createContext<I18nValue | null>(null);

export function I18nProvider({
  language,
  children,
}: {
  language: AppLanguage;
  children: ReactNode;
}) {
  const value = useMemo<I18nValue>(
    () => ({
      language,
      t: (key, params) => translate(language, key, params),
    }),
    [language],
  );
  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nValue {
  const context = useContext(I18nContext);
  if (!context) {
    throw new Error("useI18n must be used inside <I18nProvider>.");
  }
  return context;
}

/** Dynamic-key helper for engine / provider / level names stored in dictionaries. */
export function translateDynamic(
  language: AppLanguage,
  key: string,
  params?: TranslateParams,
): string {
  const template = lookup(dictionaries[language] ?? en, key) ?? lookup(en, key) ?? key;
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) => {
    const value = params[name];
    return value === undefined ? match : String(value);
  });
}

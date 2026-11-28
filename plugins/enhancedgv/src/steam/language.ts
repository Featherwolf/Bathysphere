// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The store content language (`l=`) and region (`cc=`), which follow the Steam client: Steam's own
 * language name when the host knows it, else the BCP 47 locale mapped the way Steam's client maps
 * it (Chinese by script or region, Portuguese and Spanish by region), else English / US.
 */

/** Valid store-API `l=` values. */
export const STORE_LANGS: ReadonlySet<string> = new Set([
  "english", "german", "french", "italian", "koreana", "latam", "spanish", "schinese", "tchinese",
  "russian", "thai", "japanese", "brazilian", "portuguese", "polish", "danish", "dutch", "finnish",
  "norwegian", "swedish", "hungarian", "czech", "romanian", "turkish", "arabic", "bulgarian",
  "greek", "ukrainian", "vietnamese", "indonesian",
]);

const BASE_LOCALE: Record<string, string> = {
  en: "english", de: "german", fr: "french", it: "italian", ko: "koreana", ru: "russian", th: "thai",
  ja: "japanese", pl: "polish", da: "danish", nl: "dutch", fi: "finnish", sv: "swedish",
  hu: "hungarian", cs: "czech", ro: "romanian", tr: "turkish", ar: "arabic", bg: "bulgarian",
  el: "greek", uk: "ukrainian", vi: "vietnamese", id: "indonesian", nb: "norwegian", nn: "norwegian",
  no: "norwegian",
};

/** A BCP 47 locale ("pt-BR", "zh-Hant-TW") as a store `l=` value, or null. */
export function localeToStoreLang(locale: string): string | null {
  const s = locale.trim().toLowerCase().replace(/_/g, "-");
  if (!s) return null;
  const primary = s.split("-")[0]!;
  if (primary === "zh") return /(^|-)(tw|hk|mo|hant)(-|$)/.test(s) ? "tchinese" : "schinese";
  if (primary === "pt") return /(^|-)br(-|$)/.test(s) ? "brazilian" : "portuguese";
  if (primary === "es") {
    return /(^|-)(419|mx|ar|cl|co|pe|ve|uy|py|bo|ec|gt|cr|do|hn|ni|pa|sv|us)(-|$)/.test(s) ? "latam" : "spanish";
  }
  return BASE_LOCALE[primary] ?? null;
}

/** The last two-letter region subtag of a locale ("pt-BR" gives "br"), or null. */
export function regionFromLocale(locale: string): string | null {
  const parts = locale.toLowerCase().replace(/_/g, "-").split("-");
  for (let i = parts.length - 1; i >= 1; i--) if (/^[a-z]{2}$/.test(parts[i]!)) return parts[i]!;
  return null;
}

export interface StoreLocale {
  lang: string;
  cc: string;
  locale: string;
  source: "steamLanguage" | "locale" | "fallback";
}

let current: StoreLocale = { lang: "english", cc: "us", locale: "en", source: "fallback" };

export function detectStoreLocale(locale: string | undefined, steamLanguage: string | undefined): StoreLocale {
  const loc = locale ?? "en";
  const cc = regionFromLocale(loc) ?? "us";
  const steam = steamLanguage?.toLowerCase();
  if (steam && STORE_LANGS.has(steam)) return { lang: steam, cc, locale: loc, source: "steamLanguage" };
  const mapped = localeToStoreLang(loc);
  if (mapped) return { lang: mapped, cc, locale: loc, source: "locale" };
  return { lang: "english", cc, locale: loc, source: "fallback" };
}

export function initStoreLocale(locale: string | undefined, steamLanguage: string | undefined): void {
  current = detectStoreLocale(locale, steamLanguage);
}

export function storeLocale(): StoreLocale {
  return current;
}

/** The diagnostics line: `english / us — auto (en-US via locale)`. */
export function storeLocaleLine(): string {
  return `${current.lang} / ${current.cc} — auto (${current.locale} via ${current.source})`;
}

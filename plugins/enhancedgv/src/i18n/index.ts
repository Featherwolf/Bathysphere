// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The plugin's own interface text. "auto" follows the store language (a Brazilian Steam client
 * gets Portuguese); English is the fallback for every key. Store content (descriptions, reviews,
 * news) is Steam's and follows the Steam language separately (steam/language.ts).
 */
import { uiLanguageSetting } from "../model/settings.js";
import { storeLocale } from "../steam/language.js";
import { en, type TranslationKey } from "./en.js";
import { ptBR } from "./pt-BR.js";

export type { TranslationKey } from "./en.js";
export type UiLanguage = "en" | "pt-BR";

const DICTIONARIES: Record<UiLanguage, Readonly<Record<string, string>>> = { en, "pt-BR": ptBR };

export function resolveUiLanguage(setting: string, storeLang: string): UiLanguage {
  if (setting === "en" || setting === "pt-BR") return setting;
  return storeLang === "brazilian" ? "pt-BR" : "en";
}

export function uiLanguage(): UiLanguage {
  return resolveUiLanguage(uiLanguageSetting(), storeLocale().lang);
}

function fill(template: string, vars?: Record<string, string | number>): string {
  if (!vars) return template;
  let out = template;
  for (const [name, value] of Object.entries(vars)) out = out.split(`{${name}}`).join(String(value));
  return out;
}

/** The string for `key` in the UI language, with `{name}` placeholders filled from `vars`. */
export function t(key: TranslationKey, vars?: Record<string, string | number>): string {
  return fill(DICTIONARIES[uiLanguage()][key] ?? en[key], vars);
}

/** Like `t` for a key built at run time (`deck.note.<token>`); undefined when no dictionary has it. */
export function tMaybe(key: string): string | undefined {
  return DICTIONARIES[uiLanguage()][key] ?? (en as Readonly<Record<string, string>>)[key];
}

// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The manifest settings, as the plugin reads them. Values arrive with `activate` and
 * `settings.changed`; the host draws the controls (its settings form and `setting` nodes).
 */
import type { Settings } from "@bathysphere/sdk";

export type SectionMode = "hidden" | "collapsed" | "expanded";
export type CollapsibleSection = "about" | "features" | "deck" | "reviews" | "news";

/** The collapsible sections in the order the store panel shows them. */
export const COLLAPSIBLE_SECTIONS: readonly CollapsibleSection[] = ["about", "features", "deck", "reviews", "news"];

const SETTING_KEY: Record<CollapsibleSection, string> = {
  about: "sectionAbout",
  features: "sectionFeatures",
  deck: "sectionDeck",
  reviews: "sectionReviews",
  news: "sectionNews",
};

const DEFAULT_MODE: Record<CollapsibleSection, SectionMode> = {
  about: "expanded",
  features: "collapsed",
  deck: "collapsed",
  reviews: "collapsed",
  news: "collapsed",
};

let current: Settings = {};

export function applySettings(values: Settings): void {
  current = { ...values };
}

function modeOf(value: unknown, fallback: SectionMode): SectionMode {
  return value === "hidden" || value === "collapsed" || value === "expanded" ? value : fallback;
}

export function sectionMode(section: CollapsibleSection): SectionMode {
  return modeOf(current[SETTING_KEY[section]], DEFAULT_MODE[section]);
}

export function mediaShown(): boolean {
  return current.sectionMedia !== "hidden";
}

export function nonSteamSourcesOn(): boolean {
  return current.nonSteamSources === true;
}

export function uiLanguageSetting(): string {
  return typeof current.uiLanguage === "string" ? current.uiLanguage : "auto";
}

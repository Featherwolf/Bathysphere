// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * "About this game": the store's description as rich text. hostd sanitises it, splits it into
 * readable D-pad stops (1,100 chars, the original's five 220-char blocks) and plays its clips muted
 * from Steam's CDN; a plain-text field is never treated as HTML.
 */
import { RichText, Text, type Child } from "@bathysphere/sdk";
import { t } from "../../i18n/index.js";
import type { AppDetails } from "../../model/types.js";

export function aboutBody(d: AppDetails): Child[] {
  if (d.about.trim()) {
    return [d.aboutFormat === "markdown" ? <RichText key="about-text" format="markdown" html={d.about} chunk={1100} /> : <RichText key="about-text" html={d.about} chunk={1100} />];
  }
  if (d.shortDescription) return [<Text key="about-text" wrap text={d.shortDescription} />];
  return [<Text key="about-text" variant="muted" text={t("description.none")} />];
}

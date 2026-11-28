// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** "Features & details": genre and category pills, facts, the Metacritic link and the languages. */
import { Field, List, ListItem, RichText, Tags, Text, type Child } from "@bathysphere/sdk";
import { t } from "../../i18n/index.js";
import type { AppDetails } from "../../model/types.js";
import { textOf } from "../../util/bounds.js";
import { truncateChars } from "../../util/text.js";
import { openLink } from "../modal.js";

/** SPEC §6.2: 1–64 tags of 1–64 chars. */
function tagItems(d: AppDetails): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of [...d.genres, ...d.categories]) {
    const tag = truncateChars(raw.trim(), 64);
    if (tag && !seen.has(tag)) {
      seen.add(tag);
      out.push(tag);
    }
  }
  return out.slice(0, 64);
}

export function featuresBody(d: AppDetails): Child[] {
  const out: Child[] = [];
  const tags = tagItems(d);
  if (tags.length) out.push(<Tags key="feat-tags" items={tags} />);
  // Values joined from lists (64 developers of up to 1 KiB) can pass the 4 KiB a string may have.
  const field = (key: string, label: string, value: string): Child => (value ? <Field key={key} label={label} value={textOf(value)} /> : null);
  out.push(field("feat-developer", t("features.developer"), d.developers.join(", ")));
  out.push(field("feat-publisher", t("features.publisher"), d.publishers.join(", ")));
  const released = d.releaseDate && d.comingSoon ? t("features.comingSoon", { date: d.releaseDate }) : d.releaseDate;
  out.push(field("feat-released", t("features.released"), released));
  const platforms = [d.platforms.windows && "Windows", d.platforms.mac && "macOS", d.platforms.linux && "Linux / SteamOS"].filter(Boolean).join(" · ");
  out.push(field("feat-platforms", t("features.platforms"), platforms));
  if (d.controllerSupport) {
    out.push(field("feat-controller", t("features.controller"), d.controllerSupport === "full" ? t("features.fullSupport") : t("features.partialSupport")));
  }
  if (d.achievements > 0) out.push(<Field key="feat-achievements" label={t("features.achievements")} number={d.achievements} />);
  const meta = d.metacritic;
  if (meta) {
    out.push(
      meta.url ? (
        <List key="feat-metacritic">
          <ListItem
            key="feat-metacritic-link"
            label={t("features.metacritic")}
            trailing={String(meta.score)}
            icon="external-link"
            actionLabel={t("features.open")}
            onClick={() => openLink(meta.url).then(() => undefined)}
          />
        </List>
      ) : (
        <Field key="feat-metacritic" label={t("features.metacritic")} value={String(meta.score)} />
      ),
    );
  }
  if (d.price) {
    const price = d.price.discount > 0 ? t("features.priceDiscount", { price: d.price.final, discount: d.price.discount }) : d.price.final;
    out.push(field("feat-price", t("features.price"), price));
  }
  if (d.languagesHtml.trim()) {
    out.push(<Text key="feat-languages-label" variant="caption" text={t("features.languages")} />);
    out.push(<RichText key="feat-languages" html={d.languagesHtml} chunk={0} />);
  }
  return out;
}

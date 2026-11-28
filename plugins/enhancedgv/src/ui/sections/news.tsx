// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** Update history: one row per post with its feed and date; a row opens the post. */
import { List, ListItem, Skeleton, Text, type Child } from "@bathysphere/sdk";
import { t } from "../../i18n/index.js";
import type { Part } from "../../model/games.js";
import type { News } from "../../model/types.js";
import { safePlaceholder } from "../../util/text.js";
import type { DetailOpener } from "../detail.js";

export function newsBody(part: Part<News>, provider: boolean, detail: DetailOpener): Child[] {
  // A Switch game's history comes from a slow site; say so instead of a bare skeleton.
  if (part.status === "loading") return provider ? [<Text key="news-loading" variant="muted" wrap text={t("news.stillLoading")} />] : [<Skeleton key="news-loading" shape="lines" count={3} />];
  if (part.status === "error") return [<Text key="news-failed" variant="muted" text={t("store.sectionFailed")} />];
  const seen = new Set<string>();
  const items = (part.data?.items ?? []).filter((n) => n.gid && !seen.has(n.gid) && seen.add(n.gid));
  if (part.status !== "ok" || !items.length) return [<Text key="news-none" variant="muted" text={t("news.none")} />];
  return [
    <List key="news-list">
      {items.map((item) => {
        const label = safePlaceholder(item.feedlabel);
        const onClick = () => detail.open({ kind: "news", item });
        return item.date > 0 ? (
          <ListItem key={`news-${item.gid}`} label={item.title || label} description={label ? `${label} · {}` : "{}"} date={item.date} dateStyle="medium" onClick={onClick} />
        ) : (
          <ListItem key={`news-${item.gid}`} label={item.title || label} description={label} onClick={onClick} />
        );
      })}
    </List>,
  ];
}

// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The full text of a review or a news item. From a game-page section or a panel it opens in the
 * modal; inside the store-view modal (which already is the plugin's one modal) it replaces the
 * modal's content and adds a Back button.
 */
import { Button, Panel, RichText, Row, Text, type Child, type SurfaceRef, type Element } from "@bathysphere/sdk";
import { t } from "../i18n/index.js";
import type { NewsItem, ReviewItem } from "../model/types.js";
import { safePlaceholder } from "../util/text.js";
import { siteName } from "../util/url.js";
import { drawable } from "./fallback.js";
import { openLink, openModal } from "./modal.js";

export type Detail = { kind: "review"; review: ReviewItem } | { kind: "news"; item: NewsItem };

export interface DetailOpener {
  open(detail: Detail): void | Promise<void>;
}

/** Recommended/hours/Deck/Early Access/date: the line above a review, on its card and in full. */
export function reviewMeta(r: ReviewItem, key: string): Element {
  return (
    <Row key={key} wrap gap={2}>
      <Text icon={r.votedUp ? "thumbs-up" : "thumbs-down"} tone={r.votedUp ? "good" : "bad"} text={r.votedUp ? t("reviews.recommended") : t("reviews.notRecommended")} />
      <Text variant="caption" text={t("reviews.hoursPlayed")} number={r.playtimeHours} />
      {r.deckHours > 0 ? (
        <Text variant="caption" icon="gamepad" text={t("reviews.onDeckHours")} number={r.deckHours} />
      ) : (
        r.steamDeck && <Text variant="caption" icon="gamepad" text={t("reviews.onDeck")} />
      )}
      {r.earlyAccess && <Text variant="caption" text={t("reviews.earlyAccess")} />}
      {r.timestamp > 0 && <Text variant="caption" date={r.timestamp} dateStyle="medium" />}
    </Row>
  );
}

/** "1 person found this helpful" / "{} people found this helpful", or nothing. */
export function helpfulLine(r: ReviewItem, key: string): Child {
  if (r.votesUp <= 0) return null;
  return r.votesUp === 1 ? <Text key={key} variant="muted" text={t("reviews.helpfulOne")} /> : <Text key={key} variant="muted" text={t("reviews.helpfulMany")} number={r.votesUp} />;
}

function detailTitle(d: Detail): string {
  if (d.kind === "news") return d.item.title || d.item.feedlabel;
  return d.review.votedUp ? t("reviews.recommended") : t("reviews.notRecommended");
}

/** The nodes of a detail view. `afterOpen` runs when the user opened the article's link. */
export function detailBody(d: Detail, afterOpen: () => Promise<void>): Child[] {
  if (d.kind === "review") {
    const r = d.review;
    return [
      reviewMeta(r, "detail-meta"),
      helpfulLine(r, "detail-helpful"),
      r.text ? <RichText key="detail-text" format="bbcode" html={r.text} chunk={1320} /> : <Text key="detail-text" variant="muted" text={t("reviews.noText")} />,
    ];
  }
  const item = d.item;
  const label = safePlaceholder(item.feedlabel);
  return [
    item.date > 0 ? <Text key="detail-meta" variant="caption" text={label ? `${label} · {}` : "{}"} date={item.date} /> : label && <Text key="detail-meta" variant="caption" text={label} />,
    item.html.trim() ? <RichText key="detail-text" html={item.html} chunk={1320} /> : <Text key="detail-text" variant="muted" text={t("news.none")} />,
    item.url && (
      <Button
        key="detail-open"
        icon="external-link"
        label={item.excerpt ? t("news.readFullArticle", { site: siteName(item.url) }) : t("news.viewOnline")}
        onClick={async () => {
          // Close first: the page opens behind the modal otherwise, which reads as if nothing happened.
          if (await openLink(item.url)) await afterOpen();
        }}
      />
    ),
  ];
}

/** Details opened in the plugin's modal over `parent`, replacing a detail already open. */
export function modalDetailOpener(parent: SurfaceRef): DetailOpener {
  return {
    async open(d) {
      await openModal(parent, (m) => drawable(<Panel title={detailTitle(d)}>{detailBody(d, () => m.close())}</Panel>));
    },
  };
}

/** A detail shown inside the store-view modal, with a Back button to the store view. */
export function inPlaceDetail(d: Detail, back: () => void): Element {
  return (
    <Panel title={detailTitle(d)}>
      {detailBody(d, async () => back())}
      <Button key="detail-back" icon="chevron-left" label={t("common.back")} onClick={back} />
    </Panel>
  );
}

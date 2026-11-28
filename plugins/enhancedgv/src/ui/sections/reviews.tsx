// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Reviews: the store page's score rows, the positive share, filter chips (always newest first) and
 * up to ten review cards; a card opens the full review.
 */
import { Card, Chips, Field, Progress, Row, Skeleton, Text, type Child, type Element } from "@bathysphere/sdk";
import { t, tMaybe } from "../../i18n/index.js";
import { chipPart, loadChip, type Part } from "../../model/games.js";
import type { ReviewItem, Reviews, ReviewScore } from "../../model/types.js";
import { REVIEW_CHIPS, type ReviewChip } from "../../steam/reviews.js";
import { bbcodePreview, safePlaceholder } from "../../util/text.js";
import { Lru } from "../../util/lru.js";
import { helpfulLine, reviewMeta, type DetailOpener } from "../detail.js";

const CHIP_LABEL = {
  all: "reviews.chipAll",
  positive: "reviews.chipPositive",
  negative: "reviews.chipNegative",
  deck: "reviews.chipDeck",
} as const;

/** The chip each view shows (a view is one surface instance or modal). */
const selected = new Lru<string, ReviewChip>(32);

export function chipOf(viewId: string): ReviewChip {
  return selected.get(viewId) ?? "all";
}

/** Store language names ("brazilian") for the "<Language> Reviews" row; the capitalised code otherwise. */
function languageName(code: string): string {
  return tMaybe(`lang.${code.toLowerCase()}`) ?? code.charAt(0).toUpperCase() + code.slice(1);
}

/** The positive share of the total, 0–1 (`progress.value`'s range) even when Steam's counts disagree. */
function positiveShare(s: ReviewScore): number {
  return s.total > 0 ? Math.min(1, s.positive / s.total) : 0;
}

/** One score row: Steam's text, and when Steam rates it, the positive share of the total. */
function scoreRow(key: string, label: string, s: ReviewScore): Element {
  if (s.score > 0 && s.total > 0) {
    const pct = Math.round(positiveShare(s) * 100);
    return <Field key={key} label={label} value={`${safePlaceholder(s.desc || t("reviews.noScore"))} · ${t("reviews.pctOf", { pct })}`} number={s.total} />;
  }
  return <Field key={key} label={label} value={s.desc || t("reviews.noScore")} />;
}

function card(r: ReviewItem, detail: DetailOpener): Element {
  return (
    <Card key={`review-${r.id}`} tone={r.votedUp ? "good" : "bad"} clampLines={5} actionLabel={t("reviews.readFullAction")} onClick={() => detail.open({ kind: "review", review: r })}>
      {reviewMeta(r, `review-${r.id}-meta`)}
      {r.text && <Text key={`review-${r.id}-text`} wrap text={bbcodePreview(r.text)} />}
      {helpfulLine(r, `review-${r.id}-helpful`)}
    </Card>
  );
}

function cards(list: ReviewItem[], detail: DetailOpener): Child[] {
  const seen = new Set<string>();
  const unique = list.filter((r) => r.id && !seen.has(r.id) && seen.add(r.id));
  if (!unique.length) return [<Text key="reviews-empty" variant="muted" text={t("reviews.emptyFilter")} />];
  return unique.slice(0, 10).map((r) => card(r, detail));
}

export function reviewsBody(part: Part<Reviews>, appid: number, viewId: string, detail: DetailOpener): Child[] {
  if (part.status === "loading") return [<Skeleton key="reviews-loading" shape="lines" count={4} />];
  if (part.status === "error") return [<Text key="reviews-failed" variant="muted" text={t("store.sectionFailed")} />];
  const rv = part.data;
  if (part.status !== "ok" || !rv) return [<Text key="reviews-none" variant="muted" text={t("reviews.none")} />];
  const s = rv.summary;
  const out: Child[] = [scoreRow("reviews-all", t("reviews.all"), s)];
  if (rv.recent && rv.recent.total > 0) out.push(scoreRow("reviews-recent", t("reviews.recent"), rv.recent));
  if (rv.deck && rv.deck.total > 0) out.push(scoreRow("reviews-deck", t("reviews.deckPlayers"), rv.deck));
  const ls = rv.langSummary;
  if (ls && ls.total > 0 && ls.total !== s.total) out.push(scoreRow("reviews-lang", t("reviews.langReviews", { lang: languageName(rv.lang) }), ls));
  if (s.total > 0) {
    out.push(<Progress key="reviews-bar" value={positiveShare(s)} tone="good" />);
    out.push(
      <Row key="reviews-counts" gap={3}>
        <Text variant="caption" text={t("reviews.upCount")} number={s.positive} />
        <Text variant="caption" text={t("reviews.downCount")} number={s.negative} />
      </Row>,
    );
  }
  const chip = chipOf(viewId);
  out.push(
    <Chips
      key="reviews-chips"
      value={chip}
      options={REVIEW_CHIPS.map((c) => ({ value: c, label: t(CHIP_LABEL[c]) }))}
      onChange={(v) => {
        const next = (REVIEW_CHIPS as readonly string[]).includes(v) ? (v as ReviewChip) : "all";
        selected.set(viewId, next);
        if (next !== "all") void loadChip(appid, next);
      }}
    />,
  );
  if (chip === "all") return [...out, ...cards(rv.list, detail)];
  let filtered = chipPart(appid, chip);
  if (!filtered) {
    void loadChip(appid, chip); // after a cache clear
    filtered = chipPart(appid, chip);
  }
  if (!filtered || filtered.status === "loading") return [...out, <Skeleton key="reviews-chip-loading" shape="lines" count={3} />];
  if (filtered.status === "error") return [...out, <Text key="reviews-chip-failed" variant="muted" text={t("store.sectionFailed")} />];
  return [...out, ...cards(filtered.data ?? [], detail)];
}

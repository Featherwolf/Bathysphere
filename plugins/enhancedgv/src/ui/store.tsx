// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The store panel, shared by the game-page section, the per-game page in Home and the store-view
 * modal: a header row, "What's this game about?", the media gallery (or the header art), and the
 * collapsible sections the settings ask for. Before the details land it is a loading placeholder
 * that is itself a focus stop, so the D-pad lands on the panel instead of skipping it.
 */
import { Callout, Image, MediaGallery, Row, Section, Skeleton, Text, type Child, type Element } from "@bathysphere/sdk";
import { t } from "../i18n/index.js";
import type { GameState, Part } from "../model/games.js";
import { COLLAPSIBLE_SECTIONS, mediaShown, sectionMode, type CollapsibleSection } from "../model/settings.js";
import type { Provider } from "../model/types.js";
import type { Resolution } from "../resolve/matches.js";
import { galleryItems } from "../steam/media.js";
import { labelOf } from "../util/bounds.js";
import { imageUrl } from "../util/url.js";
import type { DetailOpener } from "./detail.js";
import { aboutBody } from "./sections/about.js";
import { categoryLabel, deckBadge, deckBody } from "./sections/deck.js";
import { featuresBody } from "./sections/features.js";
import { newsBody } from "./sections/news.js";
import { reviewsBody } from "./sections/reviews.js";

export interface StoreView {
  /** The surface instance or modal showing it (keeps the review chip per view). */
  viewId: string;
  state: GameState;
  detail: DetailOpener;
}

const SECTION_TITLE = {
  about: "store.sectionAbout",
  features: "store.sectionFeatures",
  deck: "store.sectionDeck",
  reviews: "store.sectionReviews",
  news: "store.sectionNews",
} as const;

export function providerLabel(p: Provider): string {
  return t(p === "igdb" ? "provider.igdb" : p === "hasheous" ? "provider.hasheous" : "provider.steam");
}

/** The placeholder while the game resolves or its details load (an approximation of the loaded layout). */
export function loadingBody(): Child[] {
  const shown = COLLAPSIBLE_SECTIONS.filter((s) => sectionMode(s) !== "hidden").length;
  return [
    <Callout key="status" text={t("common.loading")} focusStop />,
    mediaShown() && <Skeleton key="loading-hero" shape="hero" />,
    mediaShown() && <Skeleton key="loading-strip" shape="strip" />,
    sectionMode("about") !== "hidden" && <Skeleton key="loading-lines" shape="lines" count={4} />,
    <Skeleton key="loading-bars" shape="bars" count={Math.max(1, Math.min(12, shown || 3))} />,
  ];
}

/**
 * The panel of a game with no store page to show: nothing for "Leave unmatched", "couldn't check"
 * when finding one failed for now (it is tried again by itself), else how to pick one.
 */
export function unmatchedBody(res: Resolution): Child[] {
  if (res.reason === "cleared") return [];
  if (res.transient) return [<Callout key="status" tone="warn" focusStop text={t("store.checkFailed", { why: labelOf(res.reason ?? "") })} />];
  return [<Callout key="status" tone="neutral" focusStop text={t("store.notMatchedYet")} />];
}

export function unavailableBody(why: string): Child[] {
  return [<Callout key="status" tone="warn" focusStop text={t("store.unavailable", { why: labelOf(why) })} />];
}

function sectionNode(id: CollapsibleSection, subtitle: string | undefined, body: Child[]): Element {
  const props = { key: id, collapsible: true, title: t(SECTION_TITLE[id]), defaultOpen: sectionMode(id) === "expanded" };
  return subtitle ? <Section {...props} subtitle={subtitle}>{body}</Section> : <Section {...props}>{body}</Section>;
}

/** The store panel's nodes for a game whose details are being fetched or have landed. */
export function storeBody(v: StoreView): Child[] {
  const { state } = v;
  const details = state.details;
  if (details.status === "loading") return loadingBody();
  const d = details.data;
  if (details.status !== "ok" || !d) return unavailableBody(details.error || t("store.noStoreData"));

  const provider = state.ref.provider;
  const reviews = state.reviews.status === "ok" ? state.reviews.data : undefined;
  const deck = state.deck.status === "ok" ? state.deck.data : undefined;
  // A non-Steam listing says where it came from: no reviews or Deck rating are to be expected.
  const sourceNote =
    provider === "steam" ? "" : d.igdbEnriched && provider !== "igdb" ? t("store.viaProviderIgdb", { provider: providerLabel(provider) }) : t("store.viaProvider", { provider: providerLabel(provider) });
  const header: Child[] = [
    reviews?.summary.desc && <Text key="header-reviews" variant="caption" text={reviews.summary.desc} />,
    sourceNote && <Text key="header-source" variant="muted" text={sourceNote} />,
    deck && deckBadge(deck, "header-deck"),
  ].filter(Boolean);

  const out: Child[] = [];
  if (header.length) out.push(<Row key="header" wrap gap={2}>{header}</Row>);
  if (d.shortDescription) out.push(<Callout key="short" title={t("store.whatsThisAbout")} text={d.shortDescription} focusStop />);
  if (mediaShown()) {
    const items = galleryItems(d);
    const art = imageUrl(d.headerImage);
    if (items.length) out.push(<MediaGallery key="media" items={items} dwellMs={5000} />);
    else if (art) out.push(<Image key="media-art" src={art} alt={d.name} size="hero" fit="contain" zoomable />);
  }

  const pending = (p: Part<unknown>): string | undefined => (p.status === "loading" ? "…" : undefined);
  for (const id of COLLAPSIBLE_SECTIONS) {
    if (sectionMode(id) === "hidden") continue;
    switch (id) {
      case "about":
        out.push(sectionNode(id, undefined, aboutBody(d)));
        break;
      case "features":
        out.push(sectionNode(id, undefined, featuresBody(d)));
        break;
      case "deck":
        out.push(sectionNode(id, deck ? categoryLabel(deck.category) : pending(state.deck), deckBody(state.deck)));
        break;
      case "reviews":
        out.push(sectionNode(id, reviews?.summary.desc || pending(state.reviews), reviewsBody(state.reviews, state.ref.id, v.viewId, v.detail)));
        break;
      case "news": {
        const items = state.news.status === "ok" ? state.news.data?.items.length : undefined;
        out.push(sectionNode(id, items !== undefined ? String(items) : pending(state.news), newsBody(state.news, provider !== "steam", v.detail)));
        break;
      }
    }
  }
  return out;
}

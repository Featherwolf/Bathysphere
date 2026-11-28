// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** The data shapes the fetchers produce and the store panel draws. */

/** Where a game's content comes from: the Steam store, or a non-Steam metadata source. */
export type Provider = "steam" | "hasheous" | "igdb";

export interface Ref {
  provider: Provider;
  id: number;
}

/** "steam:570", "igdb:1103": the key of every per-game cache (ids of two sources can collide). */
export function refKey(ref: Ref): string {
  return `${ref.provider}:${ref.id}`;
}

export interface VideoSource {
  url: string;
  type?: string;
}

export interface Movie {
  id: number;
  name: string;
  thumb: string;
  /** Progressive files in the order to try (VP9 WebM first), at most 8. */
  sources: VideoSource[];
  /** A DASH manifest (AV1 first) for trailers with no progressive files. */
  dash: string;
}

export interface Screenshot {
  id: number;
  thumb: string;
  full: string;
}

export interface AppDetails {
  name: string;
  /** Plain text (Steam's HTML entities decoded). */
  shortDescription: string;
  /** The long description, and the format the host should read it in ("" when there is none). */
  about: string;
  aboutFormat: "html" | "markdown";
  headerImage: string;
  developers: string[];
  publishers: string[];
  releaseDate: string;
  comingSoon: boolean;
  website: string;
  controllerSupport: string;
  platforms: { windows: boolean; mac: boolean; linux: boolean };
  genres: string[];
  categories: string[];
  screenshots: Screenshot[];
  movies: Movie[];
  metacritic: { score: number; url: string } | null;
  price: { final: string; discount: number } | null;
  achievements: number;
  /** Steam's supported-languages HTML. */
  languagesHtml: string;
  /** Non-Steam: the IGDB id the listing maps to (0 = none), and whether IGDB added to it. */
  igdbId: number;
  igdbEnriched: boolean;
}

export interface ReviewScore {
  desc: string;
  /** Steam's 0–9 rating; 0 means too few reviews to rate. */
  score: number;
  positive: number;
  negative: number;
  total: number;
}

export interface ReviewItem {
  id: string;
  votedUp: boolean;
  text: string;
  playtimeHours: number;
  /** Unix seconds; 0 when unknown. */
  timestamp: number;
  votesUp: number;
  steamDeck: boolean;
  deckHours: number;
  earlyAccess: boolean;
}

export interface ReviewList {
  list: ReviewItem[];
  /** The language the list is in (English after the fallback). */
  lang: string;
  summary: ReviewScore;
}

export interface Reviews {
  summary: ReviewScore;
  recent: ReviewScore | null;
  deck: ReviewScore | null;
  /** The score in the user's language, when the list is in it. */
  langSummary: ReviewScore | null;
  lang: string;
  list: ReviewItem[];
}

export interface NewsItem {
  gid: string;
  title: string;
  html: string;
  /** Unix seconds; 0 when unknown. */
  date: number;
  /** https only, else "". */
  url: string;
  feedlabel: string;
  /** `html` is part of the article at `url` (perfectly-nintendo.com: its newest releases). */
  excerpt: boolean;
}

export interface News {
  items: NewsItem[];
}

export interface DeckNote {
  /** Steam's result: 4 pass, 3 caution, 2 fail, anything else informational. */
  displayType: number;
  /** The check's token (last part of Steam's loc_token), for `deck.note.<token>`. */
  token: string;
}

export interface Deck {
  /** 0 Unknown, 1 Unsupported, 2 Playable, 3 Verified. */
  category: number;
  notes: DeckNote[];
}

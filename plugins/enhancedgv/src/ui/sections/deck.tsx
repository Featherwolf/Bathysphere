// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** Steam Deck compatibility: the rating badge and each check, marked pass, caution, fail or info. */
import { Badge, Skeleton, Text, type Child, type IconName, type Tone, type Element } from "@bathysphere/sdk";
import { t, tMaybe } from "../../i18n/index.js";
import type { Part } from "../../model/games.js";
import type { Deck } from "../../model/types.js";
import { splitWords } from "../../util/text.js";

const CATEGORY: Record<number, { tone: Tone; icon: IconName }> = {
  0: { tone: "neutral", icon: "deck-unknown" },
  1: { tone: "bad", icon: "deck-unsupported" },
  2: { tone: "warn", icon: "deck-playable" },
  3: { tone: "good", icon: "deck-verified" },
};

/** Steam's result per check: 4 passed, 3 caution, 2 failed, anything else informational. */
const RESULT: Record<number, { tone: Tone; icon: IconName }> = {
  4: { tone: "good", icon: "check" },
  3: { tone: "warn", icon: "warning" },
  2: { tone: "bad", icon: "close" },
};

export function categoryLabel(category: number): string {
  return tMaybe(`deck.cat.${category}`) ?? tMaybe("deck.cat.0")!;
}

export function deckBadge(deck: Deck, key: string): Element {
  const c = CATEGORY[deck.category] ?? CATEGORY[0]!;
  return <Badge key={key} text={t("deck.label", { label: categoryLabel(deck.category) })} tone={c.tone} icon={c.icon} />;
}

export function deckBody(part: Part<Deck>): Child[] {
  if (part.status === "loading") return [<Skeleton key="deck-loading" shape="lines" count={2} />];
  if (part.status === "error") return [<Text key="deck-failed" variant="muted" text={t("store.sectionFailed")} />];
  const deck = part.data;
  if (part.status !== "ok" || !deck) return [<Text key="deck-none" variant="muted" text={t("deck.none")} />];
  return [
    deckBadge(deck, "deck-badge"),
    ...deck.notes
      .filter((n) => n.token)
      .map((n, i) => {
        const mark = RESULT[n.displayType] ?? { tone: "neutral" as const, icon: "info" as const };
        return <Text key={`deck-note-${i}`} wrap icon={mark.icon} tone={mark.tone} text={tMaybe(`deck.note.${n.token}`) ?? splitWords(n.token)} />;
      }),
  ];
}

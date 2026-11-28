// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** What a surface shows when its own tree cannot be drawn. */
import { Callout, Panel, serializeTree, type Element } from "@bathysphere/sdk";
import { t } from "../i18n/index.js";
import { labelOf } from "../util/bounds.js";
import { logWarn } from "../util/log.js";

/** A tree for a render that failed in plugin code: a warning instead of the host's error card. */
export function renderFailedTree(e: unknown): Element {
  return (
    <Panel title={t("store.title")}>
      <Callout key="status" tone="warn" text={t("store.renderFailed", { error: labelOf(e instanceof Error ? e.message : String(e)) })} />
    </Panel>
  );
}

/**
 * `tree`, or the warning above when it breaks a SPEC §6.3 limit. Replies are bounded where they are
 * parsed; this is the net under that. The SDK refuses such a tree, and on a push it only logs the
 * refusal, so the view would stay on its previous tree (often the loading skeleton) with no word why.
 */
export function drawable(tree: Element): Element {
  try {
    serializeTree(tree);
    return tree;
  } catch (e) {
    logWarn(`a tree broke a UI limit and was replaced: ${e instanceof Error ? e.message : String(e)}`);
    return renderFailedTree(e);
  }
}

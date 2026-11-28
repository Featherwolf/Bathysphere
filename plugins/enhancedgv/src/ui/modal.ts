// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The plugin's one modal (SPEC §5.3 allows one at a time). Opening another closes the current one
 * first, and opens run one after another, so a second press never fails with EBUSY: not even one
 * made while the first modal is still opening, when there is no handle yet to close.
 */
import { host, type ModalHandle, type ModalRender, type SurfaceRef } from "@bathysphere/sdk";
import { KeyedMutex } from "../util/async.js";
import { logWarn } from "../util/log.js";

let current: ModalHandle | undefined;
let seq = 0;
const opens = new KeyedMutex();

/** A view id for a modal's dependency tracking. */
export function nextModalViewId(): string {
  return `modal:${++seq}`;
}

export function openModal(parent: SurfaceRef, render: ModalRender): Promise<ModalHandle> {
  return opens.run("modal", async () => {
    if (current?.isOpen) await current.close().catch(() => undefined);
    current = await host.ui.modal.open(parent, render);
    return current;
  });
}

/** Opens an https link through the host's sheet; false when it was not opened (or refused). */
export async function openLink(url: string): Promise<boolean> {
  try {
    return await host.ui.openUrl(url);
  } catch (e) {
    logWarn(`open link refused: ${e instanceof Error ? e.message : String(e)}`);
    return false;
  }
}

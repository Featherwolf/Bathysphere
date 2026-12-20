// SPDX-License-Identifier: MIT
/**
 * Steam's texts as `LocalizationManager.m_mapTokens` holds them (SPEC §5.6): a key read for the first time is asked of
 * the host (`steam.texts.get`), and the plugin's surfaces draw again once texts arrive.
 */
import { bg, broker } from "./renderer.js";

const KEY = /^[A-Za-z0-9_.-]{1,128}$/;
let wanted: string[] = [];
const asked = new Set<string>();
/** Draws the open surfaces again (the loader's). */
export const drawAgain = { run: () => {} };

class Texts extends Map<string, string> {
  override get(key: string) {
    if (!super.has(key) && KEY.test(key) && !asked.has(key)) {
      asked.add(key);
      if (wanted.push(key) === 1) queueMicrotask(ask);
    }
    return super.get(key);
  }
}
export const texts = new Texts();

function ask() {
  const keys = wanted.splice(0, 64);
  if (wanted.length) queueMicrotask(ask);
  bg(
    broker("steam.texts.get", { keys }).then(({ texts: got }: { texts: Record<string, string> }) => {
      for (const [k, v] of Object.entries(got)) texts.set(k, v);
      if (Object.keys(got).length) drawAgain.run();
    }, () => keys.forEach((k) => asked.delete(k))), // asked again when next read
  );
}

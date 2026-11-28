// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Reply bodies larger than the 768 KiB a reply may carry inline (SPEC §5.2): `net.fetch` saves them
 * to a file under `tmp/`, read back here in ranges that fit the inline rule and then deleted.
 */
import { host } from "@bathysphere/sdk";
import { sleep } from "../util/async.js";

const READ_CHUNK = 512 * 1024;
/** Temp files live here; leftovers from an interrupted run are removed by the cache cleanup. */
export const TMP_DIR = "tmp";
let tmpSeq = 0;

/** A fresh temp file path for a body to be saved to (`tmp/page-1.html`). */
export function tmpPath(name: string, ext: string): string {
  return `${TMP_DIR}/${name}-${++tmpSeq}.${ext}`;
}

/** How many leading bytes of `b` end on a whole UTF-8 sequence (a range can cut one in two). */
function wholeSequences(b: Uint8Array): number {
  for (let i = b.length - 1; i >= 0 && i >= b.length - 4; i--) {
    const c = b[i]!;
    if ((c & 0xc0) === 0x80) continue; // a continuation byte: look further back for its lead
    const need = c >= 0xf0 ? 4 : c >= 0xe0 ? 3 : c >= 0xc0 ? 2 : 1;
    return i + need > b.length ? i : b.length;
  }
  return b.length;
}

/**
 * A saved body as text, then the file deleted. Each range is decoded as it arrives (a sequence cut
 * by the range end waits for the next one), with a yield after it, so a body of several MiB never
 * holds the sandbox for long.
 */
export async function readSaved(path: string, size: number): Promise<string> {
  try {
    const decoder = new TextDecoder();
    const text: string[] = [];
    let carry = new Uint8Array(0);
    for (let offset = 0; offset < size; offset += READ_CHUNK) {
      const got = await host.fs.readBytes(path, { offset, length: Math.min(READ_CHUNK, size - offset) });
      const bytes = new Uint8Array(carry.length + got.length);
      bytes.set(carry);
      bytes.set(got, carry.length);
      const whole = wholeSequences(bytes);
      text.push(decoder.decode(bytes.subarray(0, whole)));
      carry = bytes.slice(whole);
      await sleep(0);
    }
    if (carry.length) text.push(decoder.decode(carry));
    return text.join("");
  } finally {
    await discardSaved(path);
  }
}

/** Deletes a saved body that will not be read. */
export async function discardSaved(path: string): Promise<void> {
  await host.fs.delete(path).catch(() => undefined);
}

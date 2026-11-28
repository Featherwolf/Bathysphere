// SPDX-License-Identifier: MIT
/**
 * Source positions for JSON Pointers in a JSON text, and duplicate object keys (which
 * `JSON.parse` and serde_json both resolve silently to the last one, hiding the first).
 * Only call it on text that `JSON.parse` accepts.
 */

export interface Pos {
  line: number;
  column: number;
}

export interface JsonLocations {
  /** Position of each value (and of the key, for object members) by JSON Pointer. */
  at: Map<string, Pos>;
  duplicates: { pointer: string; pos: Pos }[];
}

const esc = (k: string) => k.replace(/~/g, "~0").replace(/\//g, "~1");

export function jsonLocations(text: string): JsonLocations {
  const at = new Map<string, Pos>();
  const duplicates: { pointer: string; pos: Pos }[] = [];
  let i = 0;
  let line = 1;
  let col = 1;
  const pos = (): Pos => ({ line, column: col });
  const adv = (n = 1) => {
    for (let k = 0; k < n; k++) {
      if (text[i] === "\n") {
        line++;
        col = 1;
      } else col++;
      i++;
    }
  };
  const ws = () => {
    while (i < text.length && /[ \t\r\n﻿]/.test(text[i]!)) adv();
  };
  const str = (): string => {
    const start = i;
    adv(); // opening quote
    while (i < text.length && text[i] !== '"') adv(text[i] === "\\" ? 2 : 1);
    adv(); // closing quote
    return JSON.parse(text.slice(start, i)) as string;
  };
  const value = (ptr: string, keyPos?: Pos): void => {
    ws();
    if (!at.has(ptr)) at.set(ptr, keyPos ?? pos());
    const c = text[i];
    if (c === "{") {
      adv();
      const seen = new Set<string>();
      ws();
      if (text[i] === "}") return adv();
      for (;;) {
        ws();
        const kp = pos();
        const k = str();
        const child = `${ptr}/${esc(k)}`;
        if (seen.has(k)) duplicates.push({ pointer: child, pos: kp });
        seen.add(k);
        ws();
        adv(); // ':'
        value(child, kp);
        ws();
        if (text[i] === ",") adv();
        else return adv(); // '}'
      }
    }
    if (c === "[") {
      adv();
      ws();
      if (text[i] === "]") return adv();
      for (let n = 0; ; n++) {
        value(`${ptr}/${n}`);
        ws();
        if (text[i] === ",") adv();
        else return adv(); // ']'
      }
    }
    if (c === '"') {
      str();
      return;
    }
    while (i < text.length && /[^,\]}\s]/.test(text[i]!)) adv();
  };
  value("");
  return { at, duplicates };
}

/** The position for `pointer`, or of its closest existing parent. */
export function positionOf(locs: JsonLocations, pointer: string): Pos | undefined {
  let p = pointer;
  for (;;) {
    const hit = locs.at.get(p);
    if (hit) return hit;
    if (p === "") return undefined;
    p = p.slice(0, p.lastIndexOf("/"));
  }
}

// SPDX-License-Identifier: MIT
/**
 * Text edits on one source file that keep everything the codemod does not touch byte for byte
 * (comments, blank lines, formatting), like magic-string.
 *
 * Edits are replacements of `[start, end)` and insertions at a position. A replacement supersedes
 * every edit inside its range (insertions at its two ends included), so an outer edit is built from
 * {@link Rewriter.text} of its range, which returns the original text with the inner edits applied.
 * Visit inner nodes first. Partly overlapping replacements are a bug and throw.
 */
export interface Edit {
  readonly start: number;
  readonly end: number;
  readonly text: string;
  /** Creation order: insertions at one position keep it. */
  readonly seq: number;
}

export class Rewriter {
  readonly source: string;
  #edits: Edit[] = [];
  #seq = 0;

  constructor(source: string) {
    this.source = source;
  }

  get edits(): readonly Edit[] {
    return this.#edits;
  }

  /** Replaces `[start, end)` with `text`; edits inside the range are superseded. */
  replace(start: number, end: number, text: string): void {
    this.#check(start, end);
    for (const e of this.#edits) {
      const inside = e.start >= start && e.end <= end;
      const disjoint = e.end <= start || e.start >= end;
      if (!inside && !disjoint && !(e.start === e.end)) {
        throw new Error(`edit ${start}..${end} partly overlaps edit ${e.start}..${e.end}`);
      }
    }
    this.#edits = this.#edits.filter((e) => !(e.start >= start && e.end <= end));
    this.#edits.push({ start, end, text, seq: this.#seq++ });
  }

  /** Inserts `text` at `pos`, after earlier insertions there. */
  insert(pos: number, text: string): void {
    this.#check(pos, pos);
    this.#edits.push({ start: pos, end: pos, text, seq: this.#seq++ });
  }

  remove(start: number, end: number): void {
    this.replace(start, end, "");
  }

  /** Is there an edit inside `[start, end)`? */
  touched(start: number, end: number): boolean {
    return this.#edits.some((e) => e.start >= start && e.end <= end);
  }

  /** The text of `[start, end)` with the edits inside it applied. */
  text(start: number, end: number): string {
    this.#check(start, end);
    return apply(
      this.source,
      this.#edits.filter((e) => e.start >= start && e.end <= end),
      start,
      end,
    );
  }

  /** The whole file with every edit applied. */
  toString(): string {
    return apply(this.source, this.#edits, 0, this.source.length);
  }

  #check(start: number, end: number): void {
    if (!(Number.isInteger(start) && Number.isInteger(end)) || start < 0 || end < start || end > this.source.length) {
      throw new RangeError(`bad edit range ${start}..${end} (source is ${this.source.length} chars)`);
    }
  }
}

function apply(source: string, edits: readonly Edit[], from: number, to: number): string {
  const ordered = [...edits].sort((a, b) => {
    if (a.start !== b.start) return a.start - b.start;
    const ai = a.start === a.end ? 0 : 1;
    const bi = b.start === b.end ? 0 : 1;
    return ai - bi || a.seq - b.seq;
  });
  let out = "";
  let pos = from;
  for (const e of ordered) {
    if (e.start < pos) throw new Error(`overlapping edits at ${e.start}`);
    out += source.slice(pos, e.start) + e.text;
    pos = e.end;
  }
  return out + source.slice(pos, to);
}

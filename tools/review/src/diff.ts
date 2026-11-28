// SPDX-License-Identifier: GPL-2.0-or-later
// Line diff (Myers O(ND)) for update reviews: which lines of the new version are new or changed,
// and a unified diff for the LLM bundle and the report. No git or external tools needed.

export type Op = { kind: "equal" | "add" | "del"; a: number; b: number; text: string };

/** Myers diff of two line arrays. `a`/`b` in the result are 0-based indexes into old/new. */
export function diffLines(oldLines: string[], newLines: string[], maxD = 20000): Op[] {
  const n = oldLines.length, m = newLines.length;
  // Trim common prefix/suffix (cheap and keeps the core search small).
  let pre = 0;
  while (pre < n && pre < m && oldLines[pre] === newLines[pre]) pre++;
  let suf = 0;
  while (suf < n - pre && suf < m - pre && oldLines[n - 1 - suf] === newLines[m - 1 - suf]) suf++;
  const A = oldLines.slice(pre, n - suf), B = newLines.slice(pre, m - suf);
  const core = myers(A, B, maxD);
  const ops: Op[] = [];
  for (let i = 0; i < pre; i++) ops.push({ kind: "equal", a: i, b: i, text: oldLines[i]! });
  for (const o of core) ops.push({ kind: o.kind, a: o.a + pre, b: o.b + pre, text: o.text });
  for (let i = 0; i < suf; i++) ops.push({ kind: "equal", a: n - suf + i, b: m - suf + i, text: oldLines[n - suf + i]! });
  return ops;
}

function myers(A: string[], B: string[], maxD: number): Op[] {
  const n = A.length, m = B.length;
  if (n === 0) return B.map((t, j) => ({ kind: "add", a: 0, b: j, text: t }));
  if (m === 0) return A.map((t, i) => ({ kind: "del", a: i, b: 0, text: t }));
  const max = Math.min(n + m, maxD);
  const off = max + 1;
  let v: Int32Array<ArrayBufferLike> = new Int32Array(2 * max + 3);
  const trace: Int32Array<ArrayBufferLike>[] = [];
  let found = false;
  outer: for (let d = 0; d <= max; d++) {
    trace.push(v.slice());
    for (let k = -d; k <= d; k += 2) {
      let x: number;
      if (k === -d || (k !== d && v[off + k - 1]! < v[off + k + 1]!)) x = v[off + k + 1]!;
      else x = v[off + k - 1]! + 1;
      let y = x - k;
      while (x < n && y < m && A[x] === B[y]) { x++; y++; }
      v[off + k] = x;
      if (x >= n && y >= m) { found = true; trace.push(v.slice()); break outer; }
    }
  }
  if (!found) {
    // Too different to diff cheaply: treat as full replacement.
    return [...A.map((t, i): Op => ({ kind: "del", a: i, b: 0, text: t })), ...B.map((t, j): Op => ({ kind: "add", a: n, b: j, text: t }))];
  }
  // Backtrack.
  const ops: Op[] = [];
  let x = n, y = m;
  for (let d = trace.length - 2; d >= 0 && (x > 0 || y > 0); d--) {
    v = trace[d]!;
    const k = x - y;
    let prevK: number;
    if (k === -d || (k !== d && v[off + k - 1]! < v[off + k + 1]!)) prevK = k + 1;
    else prevK = k - 1;
    const prevX = v[off + prevK]!;
    const prevY = prevX - prevK;
    while (x > prevX && y > prevY) { x--; y--; ops.push({ kind: "equal", a: x, b: y, text: A[x]! }); }
    if (d > 0) {
      if (x === prevX) { y--; ops.push({ kind: "add", a: x, b: y, text: B[y]! }); }
      else { x--; ops.push({ kind: "del", a: x, b: y, text: A[x]! }); }
    }
  }
  while (x > 0 && y > 0) { x--; y--; ops.push({ kind: "equal", a: x, b: y, text: A[x]! }); }
  return ops.reverse();
}

/** 1-based line numbers in the new file that were added or replaced. */
export function changedLines(ops: Op[]): number[] {
  return ops.filter((o) => o.kind === "add").map((o) => o.b + 1);
}

export function unifiedDiff(oldName: string, newName: string, oldText: string, newText: string, context = 3): string {
  const a = oldText.split("\n"), b = newText.split("\n");
  const ops = diffLines(a, b);
  if (ops.every((o) => o.kind === "equal")) return "";
  const out: string[] = [`--- ${oldName}`, `+++ ${newName}`];
  let i = 0;
  while (i < ops.length) {
    if (ops[i]!.kind === "equal") { i++; continue; }
    let start = Math.max(0, i - context);
    let end = i;
    // extend hunk while changes are within 2*context of each other
    let lastChange = i;
    while (end < ops.length) {
      if (ops[end]!.kind !== "equal") lastChange = end;
      else if (end - lastChange > 2 * context) break;
      end++;
    }
    end = Math.min(ops.length, lastChange + context + 1);
    const hunk = ops.slice(start, end);
    const aStart = (hunk.find((o) => o.kind !== "add")?.a ?? hunk[0]!.a) + 1;
    const bStart = (hunk.find((o) => o.kind !== "del")?.b ?? hunk[0]!.b) + 1;
    const aLen = hunk.filter((o) => o.kind !== "add").length, bLen = hunk.filter((o) => o.kind !== "del").length;
    out.push(`@@ -${aStart},${aLen} +${bStart},${bLen} @@`);
    for (const o of hunk) out.push((o.kind === "equal" ? " " : o.kind === "add" ? "+" : "-") + o.text);
    i = end;
    start = end;
  }
  return out.join("\n");
}

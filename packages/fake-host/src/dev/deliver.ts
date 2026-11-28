// SPDX-License-Identifier: MIT
/**
 * An approximation of the trees hostd delivers to renderers (SPEC §6, §6.2, §6.4), for the dev
 * preview: `date`/`number` formatted into the text with `Intl` (hostd uses ICU4X), `data:` image
 * URLs replaced by `data-sha256:<hex>`, and `richText` replaced by `{type, key?, chunk, clamp?,
 * doc}` with a plain-text document (hostd runs a real HTML5 sanitiser; this keeps only the text,
 * split into paragraphs). Not for assertions: tests check the plugin's own trees.
 */
import { createHash } from "node:crypto";

type Obj = Record<string, unknown>;

export interface DeliverOptions {
  locale: string;
  timeZone?: string;
  /** Receives every `data:` URL replaced, by its `data-sha256:` reference. */
  dataRefs?: Map<string, string>;
}

function formatDate(sec: number, style: string, o: DeliverOptions): string {
  try {
    return new Intl.DateTimeFormat(o.locale, { dateStyle: style as "short" | "medium" | "long", ...(o.timeZone ? { timeZone: o.timeZone } : {}) }).format(new Date(sec * 1000));
  } catch {
    return new Date(sec * 1000).toISOString().slice(0, 10);
  }
}

function formatNumber(n: number, o: DeliverOptions): string {
  const r = (Math.sign(n) * Math.round(Math.abs(n) * 100)) / 100;
  try {
    return new Intl.NumberFormat(o.locale, { maximumFractionDigits: 2 }).format(r);
  } catch {
    return String(r);
  }
}

function dataRef(s: unknown, o: DeliverOptions): unknown {
  if (typeof s !== "string" || !s.startsWith("data:")) return s;
  const ref = `data-sha256:${createHash("sha256").update(s, "utf8").digest("hex")}`;
  o.dataRefs?.set(ref, s);
  return ref;
}

const ENTITIES: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " " };

/** Text paragraphs of an html, bbcode or markdown string (tags dropped, entities decoded). */
export function plainParagraphs(src: string, format: string): string[] {
  let text = src;
  if (format === "html") {
    text = text
      .replace(/<(script|style|iframe|object|embed|form|svg|math|template|noscript|head|title|textarea|select)\b[\s\S]*?<\/\1>/gi, "")
      .replace(/<br\s*\/?>/gi, "\n")
      .replace(/<\/(p|div|h[1-6]|li|blockquote|pre|tr|table|ul|ol)>/gi, "\n\n")
      .replace(/<[^>]*>/g, "")
      .replace(/&(#x[0-9a-f]+|#[0-9]+|[a-z]+);/gi, (m, e: string) => {
        if (e[0] === "#") {
          const cp = e[1] === "x" || e[1] === "X" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
          return Number.isFinite(cp) && cp > 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : m;
        }
        return ENTITIES[e.toLowerCase()] ?? m;
      });
  } else if (format === "bbcode") {
    text = text.replace(/\[\/?(?:b|i|u|s|strike|h1|h2|h3|p|list|olist|\*|quote|code|noparse|url(?:=[^\]]*)?|img|table|tr|th|td)\]/gi, (t) => (/^\[\/(p|h[123]|quote|tr)\]$/i.test(t) ? "\n\n" : t === "[*]" ? "\n" : ""));
  }
  return text
    .split(/\n\s*\n/)
    .map((p) => p.replace(/[ \t\r\n]+/g, " ").trim())
    .filter((p) => p !== "");
}

function node(n: unknown, o: DeliverOptions): unknown {
  if (typeof n !== "object" || n === null || Array.isArray(n)) return n;
  const x: Obj = { ...(n as Obj) };
  const type = x.type;
  if (type === "text" || type === "listItem" || type === "field") {
    const target = type === "text" ? "text" : type === "listItem" ? "description" : "value";
    let formatted: string | undefined;
    if (typeof x.date === "number") formatted = formatDate(x.date, (x.dateStyle as string | undefined) ?? "medium", o);
    else if (typeof x.number === "number") formatted = formatNumber(x.number, o);
    if (formatted !== undefined) {
      const tpl = x[target];
      x[target] = typeof tpl === "string" ? tpl.replace("{}", formatted) : formatted;
    }
    delete x.date;
    delete x.dateStyle;
    delete x.number;
  }
  if (type === "image") {
    x.src = dataRef(x.src, o);
    if ("srcFull" in x) x.srcFull = dataRef(x.srcFull, o);
  }
  if (type === "video") x.poster = dataRef(x.poster, o);
  if (type === "mediaGallery" && Array.isArray(x.items)) {
    x.items = x.items.map((it) => {
      const c: Obj = { ...(it as Obj) };
      for (const k of ["thumb", "full", "poster"]) if (k in c) c[k] = dataRef(c[k], o);
      return c;
    });
  }
  for (const k of ["icon"]) if (typeof x[k] === "string") x[k] = dataRef(x[k], o);
  if (type === "richText") {
    const paragraphs = plainParagraphs(String(x.html ?? ""), String(x.format ?? "html"));
    const out: Obj = { type: "richText" };
    if (x.key !== undefined) out.key = x.key;
    out.chunk = x.chunk ?? 1100;
    if (x.clamp !== undefined) out.clamp = x.clamp;
    out.doc = { v: 1, blocks: paragraphs.map((s) => ({ t: "p", inl: [{ t: "text", s }] })) };
    return out;
  }
  if (Array.isArray(x.children)) x.children = x.children.map((c) => node(c, o));
  return x;
}

/** The delivered form of a plugin tree (approximate; see the module docs). */
export function deliver(tree: unknown, o: DeliverOptions): unknown {
  return node(tree, o);
}

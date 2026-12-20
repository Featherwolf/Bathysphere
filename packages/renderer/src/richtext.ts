// SPDX-License-Identifier: MIT
/**
 * richText (SPEC §6.4): draws hostd's sanitised `doc` with DOM nodes and text nodes only. There is
 * no HTML sink anywhere (no innerHTML, outerHTML, insertAdjacentHTML or DOMParser): the renderer
 * never sees HTML. Links are activatable only when the plugin holds `ui.openUrl`, and then they are
 * not `<a href>` elements: A on a readable stop sends `link.open` and hostd runs the openUrl flow.
 *
 * Focus: the document is split at block boundaries into readable stops of at most `chunk` chars (a
 * longer block splits at the last space before the limit, a paragraph or heading first at a blank line or line
 * break in the limit's second half); `chunk: 0` makes no stops. A on a stop
 * with one link opens it; with more, a host list of that stop's links. With `clamp`, only the first
 * `clamp` lines show, followed by a "Show more" stop.
 */
import type { Block, Inline, RichDoc, RichTextNode, TextAlign, VideoSource } from "./nodes.js";
import { charLength } from "./text.js";
import { BaseView, css, h, stateOf, type Ctx } from "./view.js";

type Doc = Document;

// ---------------------------------------------------------------------------------------------
// measuring and splitting

function inlineLen(inl: Inline): number {
  switch (inl.t) {
    case "text":
      return charLength(inl.s);
    case "br":
      return 1;
    case "a":
      return inlinesLen(inl.inl);
    case "img":
      return 0;
  }
}

function inlinesLen(inls: Inline[]): number {
  let n = 0;
  for (const i of inls) n += inlineLen(i);
  return n;
}

export function blockLen(b: Block): number {
  switch (b.t) {
    case "p":
    case "h":
      return inlinesLen(b.inl);
    case "pre":
      return charLength(b.text);
    case "ul":
    case "ol":
      return b.items.reduce((n, item) => n + item.reduce((m, x) => m + blockLen(x), 0), 0);
    case "quote":
      return b.blocks.reduce((n, x) => n + blockLen(x), 0);
    case "table":
      return b.rows.reduce((n, r) => n + r.cells.reduce((m, c) => m + inlinesLen(c.inl), 0), 0);
    default:
      return 0;
  }
}

/** Index (in code points) where to cut `s` so the head has at most `limit` chars: the last space before it. */
function cutAt(s: string, limit: number): number {
  const cps = [...s];
  if (cps.length <= limit) return cps.length;
  for (let i = limit; i > 0; i--) if (cps[i] === " " || cps[i] === "\n") return i;
  return limit;
}

function splitString(s: string, limit: number): [string, string] {
  const cps = [...s];
  const at = cutAt(s, limit);
  let tail = cps.slice(at).join("");
  if (tail.startsWith(" ")) tail = tail.slice(1);
  return [cps.slice(0, at).join(""), tail];
}

/** Split inlines so the head has at most `limit` chars (preferring the last space before it). */
function splitInlines(inls: Inline[], limit: number): [Inline[], Inline[]] {
  const head: Inline[] = [];
  let used = 0;
  for (let i = 0; i < inls.length; i++) {
    const x = inls[i]!;
    const len = inlineLen(x);
    if (used + len <= limit) {
      head.push(x);
      used += len;
      continue;
    }
    const room = limit - used;
    if (x.t === "text" && room > 0) {
      const [a, b] = splitString(x.s, room);
      if (a.length > 0) head.push({ ...x, s: a });
      const rest: Inline[] = b.length > 0 ? [{ ...x, s: b }] : [];
      return [head, [...rest, ...inls.slice(i + 1)]];
    }
    if (x.t === "a" && room > 0) {
      const [a, b] = splitInlines(x.inl, room);
      if (a.length) head.push({ ...x, inl: a });
      const rest: Inline[] = b.length ? [{ ...x, inl: b }] : [];
      return [head, [...rest, ...inls.slice(i + 1)]];
    }
    if (head.length === 0) return [[x], inls.slice(i + 1)];
    return [head, inls.slice(i)];
  }
  return [head, []];
}

/** How many of `inls` to keep in a piece of at most `limit` chars that ends at a blank line, else a line break, past its middle (0: none). */
function lineCut(inls: Inline[], limit: number): number {
  let [used, line, blank] = [0, 0, 0];
  for (const [i, x] of inls.entries()) {
    used += inlineLen(x);
    if (used > limit) break;
    if (x.t !== "br" || used <= limit / 2) continue;
    line = i + 1;
    if (inls[i - 1]?.t === "br") blank = line;
  }
  return blank || line;
}

/** Split one block into pieces of at most `limit` chars. */
export function splitBlock(b: Block, limit: number): Block[] {
  if (limit <= 0 || blockLen(b) <= limit) return [b];
  switch (b.t) {
    case "p":
    case "h": {
      const out: Block[] = [];
      let rest = b.inl;
      while (rest.length && inlinesLen(rest) > limit) {
        const at = lineCut(rest, limit);
        const [head, tail] = at ? [rest.slice(0, at), rest.slice(at)] : splitInlines(rest, limit);
        out.push({ ...b, inl: head });
        if (tail.length === rest.length && tail.every((x, i) => x === rest[i])) break;
        rest = tail;
      }
      if (rest.length) out.push({ ...b, inl: rest });
      return out;
    }
    case "pre": {
      const out: Block[] = [];
      let rest = b.text;
      while (charLength(rest) > limit) {
        const [head, tail] = splitString(rest, limit);
        out.push({ t: "pre", text: head });
        if (tail === rest) break;
        rest = tail;
      }
      if (rest) out.push({ t: "pre", text: rest });
      return out;
    }
    case "ul":
    case "ol": {
      const out: Block[] = [];
      let group: Block[][] = [];
      let n = 0;
      const flush = (): void => {
        if (group.length) out.push({ t: b.t, items: group } as Block);
        group = [];
        n = 0;
      };
      for (const item of b.items) {
        const len = item.reduce((m, x) => m + blockLen(x), 0);
        if (len > limit) {
          flush();
          const pieces = item.flatMap((x) => splitBlock(x, limit));
          for (const p of pieces) out.push({ t: b.t, items: [[p]] } as Block);
          continue;
        }
        if (n + len > limit) flush();
        group.push(item);
        n += len;
      }
      flush();
      return out;
    }
    case "quote":
      return groupBlocks(b.blocks, limit).map((g) => ({ t: "quote", blocks: g }));
    case "table": {
      const out: Block[] = [];
      let rows: typeof b.rows = [];
      let n = 0;
      for (const r of b.rows) {
        const len = r.cells.reduce((m, c) => m + inlinesLen(c.inl), 0);
        if (rows.length && n + len > limit) {
          out.push({ t: "table", rows });
          rows = [];
          n = 0;
        }
        rows.push(r);
        n += len;
      }
      if (rows.length) out.push({ t: "table", rows });
      return out;
    }
    default:
      return [b];
  }
}

/** Group blocks into readable stops of at most `limit` chars; text-less blocks join a neighbour. */
export function groupBlocks(blocks: Block[], limit: number): Block[][] {
  const out: Block[][] = [];
  let cur: Block[] = [];
  let n = 0;
  const flush = (): void => {
    if (cur.length) out.push(cur);
    cur = [];
    n = 0;
  };
  for (const b of blocks) {
    const len = blockLen(b);
    if (len > limit) {
      const pieces = splitBlock(b, limit);
      for (const p of pieces) {
        const pl = blockLen(p);
        if (cur.length && n + pl > limit) flush();
        cur.push(p);
        n += pl;
        if (n >= limit) flush();
      }
      continue;
    }
    if (cur.length && n > 0 && n + len > limit) flush();
    cur.push(b);
    n += len;
  }
  flush();
  // A group with no text (only images, rules or clips) joins the previous group.
  const merged: Block[][] = [];
  for (const g of out) {
    const len = g.reduce((m, b) => m + blockLen(b), 0);
    if (len === 0 && merged.length) merged[merged.length - 1]!.push(...g);
    else merged.push(g);
  }
  return merged;
}

/** Links (href and text) of some blocks, in document order. */
export function linksOf(blocks: Block[]): { href: string; text: string }[] {
  const out: { href: string; text: string }[] = [];
  const inl = (xs: Inline[]): void => {
    for (const x of xs) {
      if (x.t === "a") out.push({ href: x.href, text: inlineText(x.inl) || x.href });
    }
  };
  const blk = (b: Block): void => {
    switch (b.t) {
      case "p":
      case "h":
        inl(b.inl);
        break;
      case "ul":
      case "ol":
        b.items.forEach((item) => item.forEach(blk));
        break;
      case "quote":
        b.blocks.forEach(blk);
        break;
      case "table":
        b.rows.forEach((r) => r.cells.forEach((c) => inl(c.inl)));
        break;
      default:
        break;
    }
  };
  blocks.forEach(blk);
  return out;
}

function inlineText(xs: Inline[]): string {
  return xs.map((x) => (x.t === "text" ? x.s : x.t === "a" ? inlineText(x.inl) : x.t === "br" ? " " : "")).join("").trim();
}

// ---------------------------------------------------------------------------------------------
// drawing

export interface DocDrawContext {
  doc: Doc;
  links: boolean;
  media: (ref: string) => string | null;
  /** Point `attr` of `el` at a URL from `media` (CoreApi.setSrc). */
  setSrc: (el: Element, attr: "src" | "poster", url: string, onError?: () => void) => void;
  canPlay: (s: VideoSource) => boolean;
  observe: (el: Element, cb: (visible: boolean) => void) => () => void;
  dispose: (d: () => void) => void;
}

function align(el: Element, a: TextAlign | undefined): void {
  if (a) el.setAttribute("data-align", a);
}

function dimension(el: Element, prop: "width" | "height", v: string | undefined): void {
  if (!v) return;
  if (v.endsWith("%")) css(el, prop, v);
  else css(el, prop, `calc(${Number(v)} * var(--bs-lpx))`);
}

export function drawInlines(c: DocDrawContext, parent: Element, xs: Inline[]): void {
  const doc = c.doc;
  for (const x of xs) {
    switch (x.t) {
      case "text": {
        let node: Node = doc.createTextNode(x.s);
        const wrap = (tag: keyof HTMLElementTagNameMap): void => {
          const el = doc.createElement(tag);
          el.appendChild(node);
          node = el;
        };
        if (x.code) wrap("code");
        if (x.sub) wrap("sub");
        if (x.sup) wrap("sup");
        if (x.strike) wrap("s");
        if (x.u) wrap("u");
        if (x.i) wrap("i");
        if (x.b) wrap("b");
        parent.appendChild(node);
        break;
      }
      case "br":
        parent.appendChild(doc.createElement("br"));
        break;
      case "a": {
        // Never an <a href>: the host opens links (link.open), and only with ui.openUrl.
        const span = h(doc, "span", c.links ? { class: "bs-link", role: "link", "data-href": x.href } : { class: "bs-link-off" });
        drawInlines(c, span, x.inl);
        parent.appendChild(span);
        break;
      }
      case "img": {
        const url = c.media(x.src);
        if (url) {
          const img = h(doc, "img", { class: "bs-rich-img bs-rich-img-inline", alt: x.alt, decoding: "async", loading: "lazy" });
          const fail = (): void => void img.parentNode?.replaceChild(doc.createTextNode(x.alt), img);
          img.addEventListener("error", fail);
          c.setSrc(img, "src", url, fail);
          parent.appendChild(img);
        } else if (x.alt) parent.appendChild(doc.createTextNode(x.alt));
        break;
      }
    }
  }
}

export function drawBlock(c: DocDrawContext, b: Block): Element | null {
  const doc = c.doc;
  switch (b.t) {
    case "p": {
      const p = h(doc, "p");
      align(p, b.align);
      drawInlines(c, p, b.inl);
      return p;
    }
    case "h": {
      const tag = (["h3", "h4", "h5"] as const)[b.level - 1] ?? "h5";
      const el = h(doc, tag, { class: `bs-rh${b.level}` });
      align(el, b.align);
      drawInlines(c, el, b.inl);
      return el;
    }
    case "ul":
    case "ol": {
      const list = h(doc, b.t);
      for (const item of b.items) {
        const li = h(doc, "li");
        for (const x of item) {
          const e = drawBlock(c, x);
          if (e) li.appendChild(e);
        }
        list.appendChild(li);
      }
      return list;
    }
    case "quote": {
      const q = h(doc, "blockquote");
      for (const x of b.blocks) {
        const e = drawBlock(c, x);
        if (e) q.appendChild(e);
      }
      return q;
    }
    case "pre":
      return h(doc, "pre", null, b.text);
    case "hr":
      return h(doc, "hr");
    case "table": {
      const tbody = h(doc, "tbody");
      for (const r of b.rows) {
        const tr = h(doc, "tr");
        for (const cell of r.cells) {
          const td = h(doc, cell.th ? "th" : "td");
          drawInlines(c, td, cell.inl);
          tr.appendChild(td);
        }
        tbody.appendChild(tr);
      }
      return h(doc, "table", null, tbody);
    }
    case "img": {
      const url = c.media(b.src);
      if (!url) return b.alt ? h(doc, "div", { class: "bs-ph", role: "img", "aria-label": b.alt }, b.alt) : null;
      const img = h(doc, "img", { class: "bs-rich-img", alt: b.alt, decoding: "async", loading: "lazy" });
      dimension(img, "width", b.w);
      dimension(img, "height", b.h);
      const fail = (): void => void img.parentNode?.replaceChild(h(doc, "div", { class: "bs-ph", role: "img", "aria-label": b.alt }, b.alt), img);
      img.addEventListener("error", fail);
      c.setSrc(img, "src", url, fail);
      // an image or clip of a block that had an alignment (a clip in a centred heading) is placed so (CSS)
      align(img, b.align);
      return img;
    }
    case "clip": {
      // Forced muted, autoplay, loop and playsinline; plays only from media.video hosts and only
      // while visible; else its poster (or nothing).
      const probe = doc.createElement("video") as HTMLVideoElement;
      const source = typeof probe.canPlayType === "function" ? b.sources.find((s) => c.canPlay(s) && (s.type === undefined || probe.canPlayType(s.type) !== "")) : undefined;
      const posterUrl = b.poster ? c.media(b.poster) : null;
      const posterImg = (url: string): Element => {
        const img = h(doc, "img", { class: "bs-rich-img", alt: "", decoding: "async" });
        const fail = (): void => void img.parentNode?.removeChild(img);
        img.addEventListener("error", fail);
        c.setSrc(img, "src", url, fail);
        align(img, b.align);
        return img;
      };
      if (!source) return posterUrl ? posterImg(posterUrl) : null;
      const v = probe;
      v.className = "bs-rich-clip";
      v.muted = true;
      v.defaultMuted = true;
      v.loop = true;
      v.playsInline = true;
      v.setAttribute("playsinline", "");
      v.controls = false;
      v.preload = "metadata";
      v.disablePictureInPicture = true;
      if (posterUrl) c.setSrc(v, "poster", posterUrl);
      v.src = source.url;
      v.addEventListener("error", () => {
        if (posterUrl) v.parentNode?.replaceChild(posterImg(posterUrl), v);
        else v.parentNode?.removeChild(v);
      });
      c.dispose(
        c.observe(v, (visible) => {
          if (visible) v.play()?.catch?.(() => undefined);
          else v.pause();
        }),
      );
      c.dispose(() => {
        v.pause();
        v.removeAttribute("src");
      });
      align(v, b.align);
      return v;
    }
  }
}

export class RichTextView extends BaseView<RichTextNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: RichTextNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    const core = ctx.core;
    const dc: DocDrawContext = {
      doc,
      links: core.opts.linksEnabled === true,
      media: (ref) => core.media(ref, "rich"),
      setSrc: (el, attr, url, onError) => core.setSrc(el, attr, url, onError),
      canPlay: (s) => core.canPlayVideo(s.url),
      observe: (el, cb) => core.observeVisibility(el, 0.5, cb),
      dispose: (d) => this.disposers.push(d),
    };
    const docv: RichDoc = node.doc;
    this.el = h(doc, "div", { class: "bs-rich" });
    const body = h(doc, "div", { class: "bs-rich-body" });
    this.el.appendChild(body);
    const expanded = stateOf(ctx, `rich:${this.id}`, () => false);
    const chunk = node.chunk;
    const groups = chunk > 0 ? groupBlocks(docv.blocks, chunk) : [docv.blocks];
    groups.forEach((g, i) => {
      const holder = chunk > 0 ? h(doc, "div", { class: "bs-chunk" }) : body;
      for (const b of g) {
        const e = drawBlock(dc, b);
        if (e) holder.appendChild(e);
      }
      if (chunk === 0) return;
      body.appendChild(holder);
      const links = dc.links ? linksOf(g) : [];
      holder.classList.add("bs-read");
      this.stop(holder, {
        id: `${this.id}/chunk:${i}`,
        type: "richText",
        readable: links.length === 0,
        a: () => (links.length ? this.s.openLink : null),
        onA: () => {
          if (links.length === 1) ctx.emit({ kind: "link.open", href: links[0]!.href, ...(ctx.modalId ? { modalId: ctx.modalId } : {}) });
          else if (links.length > 1) core.openLinks(links, ctx, holder);
        },
        canFocus: () => this.chunkVisible(holder, body, i, expanded.get()),
      });
    });
    if (node.clamp !== undefined) {
      const more = h(doc, "div", { class: "bs-btn bs-more", role: "button", "aria-expanded": String(expanded.get()) });
      const paint = (): void => {
        const open = expanded.get();
        body.classList.toggle("bs-clamp", !open);
        if (open) css(body, "--bs-lines", null);
        else css(body, "--bs-lines", String(node.clamp));
        more.replaceChildren(open ? this.s.showLess : this.s.showMore);
        more.setAttribute("aria-expanded", String(open));
      };
      paint();
      this.el.appendChild(more);
      this.stop(more, {
        id: `${this.id}/more`,
        type: "richText",
        a: () => (expanded.get() ? this.s.showLess : this.s.showMore),
        onA: () => {
          expanded.set(!expanded.get());
          paint();
          core.refreshLegend();
        },
      });
    }
  }

  /** While clamped, only stops that start inside the visible lines can take focus. */
  private chunkVisible(holder: Element, body: Element, i: number, expanded: boolean): boolean {
    if (this.node.clamp === undefined || expanded) return true;
    if (this.ctx.core.headless) return i === 0;
    const b = body.getBoundingClientRect();
    const r = holder.getBoundingClientRect();
    return r.top < b.bottom - 4;
  }
}

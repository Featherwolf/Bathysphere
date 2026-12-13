// SPDX-License-Identifier: GPL-2.0-or-later
// The paint budget (SPEC §6.8 rule 15) in Chromium: shim-l3's budget (from the probe bundle) on a
// mount drawn as Mount draws one, with the plugin's CSS scoped as hostd scopes it. Each limit, what
// an element can reach later, the measures again on what the budget can see, and what stays.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import type { Browser, Page } from "playwright";

const playwright = require("playwright") as typeof import("playwright");
const PROBE = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", ".test-out/probe.js"), "utf8");

let browser: Browser;
let page: Page;
before(async () => {
  browser = await playwright.chromium.launch();
  page = await (await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 })).newPage();
});
after(async () => {
  await browser?.close();
});

type Drop = { kind: string; n: number };
const n = (k: number, f: (i: number) => string): string => Array.from({ length: k }, (_, i) => f(i)).join("");
const scoped = (css: string): string => `@scope ([data-bs-plugin="p"]) { ${css} }`;

/**
 * A mount holding `html` (confined, around the element the plugin's CSS is scoped to, inside a
 * box of `size` outside it, away from the pointer so that no hover changes as it is drawn), with
 * `css` as the plugin's stylesheet, under a budget. Returns what the budget turned off before
 * anything else ran (the mount is not shown yet).
 */
async function mount(html: string, css = "", size = "1000px"): Promise<string[]> {
  await page.setContent(
    `<!doctype html><style>body { margin: 0; padding: 20px }</style><style id="css">${css}</style><div id="w" style="width: ${size}; height: ${size}"><div id="m" style="contain: layout paint !important; isolation: isolate !important; width: 100%; height: 100%"><div data-bs-plugin="p">${html}</div></div></div>`,
  );
  await page.addScriptTag({ content: PROBE });
  return page.evaluate<string[]>(`
    // what the budget set (its transition:none, which comes with every one, left out)
    window.offs = () => [...document.querySelectorAll("#m *")].flatMap((e) => [...e.style].filter((p) => e.style.getPropertyPriority(p) && !p.startsWith("transition")).map((p) => e.id + ":" + p)).sort();
    window.drops = [];
    window.stop = __probe.budget(document.getElementById("m"), () => [document.getElementById("css").sheet], (d) => drops.push(d));
    offs();
  `);
}
const offs = (): Promise<string[]> => page.evaluate<string[]>("offs()");
const drops = (): Promise<Drop[][]> => page.evaluate<Drop[][]>("drops");
/** A change, then two frames: the budget measures again at most once a frame. */
const change = async (js: string): Promise<void> => {
  await page.evaluate(js);
  await page.evaluate("new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))");
};

test("within every limit nothing is turned off and nothing is reported", async () => {
  const shadows = n(8, () => ", 0 0 64px red").slice(2);
  const first = await mount(
    n(4, () => `<div style="backdrop-filter: blur(2px)"></div>`) +
      n(64, () => `<div style="filter: blur(64px)"></div>`) +
      n(64, () => `<div style="transform: rotateX(30deg)"></div>`) +
      // no depth (a zero z), so no 3D layer
      n(100, () => `<div style="transform: translate3d(3px, 4px, 0)"></div>`) +
      n(256, () => `<div style="filter: brightness(1.2)"></div>`) +
      n(127, () => `<b style="text-shadow: ${shadows}">x</b>`) +
      `<div style="box-shadow: ${shadows}"></div>` +
      // the 128th text shadow: the children that inherit it do not count it again
      `<div style="text-shadow: 0 0 1px red">${n(200, () => "<span>y</span>")}</div>` +
      // 10 strokes of 1,000 dashes: 10,000 in the mount
      `<svg width="10" height="10">${n(10, () => `<path d="M0 0 H2000" stroke="red" stroke-dasharray="1 1"/>`)}</svg>` +
      // 3 gradients over the whole mount (12 times its area) and the text shadows' small boxes
      n(3, () => `<div style="position: absolute; inset: 0; background: linear-gradient(red, blue)"></div>`),
  );
  assert.deepEqual(first, []);
  await change(`document.querySelector("#m b").title = "t"`);
  assert.deepEqual(await offs(), []);
  assert.deepEqual(await drops(), []);
});

test("past a count limit, the elements past it in tree order have their declarations turned off, before the mount is shown", async () => {
  const first = await mount(
    n(4, (i) => `<div id="b${i}" style="backdrop-filter: blur(2px)"></div>`) +
      `<div id="b4" style="mix-blend-mode: multiply"></div>` +
      n(65, (i) => `<div id="f${i}" style="filter: drop-shadow(0 0 2px red)"></div>`) +
      n(61, (i) => `<div id="t${i}" style="transform: translateZ(5px)"></div>`) +
      `<div id="t61" style="perspective: 100px"></div><div id="t62" style="mask-image: linear-gradient(red, transparent)"></div>` +
      `<div id="t63" style="rotate: x 10deg"></div><div id="t64" style="translate: 0 0 5px"></div>` +
      n(257, (i) => `<div id="g${i}" style="filter: saturate(2)"></div>`) +
      n(129, (i) => `<div id="s${i}" style="text-shadow: 0 0 2px red">x</div>`),
  );
  assert.deepEqual(first, ["b4:mix-blend-mode", "f64:filter", "g256:filter", "s128:text-shadow", "t64:translate"]);
  assert.deepEqual(await drops(), [
    [
      { kind: "blend", n: 1 },
      { kind: "blurFilter", n: 1 },
      { kind: "layer3d", n: 1 },
      { kind: "filter", n: 1 },
      { kind: "textShadow", n: 1 },
    ],
  ]);
  assert.equal(await page.evaluate(`getComputedStyle(document.getElementById("b4")).mixBlendMode`), "normal");
});

test("a blur radius over 64px and more than 8 shadows in one list turn that declaration off", async () => {
  const first = await mount(
    `<div id="a" style="filter: blur(100px)"></div><div id="b" style="box-shadow: 0 0 2px blue, 0 0 65px red"></div>` +
      `<div id="c" style="backdrop-filter: drop-shadow(0 0 5em red)"></div>` +
      `<div id="d" style="text-shadow: ${n(9, () => ", 1px 1px 1px red").slice(2)}">x</div>` +
      `<div id="e" style="filter: blur(64px); box-shadow: 0 0 4em red; text-shadow: ${n(8, () => ", 1px 1px 1px red").slice(2)}">x</div>`,
  );
  assert.deepEqual(first, ["a:filter", "b:box-shadow", "c:backdrop-filter", "d:text-shadow"]);
  assert.deepEqual(await drops(), [
    [
      { kind: "blurRadius", n: 3 },
      { kind: "shadows", n: 1 },
    ],
  ]);
});

test("what an element can reach later counts before it shows: state rules, @keyframes and transitions; what shows now is kept first", async () => {
  const first = await mount(
    n(5, (i) => `<div id="h${i}" class="h"></div>`) +
      `<div id="real" style="backdrop-filter: blur(1px)"></div>` +
      `<div id="k" class="k"></div><div id="v" class="v"></div><div id="t" class="t"></div><input id="i" class="i"><div id="z" class="z"></div>`,
    `@keyframes bsk { 50% { filter: blur(6em); } } @keyframes bsv { to { box-shadow: 0 0 var(--r) red; } }` +
      scoped(`
        :scope .h:hover { backdrop-filter: blur(3px); }
        :scope .k { animation: bsk 1s 100s; }
        :scope .v { --r: 80px; animation: bsv 1s 100s; }
        :scope .t { transition: box-shadow 1s; }
        :scope .far { box-shadow: 0 0 200px red; }
        :scope .i:not(:disabled):focus { filter: blur(100px); }
        :scope .z { transition: all 0s, opacity 1s; }
      `),
  );
  // nothing showed any of it yet; a transition counts nothing until it runs (`.far` is on no element)
  assert.equal(await page.evaluate(`getComputedStyle(document.getElementById("h0")).backdropFilter + getComputedStyle(document.getElementById("k")).filter`), "nonenone");
  assert.deepEqual(first, ["h3:backdrop-filter", "h4:backdrop-filter", "i:filter", "k:filter", "v:box-shadow"]);
  assert.deepEqual(await drops(), [
    [
      { kind: "blurRadius", n: 3 },
      { kind: "blend", n: 2 },
    ],
  ]);
  // `.far` given to `.t`: its transition runs toward the 200px shadow, which counts at once (the shadow still near none)
  await change(`document.getElementById("t").classList.add("far")`);
  assert.ok((await offs()).includes("t:box-shadow"), (await offs()).join(" "));
});

test("a transition counts only what it runs between, not a value of another rule the element never has", async () => {
  // cards with `transition: all` and a modal backdrop's blur no card has; Tailwind's unset var()s read as whitespace
  await mount(
    n(8, () => `<div class="card" style="height: 2px"></div>`) + `<div class="tw" style="height: 2px"></div>`,
    scoped(`:scope .card { transition: all 0.2s; } :scope .modal-backdrop { backdrop-filter: blur(6px); }
      :scope .tw { --tw-backdrop-blur: ; backdrop-filter: var(--tw-backdrop-blur) var(--tw-backdrop-brightness,); }`),
  );
  assert.deepEqual(await offs(), []);
  assert.deepEqual(await drops(), []);
});

test("a class added later is measured again within a frame; what was turned off stays and is not counted again, unless the plugin sets it again", async () => {
  await mount(n(5, (i) => `<div id="x${i}"></div>`), scoped(":scope .bd:hover { backdrop-filter: blur(2px); }"));
  assert.deepEqual(await drops(), []);
  await change(`document.querySelectorAll("#m [id^=x]").forEach((e) => e.classList.add("bd"))`);
  assert.deepEqual(await offs(), ["x4:backdrop-filter"]);
  assert.deepEqual(await drops(), [[{ kind: "blend", n: 1 }]]);
  await change(`document.getElementById("x0").title = "t"`);
  assert.deepEqual(await offs(), ["x4:backdrop-filter"]);
  assert.equal((await drops()).length, 1);
  // the plugin's own value again (as a React commit sets it): it shows now, so it is kept, and the last one that could only reach it goes
  await change(`document.getElementById("x4").style.backdropFilter = "blur(3px)"`);
  assert.deepEqual(await offs(), ["x3:backdrop-filter"]);
  assert.deepEqual(await drops(), [[{ kind: "blend", n: 1 }], [{ kind: "blend", n: 1 }]]);
  // stopped: nothing is measured again (a fifth that shows would turn the last that could only reach it off)
  await change(`stop(); document.querySelector("#m [data-bs-plugin]").insertAdjacentHTML("beforeend", '<div style="backdrop-filter: blur(1px)"></div>')`);
  assert.deepEqual(await offs(), ["x3:backdrop-filter"]);
  assert.equal((await drops()).length, 2);
});

test("a ::before or ::after a plugin rule gives is measured as an element; one over a limit is turned off by a host rule its !important and @layer cannot beat", async () => {
  await mount(
    n(6, (i) => `<div id="d${i}" class="b" style="height: 4px"></div>`),
    scoped(`:scope .b::before { content: ""; backdrop-filter: blur(2px) !important; } @layer x { :scope .b::after { content: ""; filter: blur(100px) !important; } } :scope .b:hover::after { box-shadow: 0 0 1px red; }`),
  );
  const got = await page.evaluate<string[][]>(`[...document.querySelectorAll(".b")].map((e) => [getComputedStyle(e, "::before").backdropFilter, getComputedStyle(e, "::after").filter])`);
  // four ::before blends kept, the fifth and sixth turned off; every ::after's 100px blur is over the 64px radius
  assert.deepEqual(got, [...n(4, () => "blur(2px)|none,").split(","), "none|none", "none|none"].filter(Boolean).map((x) => x.split("|")));
  const kinds = (await drops()).flat().map((d) => `${d.kind}:${d.n}`).sort();
  assert.deepEqual(kinds, ["blend:2", "blurRadius:6"]);
  // nothing set inline: the tokens say what is off
  assert.deepEqual(await offs(), []);
  assert.equal(await page.evaluate(`document.getElementById("d5").getAttribute("data-bathysphere-off")`), "after:filter before:backdrop-filter");
});

test("a transition does not keep a turned-off declaration on (a running transition beats !important)", async () => {
  const first = await mount(
    n(6, (i) => `<div id="t${i}" class="t" style="height: 4px"></div>`),
    scoped(`:scope .t { backdrop-filter: blur(2px); transition: all 1000s; } :scope .t::before { content: ""; backdrop-filter: blur(2px); transition: backdrop-filter 1000s; }`),
  );
  await change("");
  await page.waitForTimeout(500);
  const got = await page.evaluate<string[][]>(`[...document.querySelectorAll(".t")].map((e) => [getComputedStyle(e).backdropFilter, getComputedStyle(e, "::before").backdropFilter])`);
  // 4 blends in the mount, in tree order: the first two elements and their ::before kept, the rest off at once
  assert.deepEqual(got.map((x) => x.join("|")), ["blur(2px)|blur(2px)", "blur(2px)|blur(2px)", "none|none", "none|none", "none|none", "none|none"]);
  assert.ok(first.includes("t5:backdrop-filter"), first.join(" "));
});

test("a ::before whose content only a state rule gives counts before the state holds; a selector list with nested parentheses keeps its rules", async () => {
  await mount(
    `<div class="l">${n(10, (i) => `<i id="i${i}" class="i" style="display: block; height: 2px"></i>`)}</div>` + n(4, (i) => `<b id="h${i}" class="h a" style="display: block; height: 2px"></b>`),
    scoped(`:scope .l:hover .i::before { content: ""; backdrop-filter: blur(2px); } :scope .h:is(:scope .a, :scope .c:not(:scope .d)):hover { backdrop-filter: blur(2px); }`),
  );
  const kinds = (await drops()).flat();
  // 10 ::before and 4 elements that can reach a blend: 10 over the 4
  assert.deepEqual(kinds, [{ kind: "blend", n: 10 }]);
  // the state rule gives only the content; the effect is in a rule of its own
  await mount(n(10, (i) => `<i id="v${i}" class="v" style="display: block; height: 2px"></i>`), scoped(`:scope .v::before { backdrop-filter: blur(2px); } :scope .v:hover::before { content: ""; }`));
  assert.deepEqual((await drops()).flat(), [{ kind: "blend", n: 6 }]);
});

test("a pseudo-element after a combinator, as hostd writes `::before`, is measured; so is one after a string holding a parenthesis", async () => {
  await mount(`<div class="l">${n(10, () => `<i style="display: block; height: 2px"></i>`)}</div>`, scoped(`:scope ::before { content: ""; } :scope .l > ::before { backdrop-filter: blur(2px); }`));
  assert.deepEqual((await drops()).flat(), [{ kind: "blend", n: 6 }]);
  await mount(n(10, () => `<i class="s" style="display: block; height: 2px"></i>`), scoped(`:scope [title=")"], :scope .s::before { content: ""; backdrop-filter: blur(2px); }`));
  assert.deepEqual((await drops()).flat(), [{ kind: "blend", n: 6 }]);
});

test("what an effect can reach through a custom property, a container unit or a long function list counts", async () => {
  // a custom property a keyframe or a state rule sets, read by a var()
  await mount(
    n(2, () => `<div class="v" style="height: 2px"></div>`) + `<div class="h" style="height: 2px"></div>`,
    `@keyframes kr { 50% { --r: 500px } } ${scoped(`:scope .v { --r: 1px; filter: blur(var(--r)); animation: kr 10s infinite; } :scope .h { box-shadow: 0 0 var(--s, 0px) red; } :scope .h:hover { --s: 300px; }`)}`,
  );
  assert.deepEqual((await drops()).flat(), [{ kind: "blurRadius", n: 3 }]);
  // 60cqw: 60% of a container, at most the window's larger side (768px here)
  await mount(`<div class="q" style="height: 2px"></div>`, scoped(`:scope .q:hover { filter: blur(60cqw); }`));
  assert.deepEqual((await drops()).flat(), [{ kind: "blurRadius", n: 1 }]);
  // each function of a backdrop filter, and each blur of a filter, counts
  const blurs = Array.from({ length: 40 }, () => "blur(1px)").join(" ");
  await mount(n(2, () => `<div style="height: 2px; filter: ${blurs}"></div>`) + `<div style="height: 2px; backdrop-filter: ${blurs.slice(0, 50)}"></div>`);
  assert.deepEqual((await drops()).flat(), [{ kind: "blend", n: 1 }, { kind: "blurFilter", n: 1 }]);
});

test("a var() counts with every value its custom property takes in the plugin's rules and keyframes, on the elements whose rules read it; em and lh with the sizes theirs reach", async () => {
  // set on a parent by keyframes or a state rule, through another property, with a fallback in parentheses; the parent's
  // own filter is not the one that reads it
  await mount(
    `<div id="p" class="p" style="height: 40px">${n(4, (i) => `<div id="c${i}" class="c${i}" style="height: 2px"></div>`)}</div>`,
    `@keyframes kr { 50% { --s: 300px; } } ${scoped(`:scope .p { filter: brightness(1.1); animation: kr 10s infinite; --r: var(--s); } :scope .p:hover { --h: 300px; }
      :scope .c0 { filter: blur(var(--s, 0px)); } :scope .c1 { filter: blur(var(--r)); } :scope .c2 { filter: blur(var(--h, calc(1px))); } :scope .c3 { filter: blur(var(--zz, var(--h))); }`)}`,
  );
  assert.deepEqual(await offs(), ["c0:filter", "c1:filter", "c2:filter", "c3:filter"]);
  assert.deepEqual((await drops()).flat(), [{ kind: "blurRadius", n: 4 }]);
  // a keyframe's font size and a state rule's line height
  await mount(`<div id="e" class="e" style="height: 2px"></div><div id="l" class="l" style="height: 2px"></div>`,
    `@keyframes big { to { font-size: 300px; filter: blur(1em); } } ${scoped(`:scope .e { animation: big 10s infinite; } :scope .l:hover { line-height: 300px; filter: blur(1lh); }`)}`);
  assert.deepEqual(await offs(), ["e:filter", "l:filter"]);
  // a colour in a backdrop filter's function is not a function of the list
  await mount(n(2, (i) => `<div id="b${i}" style="height: 2px; backdrop-filter: blur(1px) drop-shadow(0 0 1px rgb(1, 2, 3))"></div>`));
  assert.deepEqual(await offs(), []);
});

test("a var() is read one at a time and computed by the browser: fast, case-blind, past its bounds over the limit", async () => {
  // ten var()s, each of four values: read one at a time (41 texts), not every combination (a million)
  const sum = Array.from({ length: 10 }, () => "var(--a)").join(" + ");
  const t0 = Date.now();
  await mount(n(50, () => `<div class="c" style="height: 2px"></div>`), scoped(`:scope .c { --a: 1px; filter: blur(calc(${sum})); } ${n(4, (i) => `:scope .c:hover:nth-child(${i + 1}n) { --a: ${i + 2}px; } `)}`));
  assert.ok(Date.now() - t0 < 3000, `${Date.now() - t0} ms`);
  // computed, not read as text (10px * 30 is 300px), and in any case
  await mount(`<div class="p">${n(2, (i) => `<div id="k${i}" class="k${i}" style="height: 2px"></div>`)}</div>`,
    `@keyframes kv { 50% { --v: 10px; } } ${scoped(`:scope .p { animation: kv 10s infinite; } :scope .k0 { filter: blur(calc(var(--v) * 30)); } :scope .k1 { filter: blur(VAR(--v)); box-shadow: 0 0 calc(VAR(--v) * 30) red; }`)}`);
  assert.deepEqual(await offs(), ["k0:filter", "k1:box-shadow"]);
  // past 256 texts: unreadable, so over the limit
  await mount(`<div id="u" class="u" style="height: 2px"></div>`, scoped(`:scope .u { filter: var(--x, none) var(--y, none); } ${n(300, (i) => `:scope .u:hover:not(.z${i}) { --y: brightness(1.${i}); } `)}`));
  assert.deepEqual(await offs(), ["u:filter"]);
});

test("a var() takes values only from keyframes and state rules that reach the element or an ancestor; em and lh too", async () => {
  // a plain rule's custom property elsewhere is not this element's: the selection's blur, a hero's shadow, a child's --r
  await mount(
    `<div id="p" class="p" style="height: 20px"><div class="c" style="height: 2px"></div></div>` +
      n(100, (i) => `<div class="i${i === 3 ? " sel" : ""}" style="height: 2px"></div>`) + `<div class="hero"></div>` + n(20, () => `<div class="card" style="height: 2px"></div>`),
    scoped(`:scope .sel { --fx: blur(2px); } :scope .i { filter: var(--fx, none); } :scope .hero { --shadow: 0 0 120px red; } :scope .card { box-shadow: 0 0 4px red; }
      :scope .p { --r: 2px; filter: blur(var(--r)); } :scope .c { --r: 300px; }`),
  );
  assert.deepEqual(await offs(), []);
  // a parent's state rule gives the font size or line height an em or lh of the child is of
  await mount(`<div class="q">${n(2, (i) => `<div id="m${i}" class="m${i}" style="height: 2px"></div>`)}</div><div id="s" class="s" style="height: 2px"></div>`,
    scoped(`:scope .q:hover { font-size: 300px; line-height: 300px; } :scope .m0 { filter: blur(1em); } :scope .m1 { filter: blur(1lh); } :scope .s:hover { font-size: calc(150px * 2); filter: blur(1em); }`));
  assert.deepEqual(await offs(), ["m0:filter", "m1:filter", "s:filter"]);
});

test("the reader's cost is counted before it is spent; fallbacks read; relative font sizes from the parent's largest; the window in the cache", async () => {
  // 300 var()s of a property 3,000 state rules set: unreadable at once (it took 49 s), so over the limit
  const many = Array.from({ length: 300 }, () => "var(--a)").join(" ");
  const t0 = Date.now();
  await mount(`<div id="h" class="h" style="height: 2px"></div>`, scoped(`:scope .h { filter: ${many}; } ${n(3000, (i) => `:scope .h:hover:not(.z${i}) { --a: blur(${i % 50}px); } `)}`));
  assert.ok(Date.now() - t0 < 5000, `${Date.now() - t0} ms`);
  assert.deepEqual(await offs(), ["h:filter"]);
  // a fallback is read whatever the property is now (a state rule may make it fall back)
  await mount(`<div id="f" class="f" style="height: 2px"></div>`, scoped(`:scope .f { --f: none; filter: var(--f, blur(500px)); } :scope .f:hover { --f: initial; }`));
  assert.deepEqual(await offs(), ["f:filter"]);
  // a state rule's relative font size is of its parent's (1000px), and sizes compound down the tree
  await mount(
    `<div style="font-size: 1000px"><div id="e" class="e" style="height: 2px"></div></div><div class="p3"><div id="g" class="g" style="height: 2px"></div></div>`,
    scoped(`:scope .e { font-size: 10px; filter: blur(3em); } :scope .e:hover { font-size: 100%; } :scope .p3 { font-size: 1px; } :scope .p3:hover { font-size: 60px; } :scope .g { font-size: 10em; box-shadow: 0 0 1em red; }`),
  );
  assert.deepEqual(await offs(), ["e:filter", "g:box-shadow"]);
  // a 20vmax blur is 60px in a 300px window and 256px in a 1280px one: measured again as the window grows
  await page.setViewportSize({ width: 300, height: 300 });
  await mount(`<div id="v" class="v" style="height: 2px"></div>`, scoped(`:scope .v { filter: blur(var(--r, 0px)); } :scope .v:hover { --r: 20vmax; }`), "200px");
  assert.deepEqual(await offs(), []);
  await page.setViewportSize({ width: 1280, height: 800 });
  await change(`document.getElementById("m").title = "t"`);
  assert.deepEqual(await offs(), ["v:filter"]);
});

test("keywords, strings, folded math and many var()s: read without throwing, each within a bound", async () => {
  // 1,000 inherit state rules and 1,000 unmatched filters: no throw, so the blends past 4 still go
  await mount(
    n(5, () => `<div class="k" style="height: 2px"></div>`) + n(10, (i) => `<div id="b${i}" style="height: 2px; backdrop-filter: blur(1px)"></div>`),
    scoped(`${n(1000, (i) => `:scope .k:hover:not(.z${i}) { filter: inherit; } :scope .w${i} { filter: brightness(1.${i}); } `)}`),
  );
  assert.deepEqual((await drops()).flat(), [{ kind: "blend", n: 6 }]);
  // a parenthesis in a string or an escape, a keyword reached through a fallback, a product only the browser folds
  await mount(
    `<div id="s" class="s" style="height: 2px"></div><div id="e" class="e" style="height: 2px"></div><div id="m" class="m" style="height: 2px"></div>`,
    `@layer a { @scope ([data-bs-plugin="p"]) { :scope .e { filter: blur(500px); } } } ${scoped(`:scope .s { --q: opacity(1); filter: var(--q, a\\() var(--f); } :scope .s:hover { --f: blur(500px); }
      :scope .e { filter: none; } :scope .e:hover { filter: var(--nope, revert-layer); } :scope .m:hover { filter: blur(calc(10px * (sign(1em) + 9) * (sign(1em) + 9))); }`)}`,
  );
  assert.deepEqual(await offs(), ["e:filter", "m:filter", "s:filter"]);
  // 100 var()s in one value on 200 elements: unreadable at once, not a quadratic read
  const t0 = Date.now();
  await mount(n(200, (i) => `<div id="v${i}" class="v" style="height: 2px"></div>`), scoped(`:scope .v { filter: ${Array.from({ length: 100 }, (_, i) => `var(--a${i}, none)`).join(" ")}; }`));
  assert.ok(Date.now() - t0 < 3000, `${Date.now() - t0} ms`);
  assert.equal((await offs()).length, 200);
});

test("a transition reaching thousands of values, and progress bars read through a var(): fast, nothing over turned off", async () => {
  // 5,000 transforms no element has, reached by a transition on 2,000 elements: read once a measure, not once an element
  const t0 = Date.now();
  await mount(n(2000, () => `<i class="t" style="display: block; height: 1px"></i>`), scoped(`:scope .t { transition: transform 1s; } ${n(5000, (i) => `:scope .u${i} { transform: rotate(${i}deg); } `)}`));
  assert.ok(Date.now() - t0 < 4000, `${Date.now() - t0} ms`);
  assert.deepEqual(await offs(), []);
  // 600 bars, each its own --p: plain texts, not 600 values for the browser to compute
  await mount(n(600, (i) => `<div class="bar" style="height: 1px; --p: ${(i % 100) / 100}"></div>`), scoped(`:scope .bar { transform: scaleX(var(--p)); }`));
  assert.deepEqual(await offs(), []);
});

test("Tailwind's shadows with transitions, colour variants and a hover variant: nothing over, nothing turned off", async () => {
  const colours = n(10, (i) => `:scope .sc${i} { --tw-shadow-color: #${i}${i}${i}; --tw-shadow: var(--tw-shadow-colored); } `);
  // every shadow size and ring repeats the same box-shadow, and a transition reads them all
  const sizes = n(30, (i) => `:scope .s${i} { --tw-shadow: 0 ${i}px 3px 0 rgb(0 0 0 / 0.1); --tw-shadow-colored: 0 ${i}px 3px 0 var(--tw-shadow-color); box-shadow: var(--tw-ring-offset-shadow, 0 0 #0000), var(--tw-ring-shadow, 0 0 #0000), var(--tw-shadow); } `);
  await mount(
    n(20, (i) => `<div class="transition shadow-md hshadow sc${i % 10}" style="height: 2px"></div>`),
    scoped(`:scope * { --tw-ring-offset-shadow: 0 0 #0000; --tw-ring-shadow: 0 0 #0000; --tw-shadow: 0 0 #0000; --tw-shadow-colored: 0 0 #0000; }
      :scope .shadow-md { --tw-shadow: 0 4px 6px -1px rgb(0 0 0 / 0.1), 0 2px 4px -2px rgb(0 0 0 / 0.1); --tw-shadow-colored: 0 4px 6px -1px var(--tw-shadow-color), 0 2px 4px -2px var(--tw-shadow-color); box-shadow: var(--tw-ring-offset-shadow, 0 0 #0000), var(--tw-ring-shadow, 0 0 #0000), var(--tw-shadow); }
      ${colours} ${sizes}
      :scope .transition { transition-property: color, background-color, box-shadow, filter; transition-duration: 150ms; }
      :scope .hshadow:hover { --tw-shadow: 0 10px 15px -3px rgb(0 0 0 / 0.1), 0 4px 6px -4px rgb(0 0 0 / 0.1); box-shadow: var(--tw-ring-offset-shadow, 0 0 #0000), var(--tw-ring-shadow, 0 0 #0000), var(--tw-shadow); }`),
  );
  assert.deepEqual(await offs(), []);
  assert.deepEqual(await drops(), []);
});

test("a positioned pseudo-element whose content a state rule gives counts as the whole mount before it is drawn", async () => {
  await mount(n(20, () => `<div class="g" style="height: 2px"></div>`), scoped(`:scope .g::before { position: absolute; inset: 0; background: linear-gradient(red, blue); } :scope .g:hover::before { content: ""; }`));
  assert.deepEqual((await drops()).flat(), [{ kind: "area", n: 16 }]);
});

test("a pseudo-element's painted area is its own box (positioned over the mount), and ::first-line is measured too", async () => {
  await mount(n(20, (i) => `<div id="g${i}" class="g" style="height: 2px"></div>`), scoped(`:scope .g::before { content: ""; position: absolute; inset: 0; background: linear-gradient(red, blue); }`));
  // each gradient covers the mount: 4 layers, so 16 mounts' worth holds 4 of the 20
  assert.deepEqual((await drops()).flat(), [{ kind: "area", n: 16 }]);
  await mount(n(200, (i) => `<p id="p${i}" class="p">x</p>`), scoped(`:scope .p::first-line { text-shadow: 0 0 2px red; }`));
  assert.deepEqual((await drops()).flat(), [{ kind: "textShadow", n: 72 }]);
});

test("a mount the frame backstop hides for a trial is not measured; shown again it is", async () => {
  await mount(`<div id="x"></div>`, scoped(""));
  await change(`document.getElementById("m").style.setProperty("content-visibility", "hidden"); document.getElementById("css").sheet.insertRule('#x.on { filter: blur(100px) }'); document.getElementById("x").classList.add("on");`);
  assert.deepEqual(await offs(), []);
  await change(`document.getElementById("m").style.removeProperty("content-visibility")`);
  assert.deepEqual(await offs(), ["x:filter"]);
});

test("a slot drawn inside the mount counts toward it: its elements are not a budget apart", async () => {
  const blend = (id: string): string => `<div id="${id}" style="backdrop-filter: blur(2px)"></div>`;
  // 3 here and 3 in a slot: 6 in the mount, 2 past its 4
  const first = await mount(n(3, (i) => blend(`o${i}`)) + `<div data-bathysphere-l3-mount=""><div data-bs-plugin="p">${n(3, (i) => blend(`s${i}`))}</div></div>`);
  assert.deepEqual(first, ["s1:backdrop-filter", "s2:backdrop-filter"]);
});

test("dashes: more than 1,000 in one stroke, or 10,000 in the mount, turn the dash array off", async () => {
  const first = await mount(
    `<svg width="1000" height="100"><path id="p" d="M0 0 H3000" stroke="red" stroke-dasharray="1 1"/>` +
      // an odd array repeats: 1 is 1 1, 500 dashes in 1,000px
      n(21, (i) => `<line id="l${i}" x1="0" y1="${i}" x2="1000" y2="${i}" stroke="red" style="stroke-dasharray: 1"/>`) +
      `</svg>`,
  );
  assert.deepEqual(first, ["l20:stroke-dasharray", "p:stroke-dasharray"]);
  assert.deepEqual(await drops(), [
    [
      { kind: "dashesStroke", n: 1 },
      { kind: "dashesMount", n: 1 },
    ],
  ]);
});

test("the painted area: a gradient counts 4 layers, and what goes past 16 times the mount's area is turned off", async () => {
  const layer = (id: string, bg: string): string => `<div id="${id}" style="position: absolute; inset: 0; background: ${bg}"></div>`;
  const first = await mount(n(4, (i) => layer(`g${i}`, "linear-gradient(red, blue)")) + layer("g4", "radial-gradient(red, blue)") + layer("c", "red"), "", "100px");
  assert.deepEqual(first, ["c:background-color", "g4:background-image"]);
  assert.deepEqual(await drops(), [[{ kind: "area", n: 2 }]]);
});

test("an element a use, a pattern or a mask shows again draws none of the budgeted effects", async () => {
  const first = await mount(
    `<svg width="100" height="100"><defs><g id="g" style="filter: blur(1px)"><circle id="gc" r="5" style="transform: rotateY(10deg)"/></g>` +
      `<pattern id="pt" width="10" height="10"><rect id="pr" width="5" height="5" style="filter: brightness(2)"/></pattern>` +
      `<mask id="mk"><rect id="mr" width="5" height="5" stroke="red" stroke-dasharray="2"/></mask></defs>` +
      `<use href="#g"/><rect id="own" width="5" height="5" style="filter: blur(1px)"/></svg>`,
  );
  assert.deepEqual(first, ["g:filter", "gc:transform", "mr:stroke-dasharray", "pr:filter"]);
  assert.deepEqual(await drops(), [[{ kind: "reused", n: 4 }]]);
});

test("it measures again on each event it watches in the mount (at most 10 times a second), though nothing in the mount changed; not on hover", async () => {
  const events = ["animationstart", "transitionrun", "pointerdown", "focusin", "focusout", "change", "input"];
  await mount(n(events.length + 2, (i) => `<div id="e${i}"></div>`), scoped(""));
  await change("");
  // a rule the budget is not told of: no change it can see
  const heavy = (i: number): string => `document.getElementById("css").sheet.insertRule('#e${i} { filter: blur(100px) }');`;
  await change(heavy(events.length));
  assert.deepEqual(await offs(), []);
  for (const [i, e] of events.entries()) {
    await change(`${heavy(i)} document.getElementById("e${i}").dispatchEvent(new Event("${e}", { bubbles: true }))`);
    await page.waitForTimeout(150);
    await change("");
    assert.ok((await offs()).includes(`e${i}:filter`), e);
  }
  // hover is counted ahead from the plugin's sheets: a pointerover alone measures nothing again
  const last = events.length + 1;
  await change(`${heavy(last)} document.getElementById("e${last}").dispatchEvent(new Event("pointerover", { bubbles: true }))`);
  await page.waitForTimeout(150);
  assert.ok(!(await offs()).includes(`e${last}:filter`));
});

test("it measures again when a media query of the plugin's CSS changes, the mount's size changes, or the plugin's stylesheet does", async () => {
  await mount(
    `<div id="q" class="q"></div>` + n(17, (i) => `<div id="s${i}" style="position: absolute; left: 0; top: 0; width: 50px; height: 50px; background: red"></div>`),
    `@media (max-width: 1100px) { ${scoped(":scope .q { filter: blur(100px); }")} }`,
    "200px",
  );
  // (each change waits for the measures the one before brought: the first one's is the ResizeObserver's first call)
  await change("");
  assert.deepEqual(await drops(), []);
  const view = page as Page & { setViewportSize(s: { width: number; height: number }): Promise<void> };
  await view.setViewportSize({ width: 1000, height: 800 });
  await change("");
  assert.deepEqual(await offs(), ["q:filter"]);
  await view.setViewportSize({ width: 1280, height: 800 });
  await change("");
  // 17 squares of a sixteenth of the mount, then each the whole mount
  await change(`document.getElementById("w").style.width = document.getElementById("w").style.height = "50px"`);
  assert.deepEqual(await offs(), ["q:filter", "s16:background-color"]);
  await change(`document.getElementById("css").textContent = '${scoped(":scope #s0 { box-shadow: 0 0 99px red; }")}'`);
  assert.deepEqual(await offs(), ["q:filter", "s0:box-shadow", "s16:background-color"]);
});

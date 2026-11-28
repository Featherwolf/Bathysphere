// SPDX-License-Identifier: MIT
// The compatibility runtime (src/runtime/compat.ts) on its own, in Node: elements render top-down,
// hooks keep state per component position, effects run after the tree, trees are repaired to the
// host's rules. (End to end, inside fake-host, in e2e.test.ts.)
import assert from "node:assert/strict";
import { test } from "node:test";
import { serializeTree, validateWireTree, Button, Section, Slider, Text, Toggle } from "@bathysphere/sdk";
import {
  caption,
  Component,
  createContext,
  dk,
  h,
  optionChange,
  options,
  optionValue,
  renderTree,
  text,
  toast,
  useContext,
  useEffect,
  useState,
} from "../src/runtime/compat";

type Tree = { type: string; children?: Tree[]; [k: string]: unknown };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Renders `el` as a root; `refresh` re-renders it (as ctx.refresh would). */
function mount(el: () => unknown, title?: string): { tree: () => Tree; refreshes: number } {
  let latest: Tree;
  const state = { refreshes: 0 };
  const key = `test:${Math.random()}`;
  const draw = (): void => {
    latest = renderTree(key, refresh, title, el) as unknown as Tree;
  };
  const refresh = async (): Promise<boolean> => {
    state.refreshes++;
    draw();
    return true;
  };
  draw();
  return {
    tree: () => latest,
    get refreshes() {
      return state.refreshes;
    },
  };
}

function valid(t: Tree): void {
  const s = serializeTree(t as never);
  validateWireTree(s.tree);
}

function find(t: Tree, pred: (n: Tree) => boolean): Tree | undefined {
  if (pred(t)) return t;
  for (const c of t.children ?? []) {
    const r = find(c, pred);
    if (r) return r;
  }
  return undefined;
}

test("useState keeps state per component position and a change re-renders the surface", async () => {
  let set: ((n: number) => void) | undefined;
  function Counter(p: { label: string }): unknown {
    const [n, setN] = useState(0);
    set = setN;
    return h(Button, { label: `${p.label} ${n}`, onClick: () => setN(n + 1) });
  }
  const m = mount(() => h(Section, { title: "S" }, h(Counter, { label: "A" }), h(Counter, { label: "B" })), "Title");
  assert.equal(m.tree().type, "panel");
  assert.equal(m.tree().title, "Title");
  const labels = () => m.tree().children![0]!.children!.map((b) => b.label);
  assert.deepEqual(labels(), ["A 0", "B 0"]);
  const a = m.tree().children![0]!.children![0]!;
  (a.onClick as () => void)();
  await sleep(40);
  assert.deepEqual(labels(), ["A 1", "B 0"], "only the first counter changed");
  set!(5);
  await sleep(40);
  assert.deepEqual(labels(), ["A 1", "B 5"]);
  valid(m.tree());
});

test("effects run after the tree, once per deps change, and clean up on unmount", async () => {
  const log: string[] = [];
  let show = true;
  let setDep: ((v: number) => void) | undefined;
  function Child(): unknown {
    const [d, sd] = useState(1);
    setDep = sd;
    useEffect(() => {
      log.push(`run ${d}`);
      return () => log.push(`clean ${d}`);
    }, [d]);
    return h(Text, {}, `child ${d}`);
  }
  const m = mount(() => h(Section, {}, show ? h(Child, {}) : "gone"));
  assert.deepEqual(log, []);
  await sleep(5);
  assert.deepEqual(log, ["run 1"]);
  setDep!(2);
  await sleep(40);
  assert.deepEqual(log, ["run 1", "clean 1", "run 2"]);
  show = false;
  setDep!(3); // schedules a render in which Child is gone
  await sleep(40);
  const seen: string[] = log; // (deepEqual above narrowed `log`)
  assert.ok(seen.includes("clean 2") || seen.includes("clean 3"), seen.join(","));
  assert.equal(find(m.tree(), (n) => n.type === "text")?.text, "gone");
});

test("context providers reach consumers below them", () => {
  const Theme = createContext("plain");
  function Show(): unknown {
    return h(Text, {}, `theme ${useContext(Theme)}`);
  }
  const m = mount(() => h(Section, {}, h(Show, {}), h(Theme.Provider, { value: "dark" }, h(Show, {}))));
  assert.deepEqual(m.tree().children![0]!.children!.map((c) => c.text), ["theme plain", "theme dark"]);
});

test("class components keep their state", async () => {
  class Clicks extends Component<{}, { n: number }> {
    override state = { n: 0 };
    override render(): unknown {
      return h(Button, { label: `clicks ${this.state.n}`, onClick: () => this.setState({ n: this.state.n + 1 }) });
    }
  }
  const m = mount(() => h(Clicks, {}));
  const btn = () => m.tree().children![0]!;
  (btn().onClick as () => void)();
  await sleep(40);
  assert.equal(btn().label, "clicks 1");
});

test("a component that throws draws a callout; the rest of the tree survives", () => {
  function Bad(): unknown {
    throw new Error("boom");
  }
  const m = mount(() => h(Section, {}, h(Text, {}, "before"), h(Bad, {}), h(Text, {}, "after")));
  const kids = m.tree().children![0]!.children!;
  assert.deepEqual(kids.map((k) => k.type), ["text", "callout", "text"]);
  assert.match(String(kids[1]!.text), /Bad: boom/);
  valid(m.tree());
});

test("DOM elements become text, rows, images and lists; hidden ones vanish", () => {
  const m = mount(() =>
    h(
      "div",
      {},
      h("h2", {}, "Heading"),
      h("p", {}, "Some ", h("strong", {}, "bold"), " text"),
      h("div", { style: { display: "flex" } }, h(Button, { label: "x", onClick: () => undefined }), h(Button, { label: "y", onClick: () => undefined })),
      h("img", { src: "asset:assets/a.png", alt: "a" }),
      h("img", { src: "blob:nope" }),
      h("ul", {}, h("li", {}, "one"), h("li", {}, "two")),
      h("span", { style: { display: "none" } }, "hidden"),
      h("hr", {}),
    ),
  );
  const kids = m.tree().children!;
  assert.deepEqual(kids.map((k) => k.type), ["text", "text", "row", "image", "list", "divider"]);
  assert.equal(kids[0]!.variant, "heading");
  assert.equal(kids[1]!.text, "Some bold text");
  assert.deepEqual(kids[4]!.children!.map((c) => c.label), ["one", "two"]);
  valid(m.tree());
});

test("trees are repaired to the host's rules: keys, props, required values", () => {
  const m = mount(() =>
    h(
      Section,
      {},
      h(Text, { key: "k", variant: "huge" }, "a"),
      h(Text, { key: "k" }, "b"),
      h(Slider, { label: "s", min: 5, max: 1, value: 99, onChange: () => undefined }),
      h(Toggle, { label: h("b", {}, "bold label"), checked: true }),
      h(Button, {}, h("span", {}, "from children")),
      h(Section, { collapsible: true, title: "c" }, "inside"),
    ),
  );
  valid(m.tree());
  const kids = m.tree().children![0]!.children!;
  assert.notEqual(kids[0]!.key, kids[1]!.key, "keys are unique in the tree");
  assert.equal(kids[0]!.variant, undefined, "an invalid enum value is left out");
  assert.deepEqual([kids[2]!.min, kids[2]!.max, kids[2]!.value], [5, 6, 6], "a slider gets a valid range");
  assert.equal(kids[3]!.label, "bold label");
  assert.equal(kids[3]!.value, false, "Decky's checked is not a Bathysphere prop: the codemod maps it, the runtime drops it");
  assert.equal(kids[4]!.label, "from children");
  assert.ok(typeof kids[5]!.key === "string", "a collapsible section gets a key");
});

test("helpers: text, caption, Decky options, toasts", () => {
  assert.equal(text(["a", 1, null, h("b", {}, "c")]), "a1c");
  assert.equal(caption(undefined), null);
  assert.equal((caption("x") as { type: unknown }).type, Text);
  const opts = [{ data: 1, label: "One" }, { data: { x: 2 }, label: "Two" }, { label: "Group", options: [{ data: "s", label: "Sub" }] }];
  assert.deepEqual(options(opts), [
    { value: "number:1", label: "One" },
    { value: "#1", label: "Two" },
    { value: "s", label: "Group / Sub" },
  ]);
  assert.equal(optionValue(opts, { x: 2 }), "#1");
  let got: unknown;
  optionChange(opts, (o: unknown) => (got = o))("s");
  assert.deepEqual(got, { data: "s", label: "Group / Sub" });
  assert.deepEqual(toast({ title: h("b", {}, "T"), body: "x".repeat(400), duration: 50 }), { title: "T", body: `${"x".repeat(299)}…`, durationMs: 1000 });
  assert.equal(typeof dk.inputEvent, "function");
  let v = "";
  dk.inputEvent((e: { target: { value: string } }) => (v = e.target.value))("typed");
  assert.equal(v, "typed");
});

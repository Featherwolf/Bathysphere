// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  asset,
  Badge,
  Button,
  Callout,
  Card,
  Chips,
  Code,
  Column,
  createElement,
  Divider,
  Field,
  Fragment,
  h,
  Image,
  Instructions,
  List,
  ListItem,
  MediaGallery,
  Panel,
  Progress,
  RichText,
  Row,
  Section,
  Select,
  Setting,
  Skeleton,
  Slider,
  Spacer,
  Tabs,
  Tags,
  Text,
  TextField,
  Toggle,
  ui,
  serializeTree,
  Video,
  type Element,
  type GalleryItem,
} from "@bathysphere/sdk";
import { jsx, jsxs } from "@bathysphere/sdk/jsx-runtime";
import { jsxDEV, Fragment as DevFragment } from "@bathysphere/sdk/jsx-dev-runtime";

const noop = (): void => {};
const opts = [{ value: "a", label: "A" }, { value: "b", label: "B" }];
const tabs = [{ id: "one", label: "One" }, { id: "two", label: "Two" }];
const sources = [{ url: "https://video.akamai.steamstatic.com/a.webm", type: "video/webm" }];
const items: GalleryItem[] = [{ kind: "image", key: "a", thumb: "asset:assets/t.png", full: "asset:assets/f.png" }];
const details = { title: "About", body: "Longer text", lines: ["one"] };

describe("JSX intrinsic tags equal builders", () => {
  test("every node type", () => {
    const pairs: Array<[Element, Element, string]> = [
      [<panel title="P" />, ui.panel({ title: "P" }), "panel"],
      [<section title="S" />, ui.section({ title: "S" }), "section"],
      [<row gap={2} align="center" />, ui.row({ gap: 2, align: "center" }), "row"],
      [<column gap={4} />, ui.column({ gap: 4 }), "column"],
      [<text variant="heading">Hello</text>, ui.text("Hello", { variant: "heading" }), "text children"],
      [<text text="Hello" wrap />, ui.text({ text: "Hello", wrap: true }), "text prop"],
      [<image src={asset("assets/a.png")} alt="A" width={10} />, ui.image({ src: "asset:assets/a.png", alt: "A", width: 10 }), "image"],
      [<divider />, ui.divider(), "divider"],
      [<spacer key="s" />, ui.spacer({ key: "s" }), "spacer"],
      [<progress value={0.5} label="Half" />, ui.progress({ value: 0.5, label: "Half" }), "progress"],
      [<progress value={null} />, ui.progress({ value: null }), "progress busy"],
      [<badge tone="bad">Error</badge>, ui.badge("Error", { tone: "bad" }), "badge"],
      [<button variant="primary" onClick={noop}>Save</button>, ui.button({ label: "Save", variant: "primary", onClick: noop }), "button children"],
      [<button label="Save" disabled onClick={noop} />, ui.button({ label: "Save", disabled: true, onClick: noop }), "button label"],
      [<toggle label="T" value onChange={noop} />, ui.toggle({ label: "T", value: true, onChange: noop }), "toggle"],
      [<slider label="S" min={0} max={5} step={1} value={3} notches={[{ value: 0, label: "0" }]} onChange={noop} />, ui.slider({ label: "S", min: 0, max: 5, step: 1, value: 3, notches: [{ value: 0, label: "0" }], onChange: noop }), "slider"],
      [<select label="M" options={opts} value="a" onChange={noop} />, ui.select({ label: "M", options: opts, value: "a", onChange: noop }), "select"],
      [<textField label="N" value="v" secret onSubmit={noop} />, ui.textField({ label: "N", value: "v", secret: true, onSubmit: noop }), "textField"],
      [<list><listItem label="a" /><listItem onClick={noop}>b</listItem></list>, ui.list(ui.listItem({ label: "a" }), ui.listItem({ label: "b", onClick: noop })), "list"],
      [<listItem label="L" trailing="2 h" description="d" />, ui.listItem({ label: "L", trailing: "2 h", description: "d" }), "listItem"],
      [<tabs tabs={tabs} value="one" onChange={noop}><text>first</text></tabs>, ui.tabs({ tabs, value: "one", onChange: noop }, ui.text("first")), "tabs"],
      [<text date={1700000000} dateStyle="long" />, ui.text({ date: 1700000000, dateStyle: "long" }), "text date"],
      [<text number={3.5} text="{} GB" tone="good" icon="info" />, ui.text("{} GB", { number: 3.5, tone: "good", icon: "info" }), "text number"],
      [<section key="adv" title="Advanced" subtitle="More" collapsible defaultOpen={false} onToggle={noop} />, ui.section({ key: "adv", title: "Advanced", subtitle: "More", collapsible: true, defaultOpen: false, onToggle: noop }), "section"],
      [<row wrap />, ui.row({ wrap: true }), "row wrap"],
      [<button details={details} actionLabel="Run" actions={{ secondary: { label: "Edit", handler: noop } }} onClick={noop}>Go</button>, ui.button({ label: "Go", details, actionLabel: "Run", actions: { secondary: { label: "Edit", handler: noop } }, onClick: noop }), "button phase A"],
      [<code copy={false}>upower --dump</code>, ui.code("upower --dump", { copy: false }), "code"],
      [<callout title="Heads up" tone="warn">Restart Steam.</callout>, ui.callout("Restart Steam.", { title: "Heads up", tone: "warn" }), "callout"],
      [<instructions id="report" steps={[0]} />, ui.instructions({ id: "report", steps: [0] }), "instructions"],
      [<setting key="fontSize" />, ui.setting("fontSize"), "setting"],
      [<video key="t" poster="asset:assets/p.png" sources={sources} loop />, ui.video({ key: "t", poster: "asset:assets/p.png", sources, loop: true }), "video"],
      [<richText format="markdown" clamp={3}>**bold**</richText>, ui.richText("**bold**", { format: "markdown", clamp: 3 }), "richText"],
      [<mediaGallery key="g" items={items} dwellMs={2000} onIndexChange={noop} />, ui.mediaGallery({ key: "g", items, dwellMs: 2000, onIndexChange: noop }), "mediaGallery"],
      [<card tone="good" onClick={noop}><text>t</text></card>, ui.card({ tone: "good", onClick: noop }, ui.text("t")), "card"],
      [<chips value="a" options={opts} onChange={noop} />, ui.chips({ value: "a", options: opts, onChange: noop }), "chips"],
      [<skeleton shape="strip" count={4} />, ui.skeleton({ shape: "strip", count: 4 }), "skeleton"],
      [<tags items={["Indie"]} />, ui.tags(["Indie"]), "tags"],
      [<field label="Released" date={1700000000} />, ui.field({ label: "Released", date: 1700000000 }), "field"],
      [<listItem label="l" description="Played {}" date={5} tone="bad" />, ui.listItem({ label: "l", description: "Played {}", date: 5, tone: "bad" }), "listItem phase B"],
      [<image src="https://shared.akamai.steamstatic.com/a.jpg" alt="" size="hero" aspect="16:9" zoomable />, ui.image({ src: "https://shared.akamai.steamstatic.com/a.jpg", alt: "", size: "hero", aspect: "16:9", zoomable: true }), "image phase B"],
    ];
    for (const [a, b, name] of pairs) assert.deepEqual(a, b, name);
  });

  test("nested tree with expressions, conditionals, arrays and keys", () => {
    const items = ["x", "y"];
    const name = "Alice";
    const hidden = false;
    const tree = (
      <panel title="Notes">
        <section title="Today">
          Hello {name}!
          {hidden && <badge>never</badge>}
          {null}
          <row gap={1}>
            {items.map((i) => (
              <button key={i} onClick={noop}>
                {i}
              </button>
            ))}
          </row>
        </section>
        <divider />
      </panel>
    );
    const built = ui.panel(
      { title: "Notes" },
      ui.section({ title: "Today" }, ui.text("Hello Alice!"), ui.row({ gap: 1 }, ui.button({ key: "x", label: "x", onClick: noop }), ui.button({ key: "y", label: "y", onClick: noop }))),
      ui.divider(),
    );
    assert.deepEqual(tree, built);
  });

  test("numbers and multiple strings in text children are joined", () => {
    const n = 3;
    assert.deepEqual(<text>{n} of {10} done</text>, ui.text("3 of 10 done"));
    assert.deepEqual(<text>{""}</text>, ui.text(""));
    assert.deepEqual(<text>{null}</text>, ui.text(""));
  });

  test("text-like nodes reject node children and double text", () => {
    assert.throws(() => <text>{(<divider />) as any}</text>, /children must be text/);
    assert.throws(() => <text text="a">b</text>, /not both/);
    assert.throws(() => (<button onClick={noop} />) as unknown, /needs a "label"/);
    assert.throws(() => jsx("divider", { children: "x" }), /does not take children/);
    assert.throws(() => jsx("blink", {}), /unknown UI node type "blink"/);
  });
});

describe("capitalised components equal intrinsic tags", () => {
  test("every component", () => {
    const pairs: Array<[Element, Element, string]> = [
      [<Panel title="P"><Text>x</Text></Panel>, <panel title="P"><text>x</text></panel>, "Panel"],
      [<Section title="S" />, <section title="S" />, "Section"],
      [<Row gap={1} />, <row gap={1} />, "Row"],
      [<Column align="start" />, <column align="start" />, "Column"],
      [<Text variant="muted">t</Text>, <text variant="muted">t</text>, "Text"],
      [<Image src="asset:a.png" alt="a" />, <image src="asset:a.png" alt="a" />, "Image"],
      [<Divider />, <divider />, "Divider"],
      [<Spacer />, <spacer />, "Spacer"],
      [<Progress value={1} />, <progress value={1} />, "Progress"],
      [<Badge tone="good">ok</Badge>, <badge tone="good">ok</badge>, "Badge"],
      [<Button onClick={noop}>Go</Button>, <button onClick={noop}>Go</button>, "Button"],
      [<Toggle label="t" value={false} onChange={noop} />, <toggle label="t" value={false} onChange={noop} />, "Toggle"],
      [<Slider label="s" min={1} max={2} step={1} value={1} onChange={noop} />, <slider label="s" min={1} max={2} step={1} value={1} onChange={noop} />, "Slider"],
      [<Select label="s" options={opts} value="b" onChange={noop} />, <select label="s" options={opts} value="b" onChange={noop} />, "Select"],
      [<TextField label="f" value="" placeholder="p" onChange={noop} />, <textField label="f" value="" placeholder="p" onChange={noop} />, "TextField"],
      [<List><ListItem label="i" /></List>, <list><listItem label="i" /></list>, "List"],
      [<ListItem onClick={noop}>i</ListItem>, <listItem onClick={noop}>i</listItem>, "ListItem"],
      [<Tabs tabs={tabs} value="two" onChange={noop}><Text>2</Text></Tabs>, <tabs tabs={tabs} value="two" onChange={noop}><text>2</text></tabs>, "Tabs"],
      [<Code>ls</Code>, <code>ls</code>, "Code"],
      [<Callout tone="bad">c</Callout>, <callout tone="bad">c</callout>, "Callout"],
      [<Instructions id="x" />, <instructions id="x" />, "Instructions"],
      [<Setting key="sync" />, <setting key="sync" />, "Setting"],
      [<Video key="v" poster="asset:p.png" sources={sources} />, <video key="v" poster="asset:p.png" sources={sources} />, "Video"],
      [<RichText>{"<p>x</p>"}</RichText>, <richText>{"<p>x</p>"}</richText>, "RichText"],
      [<MediaGallery key="g" items={items} />, <mediaGallery key="g" items={items} />, "MediaGallery"],
      [<Card clampLines={2}><Text>t</Text></Card>, <card clampLines={2}><text>t</text></card>, "Card"],
      [<Chips value="a" options={opts} onChange={noop} />, <chips value="a" options={opts} onChange={noop} />, "Chips"],
      [<Skeleton shape="hero" />, <skeleton shape="hero" />, "Skeleton"],
      [<Tags items={["a", "b"]} />, <tags items={["a", "b"]} />, "Tags"],
      [<Field label="l" value="v" />, <field label="l" value="v" />, "Field"],
    ];
    for (const [a, b, name] of pairs) assert.deepEqual(a, b, name);
  });

  test("keys on components end up on the produced node", () => {
    assert.deepEqual(<Button key="save" onClick={noop}>Save</Button>, ui.button({ key: "save", label: "Save", onClick: noop }));
    assert.deepEqual(<Text key={7}>x</Text>, ui.text("x", { key: "7" }));
  });

  test("components can be called directly", () => {
    assert.deepEqual(Button({ label: "Go", onClick: noop }), ui.button({ label: "Go", onClick: noop }));
    assert.deepEqual(Divider(), ui.divider());
    assert.deepEqual(Setting({ key: "sync" }), ui.setting("sync"));
    assert.deepEqual(Video({ key: "v", poster: "asset:p.png", sources }), ui.video({ key: "v", poster: "asset:p.png", sources }));
  });

  test("a JSX tree with every v1.1 node serializes and passes the host rules", () => {
    let n = 0;
    const tree = (
      <Panel title="v1.1">
        <Section key="s" title="S" collapsible onToggle={noop}>
          <Text date={1700000000} />
          <Code>echo hi</Code>
        </Section>
        <Callout title="t">c</Callout>
        <Instructions id="x" steps={[0]} />
        <Setting key="k" />
        <Video key="v" poster="asset:assets/p.png" sources={sources} />
        <RichText format="bbcode">[b]x[/b]</RichText>
        <MediaGallery key="g" items={items} />
        <Card onClick={noop}>
          <Text>inside</Text>
          <Tags items={["a"]} />
          <Field label="Size" value="{} GB" number={1.5} />
          <Skeleton shape="lines" />
        </Card>
        <Chips value="a" options={opts} onChange={noop} />
      </Panel>
    );
    const s = serializeTree(tree, () => ++n);
    assert.equal((s.tree as any).children.length, 9);
    // onToggle, the card's onClick and chips' onChange share one function, hence one id.
    assert.equal(n, 1);
    assert.equal(s.handlers.size, 1);
  });
});

describe("Fragment and user components", () => {
  test("fragments are flattened into the parent", () => {
    const tree = (
      <column>
        <>
          <text>a</text>
          <>
            <text>b</text>
          </>
        </>
        <Fragment>
          <divider />
        </Fragment>
      </column>
    );
    assert.deepEqual(tree, ui.column(ui.text("a"), ui.text("b"), ui.divider()));
  });

  test("strings inside fragments merge with surrounding text in containers and text nodes", () => {
    assert.deepEqual(<column>a<>b</>c</column>, ui.column(ui.text("abc")));
    assert.deepEqual(<text>x{(<>y</>) as any}</text>, ui.text("xy"));
  });

  test("function components: props, children, keys, and returning null/arrays/strings", () => {
    function Stat(props: { label: string; value: number; children?: unknown }) {
      return (
        <row gap={1}>
          <text variant="muted">{props.label}</text>
          <text>{props.value}</text>
        </row>
      );
    }
    const Nothing = (): null => null;
    const Many = () => [<text>1</text>, <text>2</text>];
    const Words = () => "plain words";
    const Wrapper = (p: { children?: any }) => <section title="W">{p.children}</section>;
    const tree = (
      <panel>
        <Stat key="fps" label="FPS" value={60} />
        <Nothing />
        <Many />
        <Words />
        <Wrapper>
          <divider />
        </Wrapper>
      </panel>
    );
    assert.deepEqual(
      tree,
      ui.panel(
        {},
        ui.row({ key: "fps", gap: 1 }, ui.text("FPS", { variant: "muted" }), ui.text("60")),
        ui.text("1"),
        ui.text("2"),
        ui.text("plain words"),
        ui.section({ title: "W" }, ui.divider()),
      ),
    );
  });

  test("a component returning an unknown node type throws", () => {
    const Bad = () => ({ type: "marquee" }) as any;
    assert.throws(() => <Bad />, /unknown UI node type "marquee"/);
    assert.throws(() => jsx(42 as any, {}), /invalid JSX element type/);
  });
});

describe("runtime entry points", () => {
  test("jsx/jsxs/jsxDEV/createElement/h agree", () => {
    const expected = ui.row({ key: "k", gap: 1 }, ui.text("a"), ui.text("b"));
    assert.deepEqual(jsxs("row", { gap: 1, children: [jsx("text", { children: "a" }), jsx("text", { children: "b" })] }, "k"), expected);
    assert.deepEqual(jsxDEV("row", { gap: 1, children: [jsxDEV("text", { children: "a" }, undefined, false, {}, null), ui.text("b")] }, "k", true, { fileName: "x.tsx" }, null), expected);
    assert.deepEqual(createElement("row", { gap: 1, key: "k" }, createElement("text", null, "a"), createElement(Text, null, "b")), expected);
    assert.deepEqual(h("row", { key: "k", gap: 1 }, [h("text", { text: "a" }), h("text", { text: "b" })]), expected);
    assert.equal(DevFragment, Fragment);
  });

  test("key after a spread (createElement path) still works", () => {
    const props = { label: "x", onClick: noop };
    assert.deepEqual(<button {...props} key="after" />, ui.button({ ...props, key: "after" }));
  });

  test("JSX trees serialize identically to builder trees", () => {
    let i = 0;
    const a = serializeTree(<panel title="t"><button onClick={noop}>b</button><toggle label="x" value onChange={noop} /></panel>, () => ++i).tree;
    let j = 0;
    const b = serializeTree(ui.panel({ title: "t" }, ui.button({ label: "b", onClick: noop }), ui.toggle({ label: "x", value: true, onChange: noop })), () => ++j).tree;
    assert.deepEqual(a, b);
  });
});

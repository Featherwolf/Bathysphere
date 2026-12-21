// SPDX-License-Identifier: MIT
/**
 * Sample plugin rendered by `scripts/gen-fixtures.mjs`. It exercises the SDK the way plugins do:
 * JSX (intrinsic tags and capitalised components), the `ui.*` builders, fragments, conditional
 * and numeric children, keys, `null` props, a lone surrogate, the §6 limits, every Phase A and
 * Phase B node, re-rendering after a UI event, a modal, and every `host.*` broker method.
 *
 * The trees it renders are written to `schemas/fixtures/ui-trees/sdk-generated/` and validated by
 * bathys-proto (`crates/bathys-proto/tests/sdk_interop.rs`); the broker calls it makes are written
 * to `schemas/fixtures/broker/sdk-calls.json` and checked against the host's param types.
 */
import {
  asset,
  Badge,
  Button,
  Callout,
  Card,
  Chips,
  Code,
  Column,
  definePlugin,
  Divider,
  ERROR_CODES,
  EVENT_NAMES,
  Field,
  Fragment,
  HOST_API_VERSION,
  host,
  Image,
  Instructions,
  LIMITS,
  List,
  ListItem,
  MediaGallery,
  NODE_TYPES,
  Panel,
  PERMISSIONS,
  Progress,
  RichText,
  Row,
  Section,
  Select,
  Setting,
  Skeleton,
  Slider,
  Spacer,
  SURFACE_KINDS,
  Tabs,
  Tags,
  Text,
  TextField,
  Toggle,
  ui,
  Video,
  type Element,
  type Manifest,
  type PluginHandle,
  type SurfaceRef,
} from "@bathysphere/sdk";

/** The SDK's name tables, for `sdk-constants.json`. */
export const sdk = { HOST_API_VERSION, ERROR_CODES, EVENT_NAMES, SURFACE_KINDS, PERMISSIONS, NODE_TYPES, LIMITS };

/** Render cases, in order: `[fixture name, surface, contribution id, inst, ctx]`. */
export const RENDERS: ReadonlyArray<readonly [string, "panel" | "gamePageSection" | "quickAccessTab", string, number, Record<string, unknown>]> = [
  ["notes-jsx", "panel", "notes-jsx", 1, {}],
  ["notes-builders", "panel", "notes-builders", 2, {}],
  ["every-node-intrinsics", "panel", "every-node-intrinsics", 3, {}],
  ["every-node-components", "panel", "every-node-components", 4, { appid: 570 }],
  ["edge-cases", "panel", "edge-cases", 5, {}],
  ["limit-depth-32", "quickAccessTab", "limit-depth-32", 6, {}],
  ["limit-handlers-500", "quickAccessTab", "limit-handlers-500", 7, {}],
  ["limit-strings-4096-bytes", "quickAccessTab", "limit-strings", 8, {}],
  ["phase-a", "panel", "phase-a", 9, {}],
  ["phase-b", "panel", "phase-b", 10, {}],
  ["limit-remote-images-200", "quickAccessTab", "limit-remote-images", 11, {}],
  ["game-page-section", "gamePageSection", "game-notes", 12, { appid: 570, name: "Dota 2", isShortcut: false, installed: true }],
  ["game-page-section-shortcut", "gamePageSection", "game-notes", 13, { appid: 3123456789, name: "Emulator", isShortcut: true, installed: true }],
  ["quick-access-tab", "quickAccessTab", "performance", 14, {}],
];

/** The manifest the generator gives the fake bridge: it declares everything the sample uses. */
export const MANIFEST: Manifest = {
  manifestVersion: 1,
  id: "io.github.featherwolf.sdk-sample",
  name: "SDK Sample",
  version: "1.1.0",
  description: "Renders every node and calls every broker method.",
  authors: ["Featherwolf"],
  license: "MIT",
  api: "^1.1",
  contributes: {
    panels: RENDERS.filter((r) => r[1] === "panel").map((r) => ({ id: r[2], title: r[0] })),
    gamePageSections: [{ id: "game-notes", title: "Notes" }],
    // At most 8 per kind (§3.2), so the limit trees render as quick access tabs.
    quickAccessTabs: RENDERS.filter((r) => r[1] === "quickAccessTab").map((r) => ({ id: r[2], title: r[2] === "performance" ? "Performance" : r[0] })),
    instructions: [
      {
        id: "battery-report",
        title: "Battery health report",
        admin: false,
        steps: [
          { text: "In Desktop Mode, open Konsole and run:", command: "upower --dump" },
          { text: "Read the energy-full line." },
        ],
      },
    ],
  },
  permissions: [
    "storage",
    "secrets",
    "files.plugin",
    "notifications",
    "network",
    "steam.apps.read",
    "steam.apps.launch",
    "steam.user.read",
    "steam.artwork",
    "steam.storage",
    "steam.movies",
    "system.bluetooth",
    "steam.home",
    "system.info",
    "system.performance",
    "system.battery",
    "display.looks",
    "clipboard.write",
    "steam.shim",
    "steam.apps.launchOptions",
    "steam.gamefiles.read",
    "steam.shortcuts.read",
    "fs.home.read",
    "session.env.read",
    "systemd.user.read",
    "system.sensors",
    "ui.openUrl",
    "system.power.advanced",
    "system.fan",
    "system.profiles",
    "fs.system.read",
  ],
  network: ["api.example.com", { host: "cdn.example.com", reason: "Downloads", when: "showPlaytime" }],
  media: { images: ["@steam-media"], video: ["@steam-media"] },
  launchOptions: { vars: [{ name: "XESS", values: "^(0|1)$" }, { name: "XESS_LOG", values: "^1$" }], args: [{ value: "-dx12" }, { value: "-dx11" }] },
  homeRead: [".cache/xess/driver-status"],
  envRead: ["VK_DRIVER_FILES"],
  userUnits: ["xess-check.service"],
  systemRead: ["/proc/cmdline", "/usr/share/vulkan/icd.d/intel_icd.x86_64.json"],
  settings: [
    { key: "showPlaytime", type: "toggle", label: "Show playtime", default: true },
    { key: "fontSize", type: "slider", label: "Font size", min: 10, max: 24, step: 1, default: 14 },
  ],
};

/** A 1×1 transparent PNG. */
const PNG_1X1 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const PNG = `data:image/png;base64,${PNG_1X1}`;
const HEADER = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/570/header.jpg";
const SHOT = (n: number) => `https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/570/ss_${n}.1920x1080.jpg`;
const TRAILER = "https://video.akamai.steamstatic.com/store_trailers/570/movie480_vp9.webm";

const state = {
  notes: ["Buy milk", "Beat the Ender Dragon"],
  draft: "",
  tab: "cpu",
  tdp: 10,
  fan: true,
  profile: "balanced",
  chip: "all",
};

const noop = (): void => {};

function NoteRow({ text, index }: { text: string; index: number }): Element {
  return (
    <ListItem
      key={index}
      label={text}
      description={`Note ${index + 1}`}
      trailing={String(text.length)}
      onClick={() => {
        state.notes.splice(index, 1);
      }}
    />
  );
}

/** Notes panel in JSX with components. */
function notesJsx(): Element {
  return (
    <Panel title="Battery Notes" key="root">
      <Section title="All notes">
        {state.notes.length === 0 && <Text variant="muted">No notes yet</Text>}
        <List>
          {state.notes.map((n, i) => (
            <NoteRow text={n} index={i} />
          ))}
        </List>
      </Section>
      <Section title="New note">
        <TextField
          label="Note"
          value={state.draft}
          placeholder="Type a note"
          onChange={(v) => {
            state.draft = v;
          }}
          onSubmit={(v) => {
            state.notes.push(v);
            state.draft = "";
          }}
        />
        <Row gap={2} align="end">
          <Badge tone={state.notes.length > 5 ? "warn" : "neutral"}>{state.notes.length} notes</Badge>
          <Spacer />
          <Button variant="danger" icon={asset("assets/trash.png")} disabled={state.notes.length === 0} onClick={() => void (state.notes = [])}>
            Clear
          </Button>
        </Row>
      </Section>
    </Panel>
  );
}

/** The same panel with the builders. */
function notesBuilders(): Element {
  return ui.panel(
    { title: "Battery Notes", key: "root" },
    ui.section(
      { title: "All notes" },
      state.notes.length === 0 && ui.text("No notes yet", { variant: "muted" }),
      ui.list(
        state.notes.map((n, i) =>
          ui.listItem({ key: i, label: n, description: `Note ${i + 1}`, trailing: String(n.length), onClick: () => void state.notes.splice(i, 1) }),
        ),
      ),
    ),
    ui.section(
      { title: "New note" },
      ui.textField({ label: "Note", value: state.draft, placeholder: "Type a note", onChange: (v) => void (state.draft = v), onSubmit: noop }),
      ui.row(
        { gap: 2, align: "end" },
        ui.badge(`${state.notes.length} notes`, { tone: "neutral" }),
        ui.spacer(),
        ui.button({ label: "Clear", variant: "danger", icon: asset("assets/trash.png"), disabled: false, onClick: noop }),
      ),
    ),
  );
}

/** Every v1 node type, written with lowercase JSX intrinsics. */
function everyNodeIntrinsics(): Element {
  return (
    <panel title="Every node (intrinsics)">
      <section title="Layout">
        <row gap={0} align="start">
          <text>a</text>
          <spacer />
          <text variant="caption">b</text>
        </row>
        <column gap={4} align="center">
          <text variant="heading" wrap>
            Heading
          </text>
          <divider />
          <text variant="mono">{42}</text>
        </column>
      </section>
      <section>
        <image src={asset("assets/cover.webp")} alt="Cover" width={320} height={180} />
        <image src={PNG} alt="" />
        <progress value={0.5} label="Half" />
        <progress value={null} />
        <badge tone="good">ok</badge>
      </section>
      <section title="Controls">
        <button variant="primary" onClick={noop}>
          Go
        </button>
        <toggle label="Fan" description="Spin the fan" value={state.fan} onChange={(v) => void (state.fan = v)} />
        <slider label="TDP" min={3} max={15} step={1} value={state.tdp} valueLabel={`${state.tdp} W`} notches={[{ value: 3, label: "3" }, { value: 15, label: "15" }]} onChange={(v) => void (state.tdp = v)} />
        <select label="Profile" options={[{ value: "balanced", label: "Balanced" }, { value: "performance", label: "Performance" }]} value={state.profile} onChange={(v) => void (state.profile = v)} />
        <textField label="Token" value="" secret onSubmit={noop} />
      </section>
      <list>
        <listItem label="Plain" />
        <listItem label="Clickable" icon={asset("assets/i.png")} onClick={noop} />
      </list>
      <tabs tabs={[{ id: "a", label: "A" }, { id: "b", label: "B" }]} value="a" onChange={noop}>
        <text>Tab A</text>
      </tabs>
    </panel>
  );
}

/** Every node type with the capitalised components (v1 and v1.1). */
function everyNodeComponents(): Element {
  return (
    <Panel title="Every node (components)">
      <Section title="Layout">
        <Row>
          <Text>left</Text>
          <Spacer />
          <Text>right</Text>
        </Row>
        <Column gap={1}>
          <Divider />
        </Column>
      </Section>
      <Image src={asset("assets/a.jpg")} alt="A" />
      <Progress value={1} />
      <Badge tone="bad">bad</Badge>
      <Button onClick={noop}>Button</Button>
      <Toggle label="Toggle" value={false} disabled onChange={noop} />
      <Slider label="Slider" min={-1} max={1} step={0.25} value={0} onChange={noop} />
      <Select label="Select" options={[{ value: "x", label: "X" }]} value="x" onChange={noop} />
      <TextField label="Field" value="v" onChange={noop} />
      <List>
        <ListItem label="Item" trailing="t" />
      </List>
      <Tabs tabs={[{ id: "only", label: "Only" }]} value="only" onChange={noop} />
      <Code>flatpak list --user</Code>
      <Callout title="Note">Restart the game to apply.</Callout>
      <Instructions id="battery-report" />
      <Setting key="fontSize" />
      <Video key="components-video" poster={asset("assets/poster.png")} sources={[{ url: TRAILER }]} />
      <RichText format="markdown">{"**Bold** and _italic_"}</RichText>
      <MediaGallery key="components-gallery" items={[{ kind: "image", key: "a", thumb: asset("assets/t.png"), full: asset("assets/f.png") }]} />
      <Card tone="neutral">
        <Text>A plain card</Text>
      </Card>
      <Chips value="x" options={[{ value: "x", label: "X" }]} onChange={noop} />
      <Skeleton shape="hero" />
      <Tags items={["Indie"]} />
      <Field label="Developer" value="Valve" />
    </Panel>
  );
}

/** Things that trip up hand-written trees. */
function edgeCases(): Element {
  const emoji = "Game 😀 night";
  return (
    <Panel title={"Ünïcødé — 日本語 — 😀"}>
      <>
        <Text key={7}>numeric key</Text>
        {[<Text>from an array</Text>, null, false, undefined, [<Divider />]]}
      </>
      {/* Cut through the emoji: the SDK sends U+FFFD instead of a lone surrogate. */}
      <Text wrap>{emoji.slice(0, 6)}</Text>
      <Button icon={null as unknown as undefined} variant={undefined} onClick={noop}>
        null and undefined props are left out
      </Button>
      <Fragment>
        <Text variant="muted">
          {1}
          {" + "}
          {2}
          {" = "}
          {3}
        </Text>
      </Fragment>
      <Section title={`quotes " and backslashes \\ and newlines \n`}>
        <Text>{"tabs\tand\u0001controls"}</Text>
        {/* code without a Copy button may hold any text. */}
        <Code copy={false}>{"bell\u0007 and zero​width"}</Code>
        <Text text={"{} placeholder with an emoji 😀"} number={1234567.891} />
      </Section>
    </Panel>
  );
}

function limitDepth(): Element {
  // panel > 30 columns > text = 32 levels.
  let node: Element = ui.text("32 levels deep");
  for (let i = 0; i < 30; i++) node = ui.column({ key: `c${i}` }, node);
  return ui.panel({ title: "Depth 32" }, node);
}

function limitHandlers(): Element {
  // 500 handler props sharing 250 functions: the host counts uses, not functions. Half of the
  // uses are actions handlers.
  const fns = Array.from({ length: 250 }, () => noop.bind(null));
  return ui.panel(
    { title: "500 handlers" },
    Array.from({ length: 250 }, (_, i) => ui.button({ label: `b${i}`, onClick: fns[i]!, actions: { secondary: { label: "X", handler: fns[(i + 1) % 250]! } } })),
  );
}

function limitStrings(): Element {
  return ui.panel(
    { title: "4 KB strings", key: "k".repeat(4096) },
    ui.text("a".repeat(4096)),
    ui.text("é".repeat(2048)),
    ui.text("😀".repeat(1024)),
    ui.button({ label: "b", onClick: noop, actionLabel: "😀".repeat(32), details: { title: "😀".repeat(80), body: "b".repeat(4096), lines: Array.from({ length: 32 }, () => "l".repeat(200)) } }),
  );
}

function limitRemoteImages(): Element {
  // 200 distinct remote image URLs; repeats count once.
  return ui.panel(
    { title: "200 remote images" },
    ui.row({ wrap: true }, Array.from({ length: 200 }, (_, i) => ui.image({ src: SHOT(i), alt: "", size: "thumb" }))),
    ui.image({ src: SHOT(0), alt: "again", lazy: true }),
  );
}

let modalPicks = 0;

/** Phase A nodes and props. */
function phaseA(ctx: SurfaceRef): Element {
  return (
    <Panel title="Phase A">
      <Section key="status" title="Status" subtitle="Updated just now" collapsible defaultOpen={false} onToggle={noop}>
        <Text text="Last sync: {}" date={1795996800} dateStyle="long" tone="good" />
        <Text number={-2.345} focusStop />
        <Text date={0} dateStyle="short" />
      </Section>
      <Button
        label="Pick a profile"
        icon="settings"
        actionLabel="Open"
        details={{ title: "Profiles", body: "Opens a modal with the profiles.", lines: ["Balanced", "Performance"] }}
        actions={{ secondary: { label: "Reset", handler: noop } }}
        onClick={() => {
          void host.ui.modal.open(ctx, profileModal);
        }}
      />
      <Toggle label="Fan" value={state.fan} onChange={noop} details={{ title: "Fan", body: "Lets the fan spin." }} actionLabel="Switch" />
      <Slider label="TDP" min={3} max={15} step={1} value={state.tdp} onChange={noop} details={{ title: "TDP", body: "Watts." }} actions={{ secondary: { label: "Default", handler: noop } }} />
      <Select label="Profile" options={[{ value: "balanced", label: "Balanced" }]} value="balanced" onChange={noop} actions={{ options: { label: "More", handler: noop } }} />
      <List>
        <ListItem label="Warn" tone="warn" details={{ title: "Why", body: "Because." }} actionLabel="Fix" actions={{ secondary: { label: "Ignore", handler: noop } }} />
      </List>
      <Code>{"upower --dump\n\tgrep energy"}</Code>
      <Callout title="Heads up" tone="warn" focusStop>
        Turning this on restarts Steam.
      </Callout>
      <Instructions id="battery-report" steps={[0]} />
      <Setting key="showPlaytime" />
    </Panel>
  );
}

function profileModal(): Element {
  return ui.panel(
    { title: "Profiles" },
    ui.chips({ value: "balanced", options: [{ value: "balanced", label: "Balanced" }, { value: "performance", label: "Performance" }], onChange: () => void modalPicks++ }),
    ui.button({ label: "Done", variant: "primary", onClick: noop }),
  );
}

/** Phase B nodes and props. */
function phaseB(): Element {
  return ui.panel(
    { title: "Phase B" },
    ui.image({ src: HEADER, srcFull: SHOT(1), alt: "Dota 2", fit: "cover", aspect: "460:215", size: "hero", lazy: false, zoomable: true }),
    ui.video({ key: "trailer", title: "Trailer", poster: HEADER, sources: [{ url: TRAILER, type: "video/webm" }], dash: "https://video.akamai.steamstatic.com/store_trailers/570/dash_av1.mpd", autoplay: "muted", loop: true }),
    ui.richText("<p>Patch <b>7.37</b> is out.</p><ul><li>New hero</li></ul>", { chunk: 1100, clamp: 6 }),
    ui.richText("[b]BBCode[/b] [url=https://store.steampowered.com/]store[/url]", { format: "bbcode", chunk: 0 }),
    ui.richText("| a | b |\n|---|---|\n| 1 | 2 |", { format: "markdown" }),
    ui.mediaGallery({
      key: "screenshots",
      items: [
        { kind: "image", key: "s1", thumb: SHOT(1), full: SHOT(1), title: "Screenshot 1" },
        { kind: "video", key: "t1", thumb: HEADER, poster: HEADER, sources: [{ url: TRAILER }], title: "Trailer" },
      ],
      dwellMs: 6000,
      startIndex: 1,
      onIndexChange: noop,
    }),
    ui.card(
      { tone: "good", onClick: noop, actionLabel: "Open", actions: { secondary: { label: "Hide", handler: noop } }, clampLines: 3 },
      ui.text("Card title", { variant: "heading", icon: "news" }),
      ui.text("Focusable cards hold only readable content."),
      ui.tags(["News", "Patch"]),
      ui.badge("New", { tone: "good", icon: "star" }),
    ),
    ui.card({ details: { title: "Card", body: "Details on a card." } }, ui.field({ label: "Size on disk", value: "{} GB", number: 39.24 })),
    ui.chips({ value: state.chip, options: [{ value: "all", label: "All" }, { value: "installed", label: "Installed" }], onChange: (v) => void (state.chip = v) }),
    ui.skeleton({ shape: "lines", count: 3 }),
    ui.skeleton({ shape: "strip" }),
    ui.skeleton({ shape: "bars", count: 12 }),
    ui.field({ label: "Released", date: 1373846400, dateStyle: "medium" }),
    ui.field({ label: "Players", number: 512345 }),
    ui.row({ gap: 1, wrap: true }, ui.progress({ value: 0.75, tone: "warn", label: "Battery" })),
    ui.list(ui.listItem({ label: "Last played", description: "On {}", date: 1700000000 }), ui.listItem({ label: "Hours", number: 6000.5, trailing: "h" })),
  );
}

function gamePage(ctx: { appid: number; name: string; isShortcut: boolean }): Element {
  return (
    <Panel title={`Notes for ${ctx.name}`}>
      <Text>{ctx.isShortcut ? "A non-Steam shortcut" : `App ${ctx.appid}`}</Text>
      {!ctx.isShortcut && <Button onClick={() => void host.steam.apps.launch(ctx.appid)}>Play</Button>}
    </Panel>
  );
}

function performanceTab(): Element {
  return (
    <Panel title="Performance">
      <Tabs key="tabs" tabs={[{ id: "cpu", label: "CPU" }, { id: "gpu", label: "GPU" }]} value={state.tab} onChange={(v) => void (state.tab = v)}>
        {state.tab === "cpu" ? (
          <Slider label="TDP" min={3} max={15} step={1} value={state.tdp} onChange={(v) => void (state.tdp = v)} />
        ) : (
          <Select label="GPU level" options={[{ value: "auto", label: "Auto" }, { value: "manual", label: "Manual" }]} value="auto" onChange={noop} />
        )}
      </Tabs>
      <Progress value={state.tdp / 15} label={`${state.tdp} W`} />
    </Panel>
  );
}

/** Registers the sample plugin with the bridge in `globalThis.__bathys`. */
export function register(): PluginHandle {
  return definePlugin({
    panels: {
      "notes-jsx": notesJsx,
      "notes-builders": notesBuilders,
      "every-node-intrinsics": everyNodeIntrinsics,
      "every-node-components": everyNodeComponents,
      "edge-cases": edgeCases,
      "phase-a": phaseA,
      "phase-b": phaseB,
    },
    gamePageSections: { "game-notes": gamePage },
    quickAccessTabs: {
      performance: performanceTab,
      "limit-depth-32": limitDepth,
      "limit-handlers-500": limitHandlers,
      "limit-strings": limitStrings,
      "limit-remote-images": limitRemoteImages,
    },
  });
}

/** Calls every broker method of §5.3 through `host.*` (each at least once). `parent` is an open surface. */
export async function exerciseHost(parent: SurfaceRef): Promise<void> {
  await host.plugin.info();
  await host.plugin.asset.read("i18n/de.json");
  await host.plugin.asset.readBytes("assets/icon.png");
  await host.settings.get();
  await host.events.subscribe(["app.started", "battery.changed"]);
  await host.storage.get("notes");
  await host.storage.set("notes", ["a", 1, { b: null, c: [true] }]);
  await host.storage.delete("notes");
  await host.storage.keys();
  await host.secrets.get("token");
  await host.secrets.set("token", "s3cret");
  await host.secrets.delete("token");
  await host.fs.read("a.txt");
  await host.fs.read("big.log", { offset: 4096, length: 1024 });
  await host.fs.readBytes("a.bin");
  await host.fs.write("a.txt", "hi");
  await host.fs.write("a.bin", new Uint8Array([0, 1, 255]));
  await host.fs.append("log.txt", "line\n");
  await host.fs.list();
  await host.fs.list("sub");
  await host.fs.delete("a.txt");
  await host.fs.stat("a.txt");
  await host.fs.home.read(".cache/xess/driver-status");
  await host.fs.home.read(".cache/xess/driver-status", { maxBytes: 64 });
  await host.fs.home.stat(".cache/xess/driver-status");
  await host.fs.system.read("/proc/cmdline");
  await host.fs.system.readBytes("/usr/share/vulkan/icd.d/intel_icd.x86_64.json", { maxBytes: 4096 });
  await host.fs.system.stat("/usr/share/vulkan/icd.d/intel_icd.x86_64.json");
  await host.toasts.show("Saved");
  await host.toasts.show({ title: "Saved", body: "3 notes", durationMs: 3000 });
  const res = await host.net.fetch("https://api.example.com/notes", {
    method: "post",
    headers: { "Content-Type": "application/json", "X-Trace": "1" },
    body: JSON.stringify({ a: 1 }),
    timeoutMs: 5000,
  });
  await res.json();
  await host.net.fetch("https://api.example.com/upload", { method: "PUT", body: new Uint8Array([1, 2, 3]) });
  await host.net.fetch("https://api.example.com/plain");
  await host.net.fetch("https://cdn.example.com/big.bin", { saveTo: "downloads/big.bin" });
  await host.steam.apps.list();
  await host.steam.apps.list({ installedOnly: true });
  await host.steam.apps.library();
  await host.steam.apps.library(1);
  await host.steam.apps.details(570);
  await host.steam.apps.current();
  await host.steam.apps.launch(570);
  await host.steam.apps.launchOptions.get(570);
  await host.steam.apps.launchOptions.set(570, { vars: { XESS: "1", XESS_LOG: null }, args: { add: ["-dx12"], remove: ["-dx11"] } });
  await host.steam.gamefiles.find(570, "install", ["*.dll", "libxess*"], { depth: 6, max: 5000 });
  await host.steam.gamefiles.find(570, "prefix", "*.ini");
  await host.steam.gamefiles.stat(570, "install", "game/bin/win64/dota2.exe");
  await host.steam.gamefiles.read(570, "install", "game/dota/gameinfo.gi");
  await host.steam.gamefiles.read(570, "prefix", "drive_c/game/log.txt", { fromEnd: true, maxBytes: 4096 });
  await host.steam.gamefiles.readBytes(570, "install", "game/bin/win64/dota2.exe", { offset: 0, maxBytes: 64 });
  await host.steam.gamefiles.fileVersion(570, "install", "game/bin/win64/dota2.exe");
  await host.steam.user.current();
  await host.steam.texts.get(["Settings_Bluetooth_Devices"]);
  await host.steam.artwork.set(570, "hero", asset("assets/hero.png"));
  await host.steam.artwork.set(570, "grid", "art/grid.png");
  await host.steam.artwork.reset(570, "grid");
  await host.steam.storage.usage("shaderCache");
  await host.steam.storage.clear("compatData", [570]);
  await host.steam.movies.set("boot", asset("assets/boot.webm"));
  await host.steam.movies.reset("boot");
  await host.system.info();
  await host.system.sensors.read();
  await host.system.sensors.read({ gpuClocks: true });
  await host.system.tdp.get();
  await host.system.tdp.set(12);
  await host.system.gpu.get();
  await host.system.gpu.set("manual", 1200);
  await host.system.gpu.set("auto");
  await host.system.profile.get();
  await host.system.profile.set("performance");
  await host.system.cpuBoost.get();
  await host.system.cpuBoost.set(false);
  await host.system.power.conflicts();
  await host.system.chargeLimit.get();
  await host.system.chargeLimit.set(80);
  await host.system.chargeBehaviour.get();
  await host.system.chargeBehaviour.set("inhibit-charge-awake");
  await host.system.hardware.get();
  await host.system.hardware.release(["boost", "fan"]);
  await host.system.hardware.release();
  await host.system.gpu.powerProfile.get();
  await host.system.gpu.powerProfile.set("3d_full_screen");
  await host.system.gpu.range.get();
  await host.system.gpu.range.set({ minMhz: 600, maxMhz: 1800 });
  await host.system.cpuGovernor.get();
  await host.system.cpuGovernor.set("powersave");
  await host.system.energy.get();
  await host.system.energy.set("power-saver");
  await host.system.boost.get();
  await host.system.boost.set({ mode: "manual", watts: 25 });
  await host.system.boost.set({ mode: "follow", offsetW: 2.5 });
  await host.system.epp.get();
  await host.system.epp.set({ p: "balance_power", e: "power" });
  await host.system.cpuLimits.get();
  await host.system.cpuLimits.set({ maxPerfPct: 80, coreTypeMaxMhz: { p: 3200 } });
  await host.system.socBalance.get();
  await host.system.socBalance.set({ balance: -2, offset: 1 });
  await host.system.fan.get();
  await host.system.fan.set("quiet");
  await host.system.profiles.get();
  await host.system.profiles.set([
    { id: "battery-saver", when: { power: "battery", batteryBelow: 30 }, set: { energy: "power-saver", fan: "quiet", boost: { mode: "off" } } },
    {
      id: "game-570",
      when: { app: 570, power: "ac" },
      set: {
        boost: { mode: "manual", watts: 25 },
        epp: { p: "performance" },
        cpuLimits: { maxPerfPct: 90 },
        socBalance: { balance: 1, offset: 0 },
        gpuRange: { minMhz: 800, maxMhz: 2000 },
        chargeBehaviour: "auto",
      },
    },
  ]);
  await host.system.profiles.clear();
  await host.steam.home.suggest(570, "Because you played Portal 2");
  await host.steam.home.clear();
  await host.system.bluetooth.get();
  await host.system.bluetooth.set(true);
  await host.system.bluetooth.connect("A0:AB:51:00:00:01", true);
  await host.display.look.set("warm");
  await host.display.look.clear();
  await host.session.env.read("session");
  await host.session.env.read("steam");
  await host.systemd.user.units();
  await host.clipboard.write("copied");
  await host.steam.call("Apps.GetResolutionOverrideForApp", 570);
  await host.steam.call("System.GetSystemInfo");
  await host.steam.unregister(1);
  await host.steam.store.get("appStore", "m_mapApps.size");
  await host.ui.refresh(parent);
  await host.ui.confirm({ title: "Delete all notes?", body: "This cannot be undone.", lines: ["2 notes"], ok: "Delete", cancel: "Keep", destructive: true });
  await host.ui.confirm({ title: "Continue?", body: "Plain confirm.", ok: "OK" });
  await host.ui.details({ title: "About", body: "SDK sample plugin." });
  const modal = await host.ui.modal.open(parent, profileModal);
  await host.ui.modal.close(modal.id);
  await host.ui.openUrl("https://store.steampowered.com/app/570/");
  await host.ui.navigate("/library/app/570");
  await host.ui.styles([".card { color: red; }"]);
  await host.ui.ref(parent, "strip", "scrollTo", { left: 120.5, behavior: "smooth" });
  await host.backend.call("get_notes", 570, null);
  await host.actions.run("ntp-on");
}

/** The modal's tree as `ui.modal.open` sent it (for the `modal` fixture). */
export const MODAL_TREE_FROM = "ui.modal.open";

// SPDX-License-Identifier: MIT
// Type-level tests: compiled by `tsc -p tsconfig.test.json` (never executed). Every
// `@ts-expect-error` must hit a real error, so loosening a type makes `npm test` fail.
import { asset, definePlugin, host, ui, Button, Setting, Slider, Video, type Manifest, type UINode, type WireNode } from "@bathysphere/sdk";

export function typeChecks(): unknown[] {
  const noop = (): void => {};
  const ok: unknown[] = [
    <panel title="t">
      <text variant="caption">x {1}</text>
      <row gap={4} align="end" />
      <button onClick={noop}>Save</button>
      <Button label="x" onClick={async () => {}} />
      <Slider label="s" min={0} max={1} step={0.1} value={0.5} onChange={(v) => void v.toFixed(1)} />
      <toggle label="t" value onChange={(v) => void (v satisfies boolean)} />
      <select label="s" options={[{ value: "a", label: "A" }]} value="a" onChange={(v) => void v.toUpperCase()} />
      <list>
        <listItem label="i" trailing="2 h" />
      </list>
    </panel>,
    ui.panel({ title: "t" }, ui.text("a"), null, false, [ui.divider()]),
    ui.list(ui.listItem({ label: "a" }), [ui.listItem({ label: "b" })]),
  ];

  // @ts-expect-error unknown intrinsic tag
  ok.push(<blink />);
  // @ts-expect-error leaf nodes take no children
  ok.push(<image src="asset:a.png" alt="a">x</image>);
  // @ts-expect-error button needs onClick
  ok.push(<button>Save</button>);
  // @ts-expect-error toggle value is a boolean
  ok.push(<toggle label="x" value="yes" onChange={noop} />);
  // @ts-expect-error gap is 0..4
  ok.push(<row gap={7} />);
  // @ts-expect-error unknown text variant
  ok.push(<text variant="huge">x</text>);
  // @ts-expect-error slider onChange receives a number
  ok.push(<slider label="s" min={0} max={1} step={1} value={0} onChange={(v: string) => void v} />);
  // @ts-expect-error text children must be text
  ok.push(<text>{ui.divider()}</text>);
  // @ts-expect-error builders require label on buttons
  ok.push(ui.button({ onClick: noop }));
  // @ts-expect-error ui.list accepts only list items
  ok.push(ui.list(ui.text("x")));
  // @ts-expect-error ui.tabs needs its props first
  ok.push(ui.tabs(ui.text("x")));
  // @ts-expect-error badge tone
  ok.push(ui.badge("b", { tone: "purple" }));
  // v1.1 nodes and props.
  ok.push(
    <panel>
      <text date={1} dateStyle="short" icon="clock" />
      <button icon="refresh" actions={{ options: { label: "More", handler: async () => {} } }} onClick={noop}>R</button>
      <section key="s" collapsible onToggle={(open) => void (open satisfies boolean)} />
      <mediaGallery key="g" items={[{ kind: "video", key: "v", thumb: "asset:t.png", poster: "asset:p.png", sources: [{ url: "https://x.example.com/a.mp4" }] }]} onIndexChange={(i) => void i.toFixed(0)} />
      <chips value="a" options={[{ value: "a", label: "A" }]} onChange={(v) => void v.toUpperCase()} />
      <skeleton shape="bars" />
      <Setting key="sync" />
      <Video key="v" poster={asset("assets/p.png")} sources={[{ url: "https://x.example.com/a.mp4" }]} />
    </panel>,
  );
  // @ts-expect-error unknown icon name
  ok.push(<button icon="rocket" onClick={noop}>x</button>);
  // @ts-expect-error a video needs a key
  ok.push(ui.video({ poster: "asset:p.png", sources: [] }));
  // @ts-expect-error a setting needs its key
  ok.push(<setting />);
  // @ts-expect-error skeleton shape
  ok.push(<skeleton shape="circle" />);
  // @ts-expect-error dateStyle
  ok.push(<text date={1} dateStyle="full" />);
  // @ts-expect-error actions handlers are functions
  ok.push(ui.button({ label: "b", onClick: noop, actions: { secondary: { label: "x", handler: "h:1" } } }));
  // @ts-expect-error gallery items need a kind
  ok.push(<mediaGallery key="g" items={[{ key: "a", thumb: "asset:t.png", full: "asset:f.png" }]} />);

  // Wire nodes carry handler ids, authored nodes carry functions.
  const wire: WireNode = { type: "button", label: "x", onClick: "h:1" };
  // @ts-expect-error a wire handler is an id, not a function
  const wireBad: WireNode = { type: "button", label: "x", onClick: noop };
  // @ts-expect-error an authored handler is a function, not an id
  const authoredBad: UINode = { type: "button", label: "x", onClick: "h:1" };
  ok.push(wire, wireBad, authoredBad);

  // host.* argument and result types.
  void host.steam.apps.details(440).then((d) => d.name.toUpperCase() + String(d.isShortcut) + (d.compatTool?.perGame ?? ""));
  // @ts-expect-error appid is a number
  void host.steam.apps.details("440");
  // @ts-expect-error unknown artwork kind
  void host.steam.artwork.set(1, "banner", "a.png");
  // @ts-expect-error artwork comes from a path now, not bytes
  void host.steam.artwork.set(1, "hero", new Uint8Array());
  void host.steam.apps.launchOptions.get(1).then((o) => o.managed.vars.XESS ?? o.warnings.includes("unparsed"));
  void host.steam.apps.launchOptions.set(1, { vars: { XESS: null }, args: { add: ["-dx12"] } }).then((r) => r.text.length);
  void host.steam.gamefiles.find(1, "prefix", ["*.dll"]).then((r) => r.files.map((f) => f.path + f.size) && r.truncated);
  // @ts-expect-error root is install or prefix
  void host.steam.gamefiles.find(1, "home", ["*"]);
  void host.steam.gamefiles.readBytes(1, "install", "a").then((r) => r.data.byteLength + r.size);
  void host.system.sensors.read({ gpuClocks: true }).then((s) => s.gpu?.busyPct ?? s.battery?.drawW);
  void host.system.power.conflicts().then((c) => c.filter((x) => x.kind === "blocks" && x.active));
  void host.ui.confirm({ title: "t", body: "b", ok: "OK" }).then((yes) => void (yes satisfies boolean));
  // @ts-expect-error confirm needs ok
  void host.ui.confirm({ title: "t", body: "b" });
  void host.ui.openUrl("https://x.example.com").then((opened) => void (opened satisfies boolean));
  void host.session.env.read("steam").then((env) => env.PATH);
  // @ts-expect-error env source
  void host.session.env.read("system");
  void host.fs.read("a", { offset: 1, length: 2 });
  void host.fs.write("a", "b", { append: true });
  void host.system.tdp.get().then((t) => t.watts + t.min + t.max + (t.effective ?? 0) + (t.capped === "battery" ? 1 : 0));
  // Phase H
  void host.system.hardware.get().then((h) => h.provider?.state === "ok" && h.knobs.map((k) => `${k.knob}:${k.owner}:${k.lease ?? ""}:${k.lastReadBack ?? ""}`));
  void host.system.hardware.release(["boost", "fan"]);
  void host.system.hardware.release();
  // @ts-expect-error tdp is Steam-owned and has no lease
  void host.system.hardware.release(["tdp"]);
  void host.system.boost.get().then((b) => b.modes.includes(b.mode) && b.effective + b.offsetMax);
  void host.system.boost.set({ mode: "follow", offsetW: 2 });
  // @ts-expect-error boost needs a mode
  void host.system.boost.set({ watts: 2 });
  void host.system.epp.set({ p: "power" });
  void host.system.cpuLimits.get().then((c) => c.coreTypeRange.p?.[0] ?? c.maxPerfPctMin);
  void host.system.cpuLimits.set({ coreTypeMaxMhz: { e: 2000 } });
  void host.system.socBalance.set({ balance: 1, offset: 0 });
  // @ts-expect-error socBalance needs both fields
  void host.system.socBalance.set({ balance: 1 });
  void host.system.gpu.range.set({ minMhz: 400, maxMhz: 1600 });
  void host.system.gpu.powerProfile.get().then((p) => p.available.includes(p.profile));
  void host.system.energy.get().then((e) => e.held || e.degraded === undefined);
  void host.system.fan.get().then((f) => f.reverted ?? f.mode);
  void host.system.chargeBehaviour.set("auto");
  void host.system.profiles.set([{ id: "a", when: { power: "battery", batteryBelow: 20 }, set: { energy: "power-saver" } }]);
  // @ts-expect-error power is ac or battery
  void host.system.profiles.set([{ id: "a", when: { power: "usb" }, set: { fan: "auto" } }]);
  void host.system.profiles.get().then((p) => p.active.rule ?? p.active.failed.map((f) => f.knob + f.code));
  void host.fs.system.read("/proc/cmdline", { maxBytes: 128 }).then((t) => t.length);
  void host.fs.system.stat("/run/foo").then((s) => s.dir);
  void host.net.fetch("https://api.example.com", { method: "POST", body: new Uint8Array(1) }).then((r) => r.json<{ a: number }>()).then((j) => j.a);
  void host.storage.get<{ n: number }>("k").then((v) => v?.n);
  // @ts-expect-error storage values are JSON
  void host.storage.set("k", { when: new Date() });

  host.events.on("battery.changed", (p) => {
    const n: number = p.percent;
    const c: boolean = p.charging;
    const a: boolean = p.ac;
    void n;
    void c;
    void a;
  });
  host.events.on("power.ac", (p) => void (p.online satisfies boolean));
  host.events.on("steam.apps.running", (p) => void p.appids.map((x) => x.toFixed(0)));
  host.events.on("hardware.changed", (p) => void (p.knob === "boost" && p.reason === "reverted-temperature"));
  // @ts-expect-error not a hardware.changed reason
  host.events.on("hardware.changed", (p) => void (p.reason === "set"));
  host.events.on("app.started", (p) => {
    // @ts-expect-error appid is a number
    const s: string = p.appid;
    void s;
  });

  const m: Manifest = {
    manifestVersion: 1,
    id: "io.github.a.b",
    name: "n",
    version: "1.0.0",
    description: "d",
    api: "^1.1",
    main: "main.js",
    // @ts-expect-error unknown permission
    permissions: ["root"],
  };
  ok.push(m);
  const m11: Manifest = {
    manifestVersion: 1,
    id: "io.github.a.c",
    name: "n",
    version: "1.0.0",
    description: "d",
    api: "^1.1",
    permissions: ["steam.apps.launchOptions", "fs.home.read", "ui.openUrl", "system.sensors"],
    network: ["api.example.com", { host: "sync.example.com", reason: "Sync", when: "sync" }],
    media: { images: ["@steam-media"] },
    events: ["steam.apps.running"],
    launchOptions: { vars: [{ name: "XESS", values: "^(0|1)$" }], args: [{ value: "-dx12" }] },
    homeRead: [".config/a.conf"],
    contributes: { instructions: [{ id: "i", title: "I", admin: false, steps: [{ text: "Run", command: "ls" }] }] },
  };
  // @ts-expect-error themes are reserved and refused in v1.1
  const m12: Manifest = { ...m11, contributes: { themes: [] } };
  ok.push(m11, m12);

  ok.push(
    definePlugin({
      gamePageSections: {
        s: (ctx) => ui.section({ title: String(ctx.appid satisfies number) + ctx.name + String(ctx.installed) }),
      },
      panels: {
        p: async (ctx) => {
          // Panels may have the game on screen (v1.1 ctx).
          const appid: number | undefined = ctx.appid;
          // @ts-expect-error panels get no game name
          void ctx.name;
          void ctx.inst.toFixed(0);
          void appid;
          await ctx.refresh();
          const modal = await host.ui.modal.open(ctx, (m) => ui.panel({ title: m.modalId ?? "" }));
          void modal.closed.then(() => modal.isOpen);
          return ui.panel();
        },
      },
      menus: {
        open: (ctx) => {
          void (ctx.appid satisfies number);
          void (ctx.isShortcut satisfies boolean);
        },
      },
      onSettingsChanged: ({ key, value, settings }) => void [key.length, value, settings[key]],
      // @ts-expect-error render functions must return a node
      quickAccessTabs: { q: () => 42 },
    }),
  );
  return ok;
}

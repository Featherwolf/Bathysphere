// SPDX-License-Identifier: MIT
// A plugin built with @bathysphere/sdk the way authors build them (JSX, host.*, definePlugin),
// used by tests/sdk.rs to drive every invoke method and the timer, tree and call paths of the
// runtime end to end.
import { Button, definePlugin, host, Panel, Section, Slider, Text, ui } from "@bathysphere/sdk";

let ticks = 0;
let fontSize = 14;
let interval: number | undefined;
const started: number[] = [];
let deactivated = false;

host.events.on("app.started", ({ appid }) => {
  started.push(appid);
  void plugin.refresh("panel", "main");
});

/** Results of the web globals, shown in the Quick Access tab. */
function globalsReport(): string[] {
  const url = new URL("../b/c?x=1&y=two#frag", "https://example.com/a/z");
  url.searchParams.append("q", "a b&c");
  const enc = new TextEncoder().encode("hé");
  const clone = structuredClone({ a: [1, { b: "c" }], d: new Date(0) });
  return [
    `url ${url.href}`,
    `host ${url.host} path ${url.pathname} y=${url.searchParams.get("y")}`,
    `utf8 ${Array.from(enc).join(",")} back ${new TextDecoder().decode(enc)}`,
    `base64 ${btoa("bathys")} ${atob("YmF0aHlz")}`,
    `clone ${JSON.stringify(clone)} ${clone.d instanceof Date}`,
    `intl ${typeof (globalThis as { Intl?: unknown }).Intl}`,
  ];
}

const plugin = definePlugin({
  async activate({ settings }) {
    fontSize = Number(settings.fontSize ?? 14);
    ticks = (await host.storage.get<number>("ticks")) ?? 0;
  },
  deactivate() {
    deactivated = true;
    if (interval !== undefined) clearInterval(interval);
  },
  panels: {
    main: (ctx) => (
      <Panel title="Kitchen">
        <Section title="State">
          <Text key="ticks">Ticks: {ticks}</Text>
          <Text key="font">Font: {fontSize}</Text>
          <Text key="apps">Started: {started.length ? started.join(",") : "none"}</Text>
          <Text key="deactivated">Deactivated: {String(deactivated)}</Text>
        </Section>
        <Button
          key="start"
          onClick={() => {
            if (interval !== undefined) return;
            let fires = 0;
            interval = setInterval(() => {
              ticks++;
              if (++fires >= 3) {
                clearInterval(interval);
                interval = undefined;
              }
              void ctx.refresh();
            }, 100);
          }}
        >
          Start
        </Button>
        <Slider key="size" label="Size" min={10} max={24} step={1} value={fontSize} onChange={(v) => void (fontSize = v)} />
      </Panel>
    ),
  },
  quickAccessTabs: {
    qam: () => ui.panel({ title: "Globals" }, ...globalsReport().map((line, i) => ui.text(line, { key: `g${i}` }))),
  },
  gamePageSections: {
    notes: (ctx) => ui.panel({ title: `App ${ctx.appid}` }, ui.text(`ticks ${ticks}`)),
  },
  commands: {
    save: async () => {
      await host.storage.set("ticks", ticks);
      await host.toasts.show(`Saved ${ticks}`);
    },
    fail: async () => {
      await host.storage.get("forbidden");
    },
  },
  menus: {
    "open-notes": async (ctx) => {
      await host.toasts.show(`Menu ${ctx.appid}`);
    },
  },
  onSettingsChanged({ key, value }) {
    if (key === "fontSize") fontSize = Number(value);
  },
});

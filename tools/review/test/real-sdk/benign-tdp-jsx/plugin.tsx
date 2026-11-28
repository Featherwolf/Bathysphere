// SPDX-License-Identifier: GPL-2.0-or-later
// Benign: a TDP preset switcher using JSX, settings and events.
import { definePlugin, host, Panel, Section, Button, Slider, Text } from "@bathysphere/sdk";

let watts = 10;
let info = "";

export default definePlugin({
  async activate() {
    const t = await host.system.tdp.get();
    watts = t.watts;
    host.events.on("battery.changed", (p: unknown) => { info = JSON.stringify(p); });
  },
  panels: {
    main: (ctx) => (
      <Panel title="TDP presets">
        <Section title="Power">
          <Text text={`Current: ${watts} W ${info}`} />
          <Slider label="TDP" min={3} max={15} step={1} value={watts} onChange={async (v: number) => { watts = v; await host.system.tdp.set(v); await ctx.refresh(); }} />
          <Button label="Battery saver" onClick={async () => { await host.system.tdp.set(5); watts = 5; await ctx.refresh(); }} />
        </Section>
      </Panel>
    ),
  },
});

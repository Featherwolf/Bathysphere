// SPDX-License-Identifier: MIT
// A TDP slider (SPEC §5.3 system.tdp.*, §11). The host checks every value against the device's
// range and never clamps it; a device without TDP control answers ENOTSUP. Set methods need an
// open surface of the plugin, so the slider only works while the panel is open.
import { definePlugin, Field, host, isHostError, Panel, refresh, Section, Slider, Text } from "@bathysphere/sdk";

type Tdp = Awaited<ReturnType<typeof host.system.tdp.get>>;

let tdp: Tdp | null = null;
let problem: string | null = null;
let lastChange = "";

async function loadTdp(): Promise<void> {
  try {
    tdp = await host.system.tdp.get();
    problem = null;
  } catch (e) {
    tdp = null;
    problem = isHostError(e, "ENOTSUP") ? "This device has no TDP control." : `Could not read the TDP: ${String(e)}`;
  }
}

export default definePlugin({
  async activate() {
    await loadTdp();
    // Another plugin, a rule or Steam changed a knob (needs system.info).
    host.events.on("hardware.changed", async ({ knob, reason }) => {
      if (knob !== "tdp") return;
      lastChange = reason;
      await loadTdp();
      await refresh();
    });
  },

  panels: {
    main: async () => {
      const info = await host.system.info();
      return (
        <Panel title={"{{name}}"}>
          <Section title="Power">
            {tdp ? (
              <Slider
                key="tdp"
                label="TDP"
                min={tdp.min}
                max={tdp.max}
                step={1}
                value={tdp.watts}
                valueLabel={`${tdp.watts} W`}
                onChange={async (watts) => {
                  try {
                    await host.system.tdp.set(watts);
                  } catch (e) {
                    problem = `The host refused ${watts} W: ${String(e)}`;
                  }
                  await loadTdp();
                }}
              />
            ) : (
              <Text tone="warn" text={problem ?? "Reading the TDP…"} />
            )}
            {lastChange !== "" && <Text variant="caption" text={`Last change: ${lastChange}`} />}
          </Section>
          <Section title="Device">
            <Field label="Model" value={`${info.vendor} ${info.product}`.trim() || "unknown"} />
            {info.battery && <Field label="Battery" value="{}%" number={info.battery.percent} />}
          </Section>
        </Panel>
      );
    },
  },
});

// SPDX-License-Identifier: BSD-3-Clause
// {{name}}: a TDP slider (SPEC §5.3 system.tdp.*, §11).
//
// Hardware rules a plugin lives with:
// - The TDP knob belongs to Steam: a plugin may change it only while one of its surfaces is open
//   (so only from a user's action here), the last writer wins, and Bathysphere never sets it again
//   by itself. Never write hardware from timers or events.
// - Values outside the device's range are refused (EINVAL), never clamped; a device without TDP
//   control answers ENOTSUP.
// - Bathysphere reads every write back; a different value means someone else changed it (EBUSY).
// - Each set method allows 2 calls per second and one at a time, so a slider sends only its
//   newest value once the previous write is done.
import { definePlugin, Field, host, isHostError, Panel, refresh, Section, Setting, Slider, Text, type TdpInfo } from "@bathysphere/sdk";

const TITLE = "{{name}}";

let tdp: TdpInfo | null = null;
/** Why the knob could not be read, or why the last write did not stick. */
let readProblem: string | null = null;
let writeProblem: string | null = null;
let lastChange: string | null = null;
let showDevice = true;

let writing = false;
let queued: number | null = null;

async function readTdp(): Promise<void> {
  try {
    tdp = await host.system.tdp.get();
    readProblem = null;
  } catch (e) {
    tdp = null;
    readProblem = isHostError(e, "ENOTSUP") ? "This device has no TDP control." : `Could not read the TDP: ${String(e)}`;
  }
}

/** Writes `watts`, one call at a time with the newest value, then reads the knob back. */
async function writeTdp(watts: number): Promise<void> {
  queued = watts;
  if (writing) return;
  writing = true;
  try {
    while (queued !== null) {
      const next = queued;
      queued = null;
      try {
        await host.system.tdp.set(next);
        writeProblem = null;
      } catch (e) {
        writeProblem = isHostError(e, "EBUSY") ? `Something else changed the TDP: ${(e as Error).message}` : `The TDP stayed as it was: ${String(e)}`;
      }
    }
  } finally {
    writing = false;
  }
  await readTdp();
}

export default definePlugin({
  async activate({ settings }) {
    showDevice = settings.showDevice !== false;
    await readTdp();
    // Steam, a rule or another plugin changed a knob (needs system.info). Only read here.
    host.events.on("hardware.changed", async ({ knob, reason }) => {
      if (knob !== "tdp") return;
      lastChange = reason;
      await readTdp();
      await refresh();
    });
  },

  onSettingsChanged({ settings }) {
    showDevice = settings.showDevice !== false;
  },

  panels: {
    main: async () => {
      const info = showDevice ? await host.system.info() : null;
      return (
        <Panel title={TITLE}>
          <Section title="Power">
            {tdp ? (
              <Slider
                key="tdp"
                label="TDP"
                min={tdp.min}
                max={tdp.max}
                step={1}
                // Shown inside the range so the tree stays valid; never used to clamp a write.
                value={Math.min(tdp.max, Math.max(tdp.min, tdp.watts))}
                valueLabel={`${tdp.watts} W`}
                onChange={writeTdp}
              />
            ) : null}
            {(readProblem ?? writeProblem) !== null && <Text key="problem" tone="warn" wrap text={(readProblem ?? writeProblem)!} />}
            {lastChange !== null && <Text key="change" variant="caption" text={`Last change: ${lastChange}`} />}
          </Section>
          {info && (
            <Section title="Device">
              <Field label="Model" value={`${info.vendor} ${info.product}`.trim() || "Unknown"} />
              {info.battery && <Field label="Battery" value="{}%" number={info.battery.percent} />}
            </Section>
          )}
          <Setting key="showDevice" />
        </Panel>
      );
    },
  },
});

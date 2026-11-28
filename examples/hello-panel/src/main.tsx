// SPDX-License-Identifier: BSD-3-Clause
// Hello Panel: one panel, a toggle, a slider and a button, with their values kept in storage.
//
// What it shows:
// - definePlugin with `activate` (load state) and one panel render function;
// - handlers as plain functions, with the SDK re-rendering the panel after each one;
// - host.storage: values survive the sandbox stopping (Bathysphere stops an idle plugin after
//   60 s) and are checked when read back, because storage outlives any one version of the code;
// - a slider's onChange is not a user activation and arrives once per step, so it only stores;
// - the `number` prop, which the host formats in the user's locale.
import { Button, definePlugin, Field, host, Panel, Row, Section, Slider, Text, Toggle } from "@bathysphere/sdk";

interface Prefs {
  formal: boolean;
  /** Exclamation marks after the greeting, 0–5. */
  excitement: number;
}

const DEFAULTS: Prefs = { formal: false, excitement: 1 };
const MAX_EXCITEMENT = 5;

let prefs: Prefs = { ...DEFAULTS };
let opened = 0;

/** Stored data may come from an older version or be damaged: keep only what is valid. */
function parsePrefs(v: unknown): Prefs {
  if (v === null || typeof v !== "object" || Array.isArray(v)) return { ...DEFAULTS };
  const o = v as Record<string, unknown>;
  const formal = typeof o.formal === "boolean" ? o.formal : DEFAULTS.formal;
  const e = o.excitement;
  const excitement = typeof e === "number" && Number.isInteger(e) && e >= 0 && e <= MAX_EXCITEMENT ? e : DEFAULTS.excitement;
  return { formal, excitement };
}

async function save(next: Prefs): Promise<void> {
  prefs = next;
  await host.storage.set("prefs", { formal: prefs.formal, excitement: prefs.excitement });
}

function greeting(): string {
  return `${prefs.formal ? "Good day" : "Hi there"}${"!".repeat(prefs.excitement)}`;
}

export default definePlugin({
  async activate() {
    prefs = parsePrefs(await host.storage.get("prefs"));
    const n = await host.storage.get("opened");
    opened = (typeof n === "number" && Number.isSafeInteger(n) && n >= 0 ? n : 0) + 1;
    await host.storage.set("opened", opened);
  },

  panels: {
    main: () => (
      <Panel title="Hello Panel">
        <Section title="Greeting">
          <Text key="greeting" variant="heading" text={greeting()} />
          <Toggle
            key="formal"
            label="Formal greeting"
            description="Say “Good day” instead of “Hi there”."
            value={prefs.formal}
            onChange={(formal) => save({ ...prefs, formal })}
          />
          <Slider
            key="excitement"
            label="Excitement"
            min={0}
            max={MAX_EXCITEMENT}
            step={1}
            value={prefs.excitement}
            valueLabel={prefs.excitement === 0 ? "calm" : "!".repeat(prefs.excitement)}
            notches={[
              { value: 0, label: "calm" },
              { value: MAX_EXCITEMENT, label: "very" },
            ]}
            onChange={(excitement) => save({ ...prefs, excitement })}
          />
        </Section>
        <Section title="Stored">
          <Field key="opened" label="Sandbox starts" value="{}" number={opened} />
          <Row gap={2}>
            <Button
              key="reset"
              label="Reset"
              icon="refresh"
              disabled={prefs.formal === DEFAULTS.formal && prefs.excitement === DEFAULTS.excitement}
              onClick={async () => {
                prefs = { ...DEFAULTS };
                await host.storage.delete("prefs");
              }}
            />
          </Row>
        </Section>
      </Panel>
    ),
  },
});

// SPDX-License-Identifier: BSD-3-Clause
// {{name}}: a panel with a press counter kept in storage, three settings the host draws (a text,
// a slider and a toggle), a toast and a command. Change the tree below and save: `npm run dev`
// rebuilds and reloads the preview.
import { Badge, Button, definePlugin, host, Panel, Row, Section, Setting, Text, type Settings } from "@bathysphere/sdk";

/** The panel's title: the plugin's name (bathys-plugin create filled it in). */
const TITLE = "{{name}}";

// Module variables live as long as the sandbox runs. Bathysphere stops an idle plugin after 60 s
// and starts it again when a surface opens, so anything that must survive goes to host.storage
// (permission "storage").
let presses = 0;

// Settings are declared in manifest.json `settings`. Bathysphere stores them and draws their
// controls (on the plugin's page in Bathysphere Home, and wherever a <Setting> node is). The
// plugin reads them in `activate` and `onSettingsChanged`; it cannot change them itself.
let greeting = "Hello";
let step = 1;
let celebrate = true;

function readSettings(s: Settings): void {
  greeting = typeof s.greeting === "string" && s.greeting.trim() !== "" ? s.greeting.trim() : "Hello";
  step = typeof s.step === "number" ? s.step : 1;
  celebrate = s.celebrate !== false;
}

async function setPresses(n: number): Promise<void> {
  presses = n;
  await host.storage.set("presses", n);
}

async function reset(): Promise<void> {
  await setPresses(0);
  await host.toasts.show("Press count reset"); // permission "notifications"
}

export default definePlugin({
  // Runs once when the sandbox starts, before the first render (it has 5 s).
  async activate({ settings }) {
    readSettings(settings);
    // Stored data can be anything an older version wrote: check it before trusting it.
    const stored = await host.storage.get("presses");
    presses = typeof stored === "number" && Number.isSafeInteger(stored) && stored >= 0 ? stored : 0;
  },

  // A setting changed, in Home or through a <Setting> node. Open panels re-render afterwards.
  onSettingsChanged({ settings }) {
    readSettings(settings);
  },

  panels: {
    // One render function per `contributes.panels` id. It returns a tree (SPEC §6); handlers are
    // plain functions, and after one runs the SDK renders the panel again by itself.
    main: () => (
      <Panel title={TITLE}>
        <Section title={`${greeting}!`} subtitle={`Each press adds ${step}.`}>
          <Row gap={2} align="center">
            {/* The host formats `number` in the user's locale and puts it where {} is. */}
            <Text key="count" variant="heading" text={presses === 1 ? "Pressed {} time" : "Pressed {} times"} number={presses} />
            {celebrate && presses >= 10 && (
              <Badge key="milestone" tone="good" icon="star">{`${Math.floor(presses / 10) * 10}+`}</Badge>
            )}
          </Row>
          <Row gap={2}>
            <Button key="press" label="Press" variant="primary" icon="add" onClick={() => setPresses(presses + step)} />
            <Button key="reset" label="Reset" icon="refresh" disabled={presses === 0} onClick={reset} />
          </Row>
        </Section>
        <Section title="Settings">
          <Setting key="greeting" />
          <Setting key="step" />
          <Setting key="celebrate" />
        </Section>
      </Panel>
    ),
  },

  // `contributes.commands`: Home lists them on the plugin's page. They run without an open panel.
  commands: {
    reset,
  },
});

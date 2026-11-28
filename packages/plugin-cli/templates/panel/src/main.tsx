// SPDX-License-Identifier: MIT
// A panel with a counter that survives restarts (storage), a toast, a host-drawn setting and a
// command. Every handler re-renders the panel by itself (the SDK's autoRefresh).
import { Badge, Button, definePlugin, host, Panel, Row, Section, Setting, Text } from "@bathysphere/sdk";

let count = 0;
let step = 1;

async function save(): Promise<void> {
  await host.storage.set("count", count);
}

export default definePlugin({
  async activate({ settings }) {
    count = (await host.storage.get<number>("count")) ?? 0;
    step = typeof settings.step === "number" ? settings.step : 1;
  },

  onSettingsChanged({ settings }) {
    if (typeof settings.step === "number") step = settings.step;
  },

  panels: {
    main: () => (
      <Panel title={"{{name}}"}>
        <Section title="Counter">
          <Row gap={2} align="center">
            <Text variant="heading" text={`Count: ${count}`} />
            {count >= 10 && <Badge tone="good">10+</Badge>}
          </Row>
          <Row gap={2}>
            <Button
              key="add"
              label="Add"
              variant="primary"
              icon="add"
              onClick={async () => {
                count += step;
                await save();
              }}
            />
            <Button
              key="reset"
              label="Reset"
              icon="refresh"
              disabled={count === 0}
              onClick={async () => {
                count = 0;
                await save();
                await host.toasts.show("Counter reset");
              }}
            />
          </Row>
        </Section>
        <Setting key="step" />
      </Panel>
    ),
  },

  commands: {
    reset: async () => {
      count = 0;
      await save();
      await host.toasts.show("Counter reset");
    },
  },
});

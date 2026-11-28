// SPDX-License-Identifier: MIT
// A small plugin used by sandbox.test.ts: bundled with esbuild into one script, then evaluated in
// a vm context that has only the globals the Bathysphere runtime provides (SPEC §5.2).
import { definePlugin, host, Button, Callout, Card, Code, Panel, Section, Text, Toggle, ui } from "@bathysphere/sdk";

let count = 0;
let enabled = false;
let lastApp = 0;

host.events.on("app.started", ({ appid }) => {
  lastApp = appid;
  void host.toasts.show(`Started ${appid}`);
});

definePlugin({
  async activate() {
    count = (await host.storage.get<number>("count")) ?? 0;
  },
  panels: {
    main: () => (
      <Panel title="Counter">
        <Section title="Now">
          <Text>Count: {count}</Text>
          <Button
            onClick={async () => {
              count++;
              await host.storage.set("count", count);
            }}
          >
            Add one
          </Button>
          <Toggle label="Enabled" value={enabled} onChange={(v) => void (enabled = v)} />
        </Section>
        <Callout tone="good" title="v1.1">
          Nodes from SPEC v1.1
        </Callout>
        <Code>{"echo $((1 + 1))\n\tdone"}</Code>
        <Card details={{ title: "Card", body: "Details" }}>
          <Text text="Updated {}" date={1700000000} />
        </Card>
      </Panel>
    ),
  },
  gamePageSections: {
    notes: (ctx) => ui.panel({ title: `App ${ctx.appid}` }, ui.text(lastApp ? `last started ${lastApp}` : "nothing started")),
  },
  commands: {
    reset: async () => {
      count = 0;
      await host.storage.delete("count");
    },
  },
});

// SPDX-License-Identifier: MIT
// A plugin for the strict-mode and click tests: a counter whose click handler awaits a broker call
// before the SDK re-renders, and a battery listener whose permission (system.info) the test
// manifest leaves out.
import { definePlugin, host, Button, Panel, Text } from "@bathysphere/sdk";

let count = 0;

export default definePlugin({
  activate() {
    host.events.on("battery.changed", () => {
      count = -1;
    });
  },
  panels: {
    main: () => (
      <Panel title="Strict">
        <Text key="count">{`count ${count}`}</Text>
        <Button
          label="Add"
          onClick={async () => {
            await host.storage.set("n", count + 1);
            await new Promise((r) => setTimeout(r, 30));
            count = (await host.storage.get<number>("n")) ?? 0;
          }}
        />
      </Panel>
    ),
  },
});

// SPDX-License-Identifier: GPL-2.0-or-later
// The L2 end-to-end test plugin of bathys-hostd (tests/e2e_shim.rs): its panel shows what
// `steam.apps.current` answers (served from the shim's game-session notifications while L2 is
// healthy) and the last `app.started` event (a manifest event, so hostd starts the sandbox for it).
import { Button, definePlugin, host, isHostError, Panel, refresh, Text } from "@bathysphere/sdk";

let current = "unknown";
let started = "none";

host.events.on("app.started", (e) => {
  started = String(e.appid);
  void refresh();
});

export default definePlugin({
  panels: {
    main: () => (
      <Panel title="Running game">
        <Text key="current" text={`current ${current}`} />
        <Text key="started" text={`started ${started}`} />
        <Button
          key="ask"
          label="Ask Steam"
          onClick={async () => {
            try {
              const app = await host.steam.apps.current();
              current = app === null ? "none" : `${app.appid} ${app.name}`;
            } catch (e) {
              current = `error ${isHostError(e) ? e.code : String(e)}`;
            }
          }}
        />
      </Panel>
    ),
  },
});

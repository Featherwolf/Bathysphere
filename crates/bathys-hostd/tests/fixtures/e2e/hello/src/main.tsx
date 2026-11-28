// SPDX-License-Identifier: GPL-2.0-or-later
// The end-to-end test plugin of bathys-hostd (tests/e2e_plugin.rs), written against the SDK the
// way a plugin author writes one and bundled with esbuild: a counter kept in storage (it
// survives sandbox restarts, disable/enable and crashes), a declared-host fetch, a toast, and a
// runaway loop the sandbox traps after 2 s (a crash, restarted with backoff).
import { Button, definePlugin, host, isHostError, Panel, Section, Text } from "@bathysphere/sdk";

let clicks = 0;
let starts = 0;
let fetched = "not yet";

function count(v: unknown): number {
  return typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : 0;
}

export default definePlugin({
  async activate() {
    clicks = count(await host.storage.get("clicks"));
    starts = count(await host.storage.get("starts")) + 1;
    await host.storage.set("starts", starts);
  },

  panels: {
    main: () => (
      <Panel title="E2E Hello">
        <Section title="Counter">
          <Text key="clicks" text={`clicks ${clicks}`} />
          <Text key="starts" text={`starts ${starts}`} />
          <Text key="fetched" text={`fetched ${fetched}`} />
          <Button
            key="click"
            label="Click"
            onClick={async () => {
              clicks += 1;
              await host.storage.set("clicks", clicks);
            }}
          />
          <Button
            key="fetch"
            label="Fetch"
            onClick={async () => {
              try {
                const r = await host.net.fetch("https://api.example.com/greeting?from=e2e", {
                  headers: { "X-E2E": "1" },
                });
                fetched = `${r.status} ${await r.text()}`;
              } catch (e) {
                fetched = `error ${isHostError(e) ? e.code : String(e)}`;
              }
            }}
          />
          <Button
            key="toast"
            label="Toast"
            onClick={() => host.toasts.show({ title: "Hello from the sandbox", body: `clicks ${clicks}` })}
          />
          <Button
            key="spin"
            label="Spin"
            onClick={() => {
              // A runaway loop: runtime.wasm never blocks on stdin again, so the sandbox's epoch
              // watchdog traps it after 2 s and hostd counts a crash.
              for (;;) {
                clicks += 0;
              }
            }}
          />
        </Section>
      </Panel>
    ),
  },
});

// SPDX-License-Identifier: MIT
// A small SDK plugin for the host API tests: notes in storage, a text field, a toggle, a TDP
// slider, a confirm, a modal, a launch button, an event listener, an interval and a setting.
import { definePlugin, host, refresh, Button, List, ListItem, Panel, Setting, Slider, Text, TextField, Toggle } from "@bathysphere/sdk";

let notes: string[] = [];
let draft = "";
let fan = false;
let tdp = 10;
let ticks = 0;
let lastEvent = "none";
let confirmed: boolean | null = null;
let showCount = true;

export default definePlugin({
  async activate({ settings }) {
    showCount = settings.showCount !== false;
    notes = (await host.storage.get<string[]>("notes")) ?? [];
    host.events.on("app.started", ({ appid }) => {
      lastEvent = `started ${appid}`;
      void refresh();
    });
  },
  onSettingsChanged({ settings }) {
    showCount = settings.showCount !== false;
  },
  panels: {
    main: (ctx) => (
      <Panel title="Notes">
        <Text key="ctx">{`app ${String(ctx.appid ?? "none")}`}</Text>
        {showCount && <Text key="count">{`${notes.length} notes`}</Text>}
        <List>
          {notes.map((n, i) => (
            <ListItem key={`n${i}`} label={n} onClick={() => void notes.splice(i, 1)} />
          ))}
        </List>
        <TextField
          label="New note"
          value={draft}
          onChange={(v) => void (draft = v)}
          onSubmit={async (v) => {
            notes.push(v);
            draft = "";
            await host.storage.set("notes", notes);
          }}
        />
        <Toggle label="Fan" value={fan} onChange={(v) => void (fan = v)} />
        <Slider
          label="TDP"
          min={3}
          max={15}
          step={1}
          value={tdp}
          onChange={async (v) => {
            tdp = v;
            await host.system.tdp.set(v);
          }}
        />
        <Button
          onClick={async () => {
            confirmed = await host.ui.confirm({ title: "Clear?", body: "Remove every note.", ok: "Clear", destructive: true });
            if (confirmed) notes = [];
          }}
        >
          Clear
        </Button>
        <Button
          onClick={() =>
            void host.ui.modal.open(ctx, (m) => (
              <Panel title="Pick">
                <Button onClick={() => void m.close()}>Done</Button>
              </Panel>
            ))
          }
        >
          Pick
        </Button>
        <Button onClick={() => host.steam.apps.launch(570)}>Play</Button>
        <Text key="ticks">{`ticks ${ticks}`}</Text>
        <Text key="event">{lastEvent}</Text>
        <Text key="confirmed">{`confirmed ${String(confirmed)}`}</Text>
        <Setting key="showCount" />
      </Panel>
    ),
  },
  commands: {
    tick: () => {
      const id = setInterval(() => {
        ticks++;
        void refresh();
        if (ticks >= 3) clearInterval(id);
      }, 1000);
    },
  },
});

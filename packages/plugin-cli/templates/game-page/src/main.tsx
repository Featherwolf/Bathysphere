// SPDX-License-Identifier: MIT
// A section on each game's page (SPEC §3.2 gamePageSections: an L3 point inside Steam, also shown
// on the plugin's page in Bathysphere Home) and a panel that lists the installed games.
import { definePlugin, Field, host, List, ListItem, Panel, Section, Text } from "@bathysphere/sdk";

const GB = 1024 * 1024 * 1024;

export default definePlugin({
  gamePageSections: {
    // One instance per game: ctx is {appid, name, isShortcut, installed}.
    info: async ({ appid, name, installed, isShortcut }) => {
      const d = await host.steam.apps.details(appid);
      return (
        <Panel title={name}>
          <Section title={"{{name}}"}>
            <Field label="App ID" value={String(appid)} />
            <Field label="Installed" value={installed ? "Yes" : "No"} />
            {isShortcut && <Text tone="warn" text="A non-Steam shortcut" />}
            {d.installDir !== undefined && <Field label="Folder" value={d.installDir} />}
            {d.sizeOnDisk !== undefined && <Field label="Size on disk" value="{} GiB" number={d.sizeOnDisk / GB} />}
            {d.lastUpdated !== undefined && <Field label="Last updated" date={d.lastUpdated} />}
            {d.compatTool && <Field label="Compatibility tool" value={d.compatTool.name} />}
          </Section>
        </Panel>
      );
    },
  },

  panels: {
    main: async () => {
      const apps = await host.steam.apps.list({ installedOnly: true });
      return (
        <Panel title={"{{name}}"}>
          <Section title="Installed games">
            {apps.length === 0 ? (
              <Text tone="neutral" text="No installed games" />
            ) : (
              <List>
                {apps.map((a) => (
                  <ListItem key={String(a.appid)} label={a.name} trailing={a.sizeOnDisk !== undefined ? `${(a.sizeOnDisk / GB).toFixed(1)} GiB` : ""} />
                ))}
              </List>
            )}
          </Section>
        </Panel>
      );
    },
  },
});

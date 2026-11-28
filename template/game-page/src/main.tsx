// SPDX-License-Identifier: BSD-3-Clause
// {{name}}: a section on every game's page and a panel listing the installed games.
//
// A game-page section is an L3 point: Bathysphere draws it inside Steam while Steam's internals
// match a known build, and pauses it after a Steam update until they do again. The same tree
// always appears on the plugin's page in Bathysphere Home too, so the plugin's store label is
// "May pause after Steam updates", but nothing is lost while it is paused.
import { definePlugin, Field, host, isHostError, List, ListItem, Panel, Section, Setting, Text, type AppDetails, type Settings } from "@bathysphere/sdk";

const TITLE = "{{name}}";
const GIB = 1024 * 1024 * 1024;

let showFolder = true;

function readSettings(s: Settings): void {
  showFolder = s.showFolder !== false;
}

/** steam.apps.details, or null when Steam does not know the app on this device (ENOENT). */
async function details(appid: number): Promise<AppDetails | null> {
  try {
    return await host.steam.apps.details(appid);
  } catch (e) {
    if (isHostError(e, "ENOENT")) return null;
    throw e;
  }
}

export default definePlugin({
  activate({ settings }) {
    readSettings(settings);
  },

  onSettingsChanged({ settings }) {
    readSettings(settings);
  },

  gamePageSections: {
    // One instance per game: ctx is {appid, name, isShortcut, installed}.
    info: async ({ appid, name, installed, isShortcut }) => {
      const d = await details(appid);
      return (
        <Panel title={name}>
          <Section title={TITLE}>
            <Field label="App ID" value={String(appid)} />
            <Field label="Installed" value={installed ? "Yes" : "No"} />
            {isShortcut && <Text tone="neutral" icon="info" text="A non-Steam shortcut" />}
            {d === null && <Text tone="warn" text="Steam does not list this app on this device." />}
            {showFolder && d?.installDir !== undefined && <Field label="Folder" value={d.installDir} />}
            {d?.sizeOnDisk !== undefined && <Field label="Size on disk" value="{} GiB" number={d.sizeOnDisk / GIB} />}
            {d?.lastUpdated !== undefined && <Field label="Last updated" date={d.lastUpdated} />}
            {d?.compatTool !== undefined && <Field label="Compatibility tool" value={d.compatTool.name} />}
          </Section>
        </Panel>
      );
    },
  },

  panels: {
    main: async () => {
      const apps = await host.steam.apps.list({ installedOnly: true });
      return (
        <Panel title={TITLE}>
          <Section title="Installed games" subtitle="Open a game's page in Steam to see its section.">
            {apps.length === 0 ? (
              <Text key="none" text="No installed games." />
            ) : (
              <List>
                {apps.map((a) => (
                  <ListItem key={String(a.appid)} label={a.name} description={a.sizeOnDisk !== undefined ? "{} GiB" : undefined} number={a.sizeOnDisk !== undefined ? a.sizeOnDisk / GIB : undefined} />
                ))}
              </List>
            )}
          </Section>
          <Setting key="showFolder" />
        </Panel>
      );
    },
  },
});

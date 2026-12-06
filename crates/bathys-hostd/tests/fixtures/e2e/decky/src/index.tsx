// SPDX-License-Identifier: GPL-2.0-or-later
// The frontend of bathys-hostd's end-to-end test fork (tests/e2e_decky.rs), written against @decky/api and
// @decky/ui as a Decky plugin is and built with `bathys-plugin build --decky`: it calls its backend on mount,
// shows the events the backend emits, a large reply's length and what the backend fetched, and opens its route; its
// game-page section draws from the section's ctx.
// Through SteamClient it follows games starting and stopping, and a press sets the resolution of the game that
// started last (Portal 2 until one starts) to Default, Steam's own setting: on a device (the release's test plugin,
// docs/device-test.md) it changes nothing but a resolution chosen for that game. Later writes 5 s after its press.
import { addEventListener, callable, definePlugin, removeEventListener, routerHook } from "@decky/api";
import { ButtonItem, Navigation, PanelSection, PanelSectionRow, useParams } from "@decky/ui";
import { useEffect, useState, useSyncExternalStore } from "react";

declare const SteamClient: any;

const hello = callable<[string], string>("hello");
const tick = callable<[], null>("tick");
const big = callable<[number], string>("big");
const fetchUrl = callable<[string], string>("fetch");

let steam = { app: "none", resolution: "none" };
let last = 620;
const watchers = new Set<() => void>();
const note = (s: Partial<typeof steam>) => {
  steam = { ...steam, ...s };
  Object.entries(s).forEach(([k, v]) => console.log(`${k}: ${v}`));
  watchers.forEach((w) => w());
};
const setResolution = (appid: number, value: string) =>
  SteamClient.Apps.SetAppResolutionOverride(appid, value).then(
    () => note({ resolution: value }),
    (e: { code?: string }) => note({ resolution: `refused: ${e.code}` }),
  );

function Content() {
  const [greeting, setGreeting] = useState("waiting");
  const [events, setEvents] = useState<string[]>([]);
  const [size, setSize] = useState("none");
  const [fetched, setFetched] = useState("none");
  const { app, resolution } = useSyncExternalStore((w: () => void) => (watchers.add(w), () => watchers.delete(w)), () => steam);
  useEffect(() => {
    const listener = addEventListener<[number, string]>("ticked", (n, word) => setEvents((e) => [...e, `${n} ${word}`]));
    hello("the frontend").then(setGreeting, (e) => setGreeting(`failed: ${e}`));
    return () => removeEventListener("ticked", listener);
  }, []);
  return (
    <PanelSection title="Device Test Plugin">
      <PanelSectionRow><div>{`greeting: ${greeting}`}</div></PanelSectionRow>
      <PanelSectionRow><div>{`events: ${events.join(", ")}`}</div></PanelSectionRow>
      <PanelSectionRow><div>{`size: ${size}`}</div></PanelSectionRow>
      <PanelSectionRow><div>{`fetched: ${fetched}`}</div></PanelSectionRow>
      <PanelSectionRow><div>{`app: ${app}`}</div></PanelSectionRow>
      <PanelSectionRow><div>{`resolution: ${resolution}`}</div></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => tick()}>Tick</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => big(9 << 20).then((s) => setSize(`${s.length}`))}>Big</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => fetchUrl("https://api.example.com/hello").then(setFetched)}>Fetch</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => fetchUrl("https://denied.example.com/").then(setFetched)}>Denied</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => setResolution(last, "Default")}>Default</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => setResolution(570, "1280x800; rm")}>Bad</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => setTimeout(() => setResolution(last, "Default"), 5000)}>Later</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => Navigation.Navigate("/e2e-decky/board/570")}>Board</ButtonItem></PanelSectionRow>
    </PanelSection>
  );
}

function Board() {
  const { appid } = useParams<{ appid: string }>();
  return (
    <PanelSection title="Board">
      <PanelSectionRow><div>{`board: ${appid}`}</div></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => Navigation.NavigateBack()}>Back</ButtonItem></PanelSectionRow>
    </PanelSection>
  );
}

/** The game-page section (`gamePageSections`): what a fork's game-page patch would have added, from the section's ctx. */
function Store({ appid, installed }: { appid: number; installed: boolean }) {
  return (
    <PanelSection title="Store">
      <PanelSectionRow><div>{`store: ${appid} ${installed ? "installed" : "not installed"}`}</div></PanelSectionRow>
    </PanelSection>
  );
}

export default definePlugin(() => {
  routerHook.addRoute("/e2e-decky/board/:appid", Board);
  const games = SteamClient.GameSessions.RegisterForAppLifetimeNotifications((n: { unAppID: number; bRunning: boolean }) => {
    last = n.unAppID;
    note({ app: `${n.unAppID} ${n.bRunning ? "running" : "ended"}` });
  });
  return { name: "Device Test Plugin", title: <div>Device Test Plugin</div>, content: <Content />, gamePageSections: { store: Store }, icon: <span />, onDismount: () => games.unregister() };
});

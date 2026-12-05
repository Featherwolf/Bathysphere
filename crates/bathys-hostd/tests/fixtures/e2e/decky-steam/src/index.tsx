// SPDX-License-Identifier: GPL-2.0-or-later
// The frontend of bathys-hostd's end-to-end Steam test fork (tests/e2e_decky_steam.rs), written against @decky/api
// and @decky/ui as a Decky plugin is and built with `bathys-plugin build --decky`: while its tab is open it is
// registered for Steam's app lifetime notifications and shows the last one; a press sets a game's resolution.
import { definePlugin } from "@decky/api";
import { ButtonItem, PanelSection, PanelSectionRow } from "@decky/ui";
import { useEffect, useState } from "react";

declare const SteamClient: any;

function Content() {
  const [app, setApp] = useState("none");
  const [resolution, setResolution] = useState("default");
  useEffect(() => {
    const reg = SteamClient.GameSessions.RegisterForAppLifetimeNotifications((n: { unAppID: number; bRunning: boolean }) =>
      setApp(`${n.unAppID} ${n.bRunning ? "running" : "ended"}`),
    );
    return () => reg.unregister();
  }, []);
  const set = (value: string) =>
    SteamClient.Apps.SetAppResolutionOverride(570, value).then(
      () => setResolution(value),
      (e: { code?: string }) => setResolution(`refused: ${e.code}`),
    );
  return (
    <PanelSection title="E2E Decky Steam">
      <PanelSectionRow><div>{`app: ${app}`}</div></PanelSectionRow>
      <PanelSectionRow><div>{`resolution: ${resolution}`}</div></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => set("1280x800")}>Deck</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => set("1280x800; rm")}>Bad</ButtonItem></PanelSectionRow>
    </PanelSection>
  );
}

export default definePlugin(() => ({ name: "E2E Decky Steam", title: <div>E2E Decky Steam</div>, content: <Content />, icon: <span /> }));

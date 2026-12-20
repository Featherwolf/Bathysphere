// SPDX-License-Identifier: GPL-2.0-or-later
// bathys-port-check's test fork, written as a Decky plugin is: one of each thing the check reports.
import { definePlugin, routerHook } from "@decky/api";
import { findModuleChild, Focusable, gamepadDialogClasses, PanelSection, ReorderableList, staticClasses, Tabs } from "@decky/ui";
import "./look.css";

declare const SteamClient: any;

function Content() {
  return (
    <PanelSection title="Port check">
      <style>{".pc { will-change: transform; color: red }"}</style>
      <div className={`pc ${staticClasses.Title}`} onClick={() => findModuleChild(() => undefined)}>Hello</div>
      {[1, 2, 3, 4, 5].map((i) => <div key={i} style={{ backdropFilter: "blur(2px)", height: "4px" }} />)}
      <Tabs />
      <ReorderableList />
      <Focusable focusClassName={gamepadDialogClasses.Field} onActivate={() => window.getComputedStyle(document.body)} />
      <script>{"bad"}</script>
      <button onClick={() => SteamClient.System.ShutdownPC()}>Off</button>
    </PanelSection>
  );
}

export default definePlugin(() => {
  routerHook.addRoute("/port-check/:appid", () => <div>{new Intl.NumberFormat().format(1)}{new Intl.RelativeTimeFormat().format(1, "day")}</div>);
  return { name: "Port Check Fork", content: <Content />, icon: <span /> };
});

// SPDX-License-Identifier: GPL-2.0-or-later
// The frontend of bathys-hostd's end-to-end test fork (tests/e2e_decky.rs), written against @decky/api and
// @decky/ui as a Decky plugin is and built with `bathys-plugin build --decky`: it calls its backend on mount,
// shows the events the backend emits, a large reply's length and what the backend fetched, and opens its route.
import { addEventListener, callable, definePlugin, removeEventListener, routerHook } from "@decky/api";
import { ButtonItem, Navigation, PanelSection, PanelSectionRow, useParams } from "@decky/ui";
import { useEffect, useState } from "react";

const hello = callable<[string], string>("hello");
const tick = callable<[], null>("tick");
const big = callable<[number], string>("big");
const fetchUrl = callable<[string], string>("fetch");

function Content() {
  const [greeting, setGreeting] = useState("waiting");
  const [events, setEvents] = useState<string[]>([]);
  const [size, setSize] = useState("none");
  const [fetched, setFetched] = useState("none");
  useEffect(() => {
    const listener = addEventListener<[number, string]>("ticked", (n, word) => setEvents((e) => [...e, `${n} ${word}`]));
    hello("the frontend").then(setGreeting, (e) => setGreeting(`failed: ${e}`));
    return () => removeEventListener("ticked", listener);
  }, []);
  return (
    <PanelSection title="E2E Decky">
      <PanelSectionRow><div>{`greeting: ${greeting}`}</div></PanelSectionRow>
      <PanelSectionRow><div>{`events: ${events.join(", ")}`}</div></PanelSectionRow>
      <PanelSectionRow><div>{`size: ${size}`}</div></PanelSectionRow>
      <PanelSectionRow><div>{`fetched: ${fetched}`}</div></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => tick()}>Tick</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => big(9 << 20).then((s) => setSize(`${s.length}`))}>Big</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => fetchUrl("https://api.example.com/hello").then(setFetched)}>Fetch</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => fetchUrl("https://denied.example.com/").then(setFetched)}>Denied</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => Navigation.Navigate("/e2e-decky/board/570")}>Board</ButtonItem></PanelSectionRow>
    </PanelSection>
  );
}

function Board() {
  const { appid } = useParams<{ appid: string }>();
  return (
    <PanelSection title="Board">
      <PanelSectionRow><div>{`board: ${appid}`}</div></PanelSectionRow>
    </PanelSection>
  );
}

export default definePlugin(() => {
  routerHook.addRoute("/e2e-decky/board/:appid", Board);
  return { name: "E2E Decky", title: <div>E2E Decky</div>, content: <Content />, icon: <span /> };
});

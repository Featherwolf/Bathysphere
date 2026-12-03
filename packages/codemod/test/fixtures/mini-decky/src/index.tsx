// SPDX-License-Identifier: MIT
// The mini Decky plugin: every construct the codemod knows, in one place.
import {
  ButtonItem,
  ConfirmModal,
  DialogCheckbox,
  DropdownItem,
  findModuleChild,
  Navigation,
  PanelSection,
  PanelSectionRow,
  Router,
  showModal,
  SliderField,
  staticClasses,
  TextField,
  ToggleField,
  afterPatch,
} from "@decky/ui";
import { definePlugin, routerHook, toaster, fetchNoCors } from "@decky/api";
import { useEffect, useState, FC } from "react";
import { FaShip } from "react-icons/fa";
import pad from "left-pad-not-installed";
import logo from "../assets/icon.png";
import { getSetting, NEWS_API, restart, scale, setTdp } from "./api";
import { Counter, Extras, Theme, Themed } from "./components/Extras";

const host = "a local variable named host";

const Content: FC = () => {
  const [product, setProduct] = useState<number | null>(null);
  const [enabled, setEnabled] = useState(false);
  const [level, setLevel] = useState(5);
  const [mode, setMode] = useState<number>(2);
  const [name, setName] = useState("deck");
  const [ticks, setTicks] = useState(0);
  useEffect(() => {
    setTicks((t) => t + 1);
  }, []);
  return (
    <>
      <PanelSection title="Main" spinner={product === null}>
        <PanelSectionRow>
          <ButtonItem layout="below" onClick={async () => setProduct(await scale(1, 2).catch(() => -1))}>
            {product === null ? "Scale" : `Product ${product}`}
          </ButtonItem>
        </PanelSectionRow>
        <PanelSectionRow>
          <ToggleField label="Enabled" description="Turns it on" checked={enabled} onChange={(v) => setEnabled(v)} />
        </PanelSectionRow>
        <PanelSectionRow>
          <SliderField label="Level" value={level} min={0} max={10} step={1} showValue valueSuffix=" W" notchCount={3} notchLabels={[{ notchIndex: 0, label: "Low" }, { notchIndex: 2, label: "High" }]} onChange={(v) => setLevel(v)} />
        </PanelSectionRow>
        <PanelSectionRow>
          <DropdownItem label="Mode" rgOptions={[{ data: 1, label: "One" }, { data: 2, label: "Two" }]} selectedOption={mode} onChange={(o) => setMode(o.data)} />
        </PanelSectionRow>
        <PanelSectionRow>
          <TextField label="Name" value={name} onChange={(e) => setName(e.target.value)} />
        </PanelSectionRow>
        <PanelSectionRow>
          <DialogCheckbox label="Remember" onChange={() => undefined} />
        </PanelSectionRow>
        <div className={staticClasses.Title} style={{ display: "flex" }}>
          <span>Ticks</span> <strong>{ticks}</strong>
        </div>
        <img src={logo} alt="logo" />
      </PanelSection>
      <PanelSection title="Actions">
        <ButtonItem
          onClick={() =>
            showModal(
              <ConfirmModal strTitle="Really?" strOKButtonText="Yes" onOK={() => toaster.toast({ title: "Confirmed", body: <b>done</b> })}>
                This cannot be undone.
              </ConfirmModal>,
            )
          }
        >
          Ask
        </ButtonItem>
        <ButtonItem onClick={() => Navigation.NavigateToExternalWeb("https://example.com/help")}>Help</ButtonItem>
        <ButtonItem onClick={() => { Navigation.Navigate("/mini-page"); Navigation.CloseSideMenus(); }}>Open page</ButtonItem>
        <ButtonItem onClick={() => setTdp(15)}>TDP</ButtonItem>
        <ButtonItem onClick={() => restart()}>Restart</ButtonItem>
        <ButtonItem onClick={async () => { await fetchNoCors(`${NEWS_API}/news`); await fetch("https://cdn.example.net/x.json"); }}>Fetch</ButtonItem>
        <ButtonItem onClick={() => { localStorage.setItem("seen", "1"); void navigator.clipboard.writeText(pad("x", 3)); }}>Store</ButtonItem>
      </PanelSection>
      <Theme.Provider value="fancy">
        <Themed />
      </Theme.Provider>
      <Counter />
      <Extras />
      <ButtonItem onClick={() => getSetting("k", 1)}>{String(Router.MainRunningApp?.display_name ?? "no game")}</ButtonItem>
    </>
  );
};

const Page: FC = () => <PanelSection title="Page">A full page</PanelSection>;

export default definePlugin(() => {
  routerHook.addRoute("/mini-page", Page, { exact: true });
  routerHook.addPatch("/library/app/:appid", (props: unknown) => props);
  const patch = afterPatch(findModuleChild(() => undefined), "render", () => null);
  void SteamClient.Apps.RunGame("570", "", -1, 100);
  console.log(host, window.innerWidth);
  return {
    name: "Mini Decky",
    titleView: <div className={staticClasses.Title}>Mini Decky</div>,
    content: <Content />,
    icon: <FaShip />,
    onDismount() {
      patch.unpatch();
      routerHook.removeRoute("/mini-page");
    },
  };
});

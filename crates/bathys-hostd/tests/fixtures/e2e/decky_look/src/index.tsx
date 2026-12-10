// SPDX-License-Identifier: GPL-2.0-or-later
// The frontend of bathys-hostd's element-look test fork (tests/steam_cdp.rs), written against @decky/api and @decky/ui as a
// Decky plugin is: a style element, an imported CSS file, a stylesheet added to document.head, a class map's token, a ref
// whose width a layout gives it, one function on a press prop and a focus prop that asks for the host's layer, and a
// Focusable's onFocus.
import { definePlugin } from "@decky/api";
import { Focusable, PanelSection, staticClasses } from "@decky/ui";
import { useEffect, useRef, useState } from "react";
import "./look.css";

function Content() {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [asked, setAsked] = useState<string[]>([]);
  const [focused, setFocused] = useState(false);
  useEffect(() => {
    const style = document.createElement("style");
    style.textContent = ".added { color: blue }";
    document.head.appendChild(style);
    const resize = () => setWidth(box.current!.getBoundingClientRect().width);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  // A press (A, with its gamepad event) may open the layer; focus moving onto it may not.
  const show = (e: { detail?: unknown }) => {
    const what = e.detail ? "press" : "focus";
    box.current!.requestFullscreen().then(
      () => setAsked((a) => [...a, `${what} ok`]),
      (err: { code?: string }) => setAsked((a) => [...a, `${what} ${err.code}`]),
    );
  };
  return (
    <PanelSection title="Look">
      <style>{".look { margin: 0 }"}</style>
      <Focusable className={staticClasses.Title} onOKButton={show} onGamepadFocus={show} onFocus={() => setFocused(true)}>
        <div ref={box} className="look" style={{ marginTop: 4 }}>{`width ${width} asked ${asked.join(", ")} focused ${focused}`}</div>
      </Focusable>
    </PanelSection>
  );
}

export default definePlugin(() => ({ name: "Look Test Plugin", content: <Content />, icon: <span /> }));

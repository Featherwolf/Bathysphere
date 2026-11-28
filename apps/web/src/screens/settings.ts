// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Host settings (SPEC §4 settings, §8.2 `settings.get/set`). A web client may change only the
 * keys that are not trusted-only: of §4's keys that is `autoUpdate`. The trusted keys (catalog,
 * layers, web UI, phone access, developer mode, overlay shortcut) are shown read-only with where
 * to change them; paired phones change nothing (§8.5). Also: overlay show/hide (§4 Overlay, any
 * client), the paired phones list (`remote.devices`, local web UI only), forgetting this phone,
 * and this browser's appearance.
 */
import { type App, type Screen, type ThemeChoice, errorText } from "../app.js";
import { HOST_SETTING_KEYS, may, settingRequiresTrusted } from "../api/access.js";
import type { RemoteDevice } from "../api/protocol.js";
import { ago, HOST_SETTING_LABEL } from "../model/labels.js";
import { button, h, mount, notice, spinner, switchControl } from "../ui/dom.js";
import { kv, screenHead } from "./common.js";

function shown(key: string, v: unknown): string {
  if (v === null || v === undefined) return key === "catalogUrl" ? "None" : key === "overlay.chord" ? "None (no shortcut)" : "—";
  if (typeof v === "boolean") return v ? "On" : "Off";
  return String(v);
}

export function settingsScreen(app: App): Screen {
  const el = h("section", { class: "screen", attrs: { "data-testid": "settings" } });
  const hostCard = h("div", { class: "card", attrs: { "data-testid": "host-settings" } });
  const overlayCard = h("div", { class: "card" });
  const devicesCard = h("div", { class: "card" });
  const deviceCard = h("div", { class: "card" });
  const appearance = h("div", { class: "card" });
  const about = h("div", { class: "card" });
  let devices: RemoteDevice[] | null = null;
  let devicesError: string | null = null;

  function renderHost(): void {
    const s = app.state.get().settings;
    if (!s) {
      mount(hostCard, h("h2", null, "Bathysphere"), spinner("Loading settings"));
      return;
    }
    const cls = app.cls();
    const rows = HOST_SETTING_KEYS.filter((k) => k in s).map((key) => {
      const label = HOST_SETTING_LABEL[key] ?? key;
      const v = s[key];
      const editable = typeof v === "boolean" && may("settings.set", cls, { key });
      if (editable) {
        return h(
          "div",
          { attrs: { "data-setting": key } },
          switchControl({
            id: `host-${key.replace(/\W/g, "-")}`,
            label,
            checked: v,
            onChange: async (on) => {
              try {
                await app.client.call("settings.set", { key, value: on });
                await app.reloadSettings();
              } catch (e) {
                app.fail("The setting was not changed", e);
                renderHost();
              }
            },
          }),
        );
      }
      const where = settingRequiresTrusted(key) ? "Change this in Bathysphere Home on the handheld." : "Change this from the web UI on the handheld.";
      return h(
        "div",
        { class: ["field", "field-switch", "is-readonly"], attrs: { "data-setting": key, "data-readonly": "true" } },
        h("span", { class: "field-label" }, label, h("span", { class: "field-hint" }, where)),
        h("span", { class: ["mono", "setting-value"] }, shown(key, v)),
      );
    });
    mount(hostCard, h("h2", null, "Bathysphere"), h("div", { class: "fields" }, rows));
  }

  function renderOverlay(): void {
    const st = app.state.get();
    const run = async (op: "overlay.show" | "overlay.hide") => {
      try {
        await app.client.call(op);
      } catch (e) {
        app.fail("The overlay did not respond", e);
      }
    };
    mount(
      overlayCard,
      h("h2", null, "Overlay on the handheld"),
      h("p", { class: "small muted" }, st.overlayShown === null ? "Shows Bathysphere above the running game." : st.overlayShown ? "The overlay is showing." : "The overlay is hidden."),
      h("div", { class: "btn-row" }, button("Show overlay", () => void run("overlay.show"), { testid: "overlay-show" }), button("Hide overlay", () => void run("overlay.hide"), { testid: "overlay-hide" })),
    );
  }

  async function loadDevices(): Promise<void> {
    if (!may("remote.devices", app.cls())) return;
    try {
      devices = await app.client.call<RemoteDevice[]>("remote.devices");
      devicesError = null;
    } catch (e) {
      devicesError = errorText(e);
    }
    renderDevices();
  }

  function renderDevices(): void {
    if (!may("remote.devices", app.cls())) {
      devicesCard.hidden = true;
      return;
    }
    devicesCard.hidden = false;
    mount(
      devicesCard,
      h("h2", null, "Paired phones"),
      devicesError
        ? notice("bad", "Could not list paired phones", h("p", null, devicesError))
        : devices === null
          ? spinner("Loading")
          : devices.length === 0
            ? h("p", { class: "muted" }, "No phones are paired.")
            : h(
                "ul",
                { class: "rows", attrs: { "data-testid": "devices" } },
                devices.map((d) =>
                  h(
                    "li",
                    { class: "field-row" },
                    h("span", { class: "grow" }, d.name),
                    h("span", { class: "small muted" }, `paired ${ago(d.pairedAt)}${d.lastSeen ? `, last seen ${ago(d.lastSeen)}` : ""}`),
                  ),
                ),
              ),
      h("p", { class: "small muted" }, "Pair a phone or remove one in Bathysphere Home on the handheld (Settings, Phone access)."),
    );
  }

  function renderThisDevice(): void {
    const dev = app.lan ? app.tokens.device() : null;
    if (!dev) {
      deviceCard.hidden = true;
      return;
    }
    deviceCard.hidden = false;
    mount(
      deviceCard,
      h("h2", null, "This phone"),
      kv([
        ["Name", dev.name],
        ["Remembered", app.tokens.remembered() ? "Yes, on this browser" : "Until this tab closes"],
      ]),
      h("p", { class: "small muted" }, "A paired phone can open plugin pages, browse the store and check for updates. Installing, turning plugins on and changing settings are done on the handheld."),
      button(
        "Forget this phone",
        () => {
          app.tokens.clearDevice();
          app.toast({ title: "This browser forgot the pairing", body: "Remove the phone in Bathysphere Home too, to end it there." });
          app.client.restart();
        },
        { variant: "danger", testid: "forget-device" },
      ),
    );
  }

  function renderAppearance(): void {
    const cur = app.theme();
    const opts: [ThemeChoice, string][] = [
      ["auto", "Match this device"],
      ["dark", "Dark"],
      ["light", "Light"],
    ];
    mount(
      appearance,
      h("h2", null, "Appearance"),
      h("p", { class: "small muted" }, "Only for this browser."),
      h(
        "div",
        { class: "chips", attrs: { role: "group", "aria-label": "Theme" } },
        opts.map(([v, label]) =>
          h(
            "button",
            {
              class: "chip",
              attrs: { type: "button", "aria-pressed": String(cur === v), "data-theme-choice": v },
              on: {
                click: () => {
                  app.setTheme(v);
                  renderAppearance();
                },
              },
            },
            label,
          ),
        ),
      ),
    );
  }

  function renderAbout(): void {
    const st = app.state.get();
    const hello = st.hello;
    mount(
      about,
      h("h2", null, "Connection"),
      kv([
        ["Bathysphere", hello ? hello.hostVersion : "—"],
        ["Host API", hello ? hello.api : "—"],
        ["This page", `${app.version} · ${app.cls() === "remote" ? "paired phone" : "web UI on the handheld"}`],
      ]),
    );
  }

  mount(el, screenHead("Settings"), h("div", { class: "two-col" }, hostCard, h("div", { class: "rows" }, overlayCard, appearance, deviceCard, devicesCard, about)));
  const renderAll = () => {
    renderHost();
    renderOverlay();
    renderDevices();
    renderThisDevice();
    renderAppearance();
    renderAbout();
  };
  renderAll();
  let sig = "";
  return {
    el,
    onSession: () => {
      void app.reloadSettings();
      void loadDevices();
      renderAll();
    },
    onState: () => {
      const st = app.state.get();
      const s = JSON.stringify([st.settings, st.overlayShown, st.hello, st.conn.kind]);
      if (s === sig) return;
      sig = s;
      renderHost();
      renderOverlay();
      renderAbout();
    },
  };
}

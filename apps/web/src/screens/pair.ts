// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Pairing a phone (SPEC §8.5): on the LAN port (https only) a browser without a device token is
 * an unpaired connection that may send only `remote.pair.complete {code, deviceName}`. Home on
 * the handheld shows the 6-digit code (valid 2 minutes, spent after 5 wrong tries) next to the
 * certificate's SHA-256 fingerprint, which the user compares with what this browser shows for
 * the site. hostd answers `{deviceId, token}`; the token is kept (see token.ts: localStorage only
 * when the user ticks "Remember this phone", which starts unticked, else sessionStorage), and the
 * page reconnects as a paired device, offering the token as its WebSocket subprotocol.
 */
import { type App, type Screen, errorText } from "../app.js";
import { HostError } from "../api/client.js";
import type { RemotePairComplete } from "../api/protocol.js";
import { button, chars, h, mount, notice } from "../ui/dom.js";

/** A default device name from the browser (the user can change it). */
export function guessDeviceName(ua: string): string {
  if (/iPhone/.test(ua)) return "iPhone";
  if (/iPad/.test(ua)) return "iPad";
  if (/Android/.test(ua)) return /Mobile/.test(ua) ? "Android phone" : "Android tablet";
  if (/Mac OS X/.test(ua)) return "Mac";
  if (/Windows/.test(ua)) return "Windows PC";
  if (/Linux/.test(ua)) return "Linux computer";
  return "Phone";
}

/** §8.5 `deviceName`: 1–64 chars, no control characters, not blank. */
export function checkDeviceName(s: string): string | null {
  const t = s.trim();
  if (t.length === 0) return "Give this device a name.";
  if (chars(t) > 64) return "At most 64 characters.";
  if (/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Co}\p{Cs}]/u.test(t)) return "Use letters, digits and spaces.";
  return null;
}

export function pairScreen(app: App): Screen {
  const el = h("section", { class: ["screen", "pair"], attrs: { "data-testid": "pair" } });
  const status = h("div", { attrs: { "aria-live": "polite" } });
  const code = h("input", {
    class: "code-input",
    attrs: {
      type: "text",
      id: "pair-code",
      inputmode: "numeric",
      autocomplete: "one-time-code",
      pattern: "[0-9]{6}",
      maxlength: 6,
      placeholder: "000000",
      "aria-describedby": "pair-code-hint",
      "data-testid": "pair-code",
    },
    on: { input: () => (code.value = code.value.replace(/\D/g, "").slice(0, 6)) },
  });
  const name = h("input", { attrs: { type: "text", id: "pair-name", maxlength: 64, autocomplete: "off", "data-testid": "pair-name" } });
  name.value = guessDeviceName(navigator.userAgent);
  // §8.5: the device token goes to localStorage only when the user opts in.
  const remember = h("input", { attrs: { type: "checkbox", id: "pair-remember", "data-testid": "pair-remember" } });
  remember.checked = false;
  let busy = false;
  const submitBtn = button("Pair", () => undefined, { variant: "primary", type: "submit", testid: "pair-submit" });

  async function submit(ev: Event): Promise<void> {
    ev.preventDefault();
    if (busy) return;
    if (!/^[0-9]{6}$/.test(code.value)) {
      mount(status, h("p", { class: "field-error", attrs: { role: "alert" } }, "Enter the 6 digits shown on your handheld."));
      return;
    }
    const nameErr = checkDeviceName(name.value);
    if (nameErr) {
      mount(status, h("p", { class: "field-error", attrs: { role: "alert" } }, nameErr));
      return;
    }
    if (app.client.current.kind !== "pairing") {
      mount(status, h("p", { class: "field-error", attrs: { role: "alert" } }, "Not connected to Bathysphere yet. Wait a moment and try again."));
      return;
    }
    busy = true;
    submitBtn.disabled = true;
    mount(status, h("p", { class: "field-hint" }, "Pairing…"));
    try {
      const deviceName = name.value.trim();
      const r = await app.client.call<RemotePairComplete>("remote.pair.complete", { code: code.value, deviceName });
      app.tokens.setDevice({ deviceId: r.deviceId, token: r.token, name: deviceName }, remember.checked);
      mount(status, notice("good", "Paired", h("p", null, `This browser is now paired as “${deviceName}”.`)));
      app.client.restart();
    } catch (e) {
      const msg =
        e instanceof HostError && e.code === "EINVAL"
          ? "That code did not work. Codes last 2 minutes and stop working after 5 wrong tries; ask Home for a new one if needed."
          : e instanceof HostError && e.code === "ERATE"
            ? "Too many tries. Wait a minute, then try again."
            : errorText(e);
      mount(status, h("p", { class: "field-error", attrs: { role: "alert", "data-testid": "pair-error" } }, msg));
    } finally {
      busy = false;
      submitBtn.disabled = false;
    }
  }

  mount(
    el,
    h("h1", null, "Pair this phone"),
    h(
      "div",
      { class: "card" },
      h(
        "ol",
        null,
        h("li", null, "On your handheld, open Bathysphere Home, then Settings, Phone access, Pair a phone."),
        h("li", null, "Check that the fingerprint Home shows matches this site's certificate in your browser (the lock or warning icon next to the address)."),
        h("li", null, "Enter the 6-digit code from Home below within 2 minutes."),
      ),
      h(
        "form",
        { on: { submit: (e) => void submit(e) }, attrs: { "data-testid": "pair-form", novalidate: true } },
        h("div", { class: "field" }, h("label", { class: "field-label", attrs: { for: "pair-code" } }, "Pairing code"), code, h("span", { class: "field-hint", attrs: { id: "pair-code-hint" } }, "6 digits")),
        h("div", { class: "field" }, h("label", { class: "field-label", attrs: { for: "pair-name" } }, "Name for this device"), name),
        h(
          "label",
          { class: "check", attrs: { for: "pair-remember" } },
          remember,
          h(
            "span",
            { class: "check-text" },
            "Remember this phone",
            h("span", { class: "field-hint" }, "Keeps it paired on this browser after you close it. Leave it off on a shared phone."),
          ),
        ),
        h("div", { class: "btn-row" }, submitBtn),
        status,
      ),
    ),
    h("p", { class: "small muted" }, "A paired phone can open plugin pages, browse the store and check for updates. Installing plugins, permission prompts and settings stay on the handheld."),
  );
  return { el };
}

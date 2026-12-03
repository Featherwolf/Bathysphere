// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Health (SPEC §4 Health, §8.2 `health` result); refreshed on `health.changed` (sent among others
 * when `focusAppid` or `media.state` changes): layers, Steam and the game in focus, L3, isolation,
 * hardware with the probes' warnings, the image worker, the web UI.
 */
import { type App, type Screen, errorText } from "../app.js";
import type { Health, LayerHealth, MediaHealth } from "../api/protocol.js";
import { duration, LAYER_NAME, LAYER_STATE } from "../model/labels.js";
import { badge, button, h, mount, notice, spinner, type Child, type Tone } from "../ui/dom.js";
import { clip } from "../ui/toasts.js";
import { kv, screenHead } from "./common.js";
import { focusAppidOf as focusAppid } from "../model/wire.js";

/** `health.hardware.warnings`: at most 8 of at most 300 characters (§8.2). */
const MAX_HARDWARE_WARNINGS = 8;
const MAX_HARDWARE_WARNING_CHARS = 300;

const yes = (b: boolean, good: Tone = "good", bad: Tone = "bad") => badge(b ? "Yes" : "No", b ? good : bad);

export function healthScreen(app: App): Screen {
  const el = h("section", { class: "screen", attrs: { "data-testid": "health" } });
  const body = h("div", { class: "stack" });
  let health: Health | null = null;
  let error: string | null = null;
  let loading = false;

  async function load(): Promise<void> {
    if (loading) return;
    loading = true;
    try {
      health = await app.client.call<Health>("health");
      error = null;
    } catch (e) {
      error = errorText(e);
    } finally {
      loading = false;
    }
    render();
  }

  const unsub = app.client.on("health.changed", () => void load());

  function layer(key: "l0" | "l1" | "l2" | "l3", l: LayerHealth): HTMLElement {
    const st = LAYER_STATE[l.state] ?? { label: l.state, tone: "neutral" as const };
    return h(
      "div",
      { class: "layer-row", attrs: { "data-layer": key } },
      h("span", null, LAYER_NAME[key]),
      badge(st.label, st.tone),
      l.reason ? h("p", { class: "layer-reason" }, l.reason) : null,
    );
  }

  function card(title: string, ...children: Child[]): HTMLElement {
    return h("div", { class: "card" }, h("h2", null, title), ...children);
  }

  function render(): void {
    if (!health) {
      mount(body, error ? notice("bad", "Could not read Bathysphere's health", h("p", null, error)) : spinner("Reading health"));
      return;
    }
    const x = health;
    const hw = x.hardware;
    mount(
      body,
      x.safeMode
        ? notice("warn", "Safe mode", h("p", null, "Bathysphere started with every plugin turned off and the Steam layers off. Leave safe mode in Bathysphere Home."))
        : null,
      error ? notice("warn", "The last refresh failed", h("p", null, error)) : null,
      h(
        "div",
        { class: "two-col" },
        card("Layers", h("div", null, layer("l0", x.layers.l0), layer("l1", x.layers.l1), layer("l2", x.layers.l2), layer("l3", x.layers.l3))),
        card(
          "Steam",
          kv([
            ["Running", yes(x.steam.running, "good", "neutral")],
            ["Game in focus", focusAppid(x) !== null ? h("span", { class: "mono", attrs: { "data-testid": "focus-appid" } }, String(focusAppid(x))) : "None"],
            ["Build", x.steam.build ? h("span", { class: "mono" }, x.steam.build) : "—"],
            ["Up for", x.steam.uptimeS !== undefined ? duration(x.steam.uptimeS) : "—"],
            ["Gamescope", x.gamescope.present ? (x.gamescope.actionBinding ? "Present, shortcuts supported" : "Present") : "Not running"],
            ["Debug port flag", x.debugFlag.present ? `Present (${x.debugFlag.owner === "bathysphere" ? "created by Bathysphere" : x.debugFlag.owner === "decky" ? "Decky" : x.debugFlag.owner === "user" ? "yours" : "unknown"})` : "Absent"],
            ["Debug port", h("span", null, x.cdp.bind, x.cdp.originCheck === false ? badge("Origin check off", "bad") : null)],
            ["Other debug clients", x.cdp.otherClients.length ? x.cdp.otherClients.join(", ") : "None"],
            ["Dropped messages", String(x.cdp.dropped)],
            ["Short-session tracker", `${x.restartTracker.lines} line${x.restartTracker.lines === 1 ? "" : "s"}`],
          ]),
        ),
        card(
          "Inside Steam (L3)",
          kv([
            ["Data pack", x.l3.dataPack ? h("span", { class: "mono" }, `${x.l3.dataPack}${x.l3.packSource === "developer" ? " (developer)" : ""}${x.l3.bundler ? ` · ${x.l3.bundler}` : ""}`) : "None for this build"],
          ]),
          x.l3.points.length
            ? h(
                "ul",
                { class: "rows" },
                x.l3.points.map((p) => h("li", { class: "layer-row" }, h("span", null, p.point), badge(p.ok ? "Working" : "Paused", p.ok ? "good" : "warn"), p.reason ? h("p", { class: "layer-reason" }, p.reason) : null)),
              )
            : null,
        ),
        card(
          "Plugin isolation",
          x.isolation
            ? kv([
                ["bubblewrap", yes(x.isolation.bwrap)],
                ["Landlock ABI", x.isolation.landlock_abi != null ? String(x.isolation.landlock_abi) : "—"],
                ["seccomp", yes(x.isolation.seccomp)],
                ["cgroup", yes(x.isolation.cgroup)],
                ...(x.isolation.reason ? ([["Note", x.isolation.reason]] as [string, Child][]) : []),
              ])
            : h("p", { class: "muted" }, "No plugin has started yet."),
          h("h3", null, "Kernel"),
          kv([
            ["Landlock ABI", x.kernel.landlockAbi !== null ? String(x.kernel.landlockAbi) : "None"],
            ["Security modules", x.kernel.lsm.join(", ") || "—"],
            ["User namespaces", yes(x.kernel.userns)],
          ]),
        ),
        card(
          "Hardware",
          hardwareWarnings(hw.warnings),
          kv([
            ["steamos-manager", hw.steamosManager === "present" ? "Present" : "Absent"],
            ["power-profiles-daemon", hw.ppd === "present" ? "Present" : hw.ppd === "unauthorized" ? "Present, not authorised" : "Absent"],
            ["Provider", hw.provider ? `${hw.provider.name} ${hw.provider.version} (${hw.provider.device}, ${hw.provider.state}, grants ${hw.provider.grants})` : "None"],
            ["Interfaces", hw.interfaces.length ? hw.interfaces.map((i) => `${i.name} (${i.backend})`).join(", ") : "None"],
            [
              "Other daemons",
              hw.daemons.length ? h("span", null, hw.daemons.filter((d) => d.present).map((d) => h("span", null, `${d.name} `, d.authenticated ? null : badge("unauthenticated", "warn")))) : "None",
            ],
          ]),
          hw.knobs.length
            ? h(
                "div",
                { class: "table-wrap" },
                h(
                  "table",
                  { class: "table", attrs: { "data-testid": "knobs" } },
                  h("thead", null, h("tr", null, h("th", null, "Knob"), h("th", null, "Backend"), h("th", null, "Held by"), h("th", null, "State"))),
                  h(
                    "tbody",
                    null,
                    hw.knobs.map((k) =>
                      h(
                        "tr",
                        null,
                        h("td", { class: "mono" }, k.knob),
                        h("td", null, k.backend),
                        h("td", { class: "mono" }, k.lease ?? "—"),
                        h(
                          "td",
                          null,
                          k.overridden ? badge("Overridden", "warn") : null,
                          k.lastReadBack === "mismatch" ? badge("Read-back mismatch", "bad") : k.lastReadBack === "ok" ? badge("OK", "good") : null,
                          k.coWriters.length ? h("span", { class: "small muted" }, ` also: ${k.coWriters.join(", ")}`) : null,
                        ),
                      ),
                    ),
                  ),
                ),
              )
            : null,
        ),
        mediaCard(x.media),
        card("Web UI", kv([["Listening", yes(x.web.bound, "good", "neutral")]])),
      ),
    );
  }

  /** `health.hardware.warnings` (§8.2): what the hardware probes found wrong, one line each. */
  function hardwareWarnings(warnings: unknown): HTMLElement | null {
    const list = Array.isArray(warnings) ? warnings.filter((w): w is string => typeof w === "string" && w.length > 0).slice(0, MAX_HARDWARE_WARNINGS) : [];
    if (list.length === 0) return null;
    return notice(
      "warn",
      list.length === 1 ? "A hardware problem" : `${list.length} hardware problems`,
      h("ul", { class: "list-plain", attrs: { "data-testid": "hardware-warnings" } }, list.map((w) => h("li", null, clip(w, MAX_HARDWARE_WARNING_CHARS)))),
    );
  }

  /** `health.media` (§6.4, §8.2): the image worker and what it did since Bathysphere started. */
  function mediaCard(m: MediaHealth | undefined): HTMLElement {
    if (!m || typeof m !== "object") return card("Images", h("p", { class: "muted", attrs: { "data-testid": "media-health" } }, "Not reported by this Bathysphere."));
    const state =
      m.state === "running"
        ? badge("Running", "good")
        : m.state === "idle"
          ? badge("Idle, starts with the next image", "neutral")
          : badge("Not available: images show a placeholder", "bad");
    const n = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? String(v) : "—");
    return h(
      "div",
      { class: "card", attrs: { "data-testid": "media-health" } },
      h("h2", null, "Images"),
      kv([
        ["Image worker", state],
        ...(m.state === "unavailable" && typeof m.reason === "string" ? ([["Why", m.reason]] as [string, Child][]) : []),
        ["Images re-encoded", n(m.images)],
        ["Refused or failed", n(m.errors)],
        ["Too slow", n(m.timeouts)],
      ]),
      h("p", { class: "small muted" }, "Counted since Bathysphere started; images served again from the cache are not counted."),
    );
  }

  mount(el, screenHead("Health", "How Bathysphere runs on this device", button("Refresh", () => void load(), { testid: "health-refresh" })), body);
  render();
  return {
    el,
    onSession: () => void load(),
    destroy: () => unsub(),
  };
}

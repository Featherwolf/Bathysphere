// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * "Confirm on your handheld" (SPEC §4 Consent, §8.2): a web client may start a catalog install
 * or an update, but the consent prompt is drawn only by Home, the overlay or the CLI on the
 * handheld, and only they may answer it (`consent.answer` is trusted-only; `consent.request` is
 * pushed to trusted clients only). So the web UI shows what the prompt will ask, read-only, and
 * waits for `consent.resolved {consentId, accepted}`, which hostd sends to the connection that
 * started the request: accepted (installed or updated), or declined or withdrawn (expired, replaced
 * by a newer request, plugin uninstalled or revoked). The plugin list changing to the new version
 * also settles it (after a reconnect the push goes to the old connection). There is no Allow or
 * Don't allow control on this page, and the client refuses `consent.answer` itself.
 */
import type { App, PendingConsent } from "../app.js";
import type { ConsentRequest } from "../api/protocol.js";
import { ROBUSTNESS } from "../model/labels.js";
import { button, h, notice } from "../ui/dom.js";
import { permissionList, robustnessBadge } from "./common.js";

function section(title: string, items: (string | HTMLElement)[]): HTMLElement | null {
  if (items.length === 0) return null;
  return h("div", { class: "consent-part" }, h("h3", null, title), h("ul", { class: "list-plain" }, items.map((i) => h("li", null, i))));
}

/** What the handheld's prompt lists (§4), as read-only text. */
export function consentSummary(c: ConsentRequest): HTMLElement {
  const servers: (string | HTMLElement)[] = [
    ...c.network.map((n) =>
      h(
        "span",
        null,
        h("span", { class: "mono" }, n.host),
        n.reason ? ` — ${n.reason}` : "",
        n.when ? h("span", { class: "muted small" }, ` (only while the "${n.when}" setting is on)`) : null,
      ),
    ),
    ...[...c.media.images, ...c.media.video]
      .filter((x, i, a) => !x.startsWith("@") && a.indexOf(x) === i)
      .map((x) => h("span", { class: "mono" }, x)),
  ];
  const groups = Object.entries(c.media.groups).map(([g, hosts]) =>
    h("span", null, h("span", { class: "mono" }, g), `: ${hosts.length} host${hosts.length === 1 ? "" : "s"} (${hosts.join(", ")})`),
  );
  const lo = c.launchOptions;
  const launch = lo ? [...lo.vars.map((v) => h("span", { class: "mono" }, `${v.name}=${v.values}`)), ...lo.args.map((a) => h("span", { class: "mono" }, a))] : [];
  return h(
    "div",
    { class: "consent-summary", attrs: { "data-testid": "consent-summary" } },
    h(
      "p",
      null,
      h("strong", null, `${c.plugin.name} ${c.plugin.version}`),
      c.plugin.authors.length ? ` by ${c.plugin.authors.join(", ")}` : "",
      " ",
      robustnessBadge(c.robustness),
    ),
    h("p", { class: "small muted" }, ROBUSTNESS[c.robustness]?.hint ?? ""),
    c.source === "file" ? h("p", null, "Local package, not from the catalog", c.sha256 ? h("span", { class: "mono" }, ` SHA-256 ${c.sha256}`) : null) : null,
    c.update
      ? h(
          "p",
          { class: "small" },
          `Update from ${c.update.from}.`,
          c.update.addedPermissions.length ? ` Adds: ${c.update.addedPermissions.join(", ")}.` : "",
          c.update.changed.length ? ` Changes: ${c.update.changed.join(", ")}.` : "",
        )
      : null,
    h("h3", null, "It asks to"),
    permissionList(c.permissions),
    section("Can contact these servers", servers),
    section("Media groups", groups),
    c.background ? section("Background", ["Runs in the background whenever Game Mode starts"]) : null,
    section("Starts for these events", c.events.map((e) => h("span", { class: "mono" }, e))),
    section("Launch options it may set", launch),
    section("Files in your home folder it reads", c.homeRead.map((x) => h("span", { class: "mono" }, `~/${x}`))),
    section("Environment variables it reads", c.envRead.map((x) => h("span", { class: "mono" }, x))),
    section("User services it watches", c.userUnits.map((x) => h("span", { class: "mono" }, x))),
    section("System files it reads", c.systemRead.map((x) => h("span", { class: "mono" }, x))),
    section("Hardware", c.hardware.flatMap((hw) => hw.lines)),
    section(
      "Steps it may ask you to run yourself",
      c.instructions.map((i) =>
        h("span", null, i.title, i.admin ? h("strong", null, " · Administrator command") : null, i.runsCode ? h("strong", null, " · Downloads or runs code") : null),
      ),
    ),
    c.replacesSource ? h("p", { class: "small" }, "It replaces a plugin installed from another source; the prompt asks whether to keep its data.") : null,
  );
}

/** The waiting card for one pending install or update. */
export function consentWaitCard(app: App, p: PendingConsent): HTMLElement {
  if (p.state === "done") {
    return h(
      "div",
      { attrs: { "data-testid": "consent-done", "data-plugin": p.pluginId } },
      notice(
        "good",
        p.kind === "install" ? `${p.name} is installed` : `${p.name} is updated to ${p.version}`,
        h(
          "div",
          { class: "btn-row" },
          h("a", { class: ["btn", "btn-primary"], attrs: { href: `#/plugin/${encodeURIComponent(p.pluginId)}` } }, "Open"),
          button("Done", () => app.dismissPending(p.pluginId), { variant: "ghost" }),
        ),
      ),
    );
  }
  if (p.state === "declined") {
    return h(
      "div",
      { attrs: { "data-testid": "consent-declined", "data-plugin": p.pluginId } },
      notice(
        "warn",
        p.kind === "install" ? `${p.name} was not installed` : `${p.name} was not updated`,
        h("p", null, "The request was declined on the handheld, or it was withdrawn (it expired, or a newer request replaced it). Nothing changed."),
        h("div", { class: "btn-row" }, button("Done", () => app.dismissPending(p.pluginId), { variant: "ghost", testid: "dismiss-pending" })),
      ),
    );
  }
  const detail = p.consent
    ? h("details", { class: "disclosure" }, h("summary", null, "What the prompt on your handheld asks"), consentSummary(p.consent))
    : null;
  return h(
    "div",
    { class: ["notice", "tone-neutral"], attrs: { role: "status", "data-testid": "confirm-on-handheld", "data-plugin": p.pluginId } },
    h(
      "div",
      { class: "handheld" },
      h("span", { class: "handheld-art", attrs: { "aria-hidden": "true" } }),
      h(
        "div",
        null,
        h("p", { class: "notice-title" }, "Confirm on your handheld"),
        h(
          "p",
          null,
          `Bathysphere Home on your handheld is asking whether to allow ${p.name} ${p.version}. `,
          "Only the handheld can answer: nothing is installed until you choose Allow there, and this page cannot answer for you.",
        ),
        h("p", { class: "small muted" }, "If Home is not open, open it from your Steam library. If you choose Don't allow, nothing changes."),
        h("p", { class: "waiting" }, h("span", { class: "spinner", attrs: { "aria-hidden": "true" } }), "Waiting for your answer on the handheld…"),
      ),
    ),
    detail,
    h("div", { class: "btn-row" }, button("Hide this", () => app.dismissPending(p.pluginId), { variant: "ghost", testid: "dismiss-pending" })),
  );
}

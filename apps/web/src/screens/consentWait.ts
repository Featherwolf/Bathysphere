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
import { robustnessBadge } from "./common.js";

/** The §4.1 consent catalogue's lines by id: bathys-proto's consent-lines.json, put in at build time. */
declare const __CONSENT_LINES__: Record<string, string>;

/** Where each line's FAQ section is (§4.1): docs/consent-faq.md, on GitHub until the website is live. */
export const FAQ = "https://github.com/Featherwolf/bathysphere/blob/main/docs/consent-faq.md";

/** One prompt line: the catalogue's words, each `{name}` replaced by its value (a list joined with ", ") as text. */
function line(l: ConsentRequest["lines"][number]): (string | HTMLElement)[] {
  return __CONSENT_LINES__[l.id]!.split(/\{([a-z][a-z0-9]*)\}/).map((part, i) => {
    if (i % 2 === 0) return part;
    const v = l.values[part];
    return h("span", { class: "mono" }, Array.isArray(v) ? v.join(", ") : (v ?? ""));
  });
}

/** What the handheld's prompt shows (§4, §4.1), read-only: who asks, then hostd's lines, each linked to its FAQ section. */
export function consentSummary(c: ConsentRequest): HTMLElement {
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
    c.update
      ? h(
          "p",
          { class: "small" },
          `Update from ${c.update.from}.`,
          c.update.addedPermissions.length ? ` Adds: ${c.update.addedPermissions.join(", ")}.` : "",
          c.update.changed.length ? ` Changes: ${c.update.changed.join(", ")}.` : "",
        )
      : null,
    h(
      "ul",
      { class: "list-plain" },
      c.lines
        .filter((l) => Object.hasOwn(__CONSENT_LINES__, l.id))
        .map((l) =>
          h(
            "li",
            null,
            line(l),
            " ",
            h("a", { class: "small", attrs: { href: `${FAQ}#${encodeURIComponent(l.id)}`, target: "_blank", rel: "noopener noreferrer" } }, "What does this mean?"),
          ),
        ),
    ),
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

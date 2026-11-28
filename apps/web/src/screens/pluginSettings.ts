// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The settings form of a plugin page (SPEC §8.3 "settings form generated from `settings`"),
 * saved with `plugin.settings.set {id, key, value}` (any authenticated client, §8.2). hostd checks
 * every value against the manifest; its error is shown next to the field.
 */
import { type App, errorText } from "../app.js";
import { buildFields, coerce, type FieldSpec, TEXT_MAX_CHARS } from "../model/settingsForm.js";
import { button, h, mount, notice, switchControl } from "../ui/dom.js";

export interface SettingsFormHandle {
  el: HTMLElement;
  render(values: Record<string, unknown>, defs: unknown): void;
}

export function settingsForm(app: App, pluginId: string, onSaved: (key: string, value: unknown) => void): SettingsFormHandle {
  const el = h("div", { class: "card", attrs: { "data-testid": "settings-form" } });
  const status = new Map<string, HTMLElement>();

  function fieldId(key: string): string {
    return `set-${pluginId.replace(/[^a-z0-9]/gi, "_")}-${key}`;
  }

  async function save(f: FieldSpec, raw: string | boolean): Promise<void> {
    const out = status.get(f.key);
    const c = coerce(f, raw);
    if (!c.ok) {
      if (out) mount(out, h("p", { class: "field-error", attrs: { role: "alert" } }, c.error));
      return;
    }
    if (out) mount(out, h("p", { class: "field-hint" }, "Saving…"));
    try {
      await app.client.call("plugin.settings.set", { id: pluginId, key: f.key, value: c.value });
      onSaved(f.key, c.value);
      if (out) mount(out, h("p", { class: "field-ok" }, "Saved"));
    } catch (e) {
      if (out) mount(out, h("p", { class: "field-error", attrs: { role: "alert" } }, errorText(e)));
    }
  }

  function control(f: FieldSpec): HTMLElement {
    const id = fieldId(f.key);
    const out = h("div", { attrs: { "aria-live": "polite", "data-testid": `status-${f.key}` } });
    status.set(f.key, out);
    switch (f.kind) {
      case "toggle":
        return h("div", { attrs: { "data-setting": f.key } }, switchControl({ id, label: f.label, checked: f.value, onChange: (v) => void save(f, v) }), out);
      case "select": {
        const sel = h(
          "select",
          { attrs: { id }, on: { change: () => void save(f, sel.value) } },
          f.options.map((o) => h("option", { attrs: { value: o.value, selected: o.value === f.value } }, o.label)),
        );
        sel.value = f.value;
        return h("div", { class: "field", attrs: { "data-setting": f.key } }, h("label", { class: "field-label", attrs: { for: id } }, f.label), sel, out);
      }
      case "slider": {
        const shown = h("output", { attrs: { for: id } }, String(f.value));
        const range = h("input", {
          attrs: { type: "range", id, min: f.min, max: f.max, step: f.step, value: f.value },
          on: {
            input: () => (shown.textContent = range.value),
            change: () => void save(f, range.value),
          },
        });
        range.value = String(f.value);
        return h(
          "div",
          { class: "field", attrs: { "data-setting": f.key } },
          h("label", { class: "field-label", attrs: { for: id } }, h("span", null, f.label, ": ", shown), h("span", { class: "field-hint" }, `${f.min} to ${f.max}`)),
          range,
          out,
        );
      }
      case "text":
      case "number": {
        const input = h("input", {
          attrs: {
            type: f.kind === "number" ? "number" : "text",
            id,
            value: String(f.value),
            step: f.kind === "number" ? "any" : null,
            maxlength: f.kind === "text" ? TEXT_MAX_CHARS : null,
            autocomplete: "off",
            spellcheck: f.kind === "text" ? "false" : null,
          },
          on: { keydown: (e) => e.key === "Enter" && void save(f, input.value) },
        });
        input.value = String(f.value);
        return h(
          "div",
          { class: "field", attrs: { "data-setting": f.key } },
          h("label", { class: "field-label", attrs: { for: id } }, f.label),
          h("div", { class: "field-row" }, input, button("Save", () => void save(f, input.value), { testid: `save-${f.key}` })),
          out,
        );
      }
      case "readonly":
        return h(
          "div",
          { class: "field", attrs: { "data-setting": f.key } },
          h("span", { class: "field-label" }, f.label),
          h("span", { class: "mono" }, JSON.stringify(f.value)),
          h("span", { class: "field-hint" }, "Shown as stored; change it in Bathysphere Home."),
        );
    }
  }

  return {
    el,
    render(values, defs) {
      status.clear();
      const fields = buildFields(values, defs);
      if (fields.length === 0) {
        mount(el, h("p", { class: "muted" }, "This plugin has no settings."));
        return;
      }
      const inferred = fields.some((f) => f.inferred);
      mount(
        el,
        inferred
          ? notice(
              "neutral",
              "Settings by name",
              h(
                "p",
                { class: "small" },
                "Bathysphere sends the web UI each setting's value but not its label or range, so they are listed by their names. Bathysphere checks every change.",
              ),
            )
          : null,
        h("div", { class: "fields" }, fields.map(control)),
      );
    },
  };
}

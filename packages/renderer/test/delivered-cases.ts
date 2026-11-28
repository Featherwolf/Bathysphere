// SPDX-License-Identifier: MIT
/**
 * Delivered trees that no shared plugin fixture produces, for schemas/fixtures/ui-trees/delivered
 * and delivered-invalid (`npm run fixtures:delivered`). Every renderer and
 * `bathys_proto::ui::validate_delivered` are tested against them:
 * - `settings--*`: expanded `setting` nodes (§6.2) of every control, a `when` toggle (`homeOnly`),
 *   and the bare form an older hostd sends;
 * - `limits--*`: the edges of the delivered limits (the 128-byte formatting band, 200 remote images
 *   counted with richText images and clip posters);
 * - the invalid cases, each with the pointer and error code the host reports.
 * Test code only.
 */
import { deliver, type SettingsSource } from "./deliver.js";

export { deliver };

type Obj = Record<string, unknown>;

const panel = (...children: unknown[]): Obj => ({ type: "panel", title: "Delivered", children });

/** A manifest with every kind of setting; `sync` gates a host (`when`). */
export const SETTINGS_MANIFEST: SettingsSource = {
  settings: [
    { key: "sync", type: "toggle", label: "Sync with the server", default: false },
    { key: "showBadges", type: "toggle", label: "Show badges", default: true },
    { key: "fontSize", type: "slider", label: "Font size", min: 10, max: 24, step: 1, default: 14 },
    { key: "opacity", type: "slider", label: "Opacity", min: 0, max: 1, step: 0.05, default: 0.8 },
    { key: "region", type: "select", label: "Store region", options: [{ value: "us", label: "United States" }, { value: "eu", label: "Europe" }, { value: "jp", label: "Japan" }], default: "us" },
    { key: "nickname", type: "text", label: "Nickname", default: "" },
  ],
  network: [{ host: "api.example.com", reason: "Sync", when: "sync" }],
  values: { fontSize: 18, region: "eu", nickname: "Deck", opacity: 0.25 },
};

const settingsTree = panel(
  { type: "text", text: "Settings", variant: "heading" },
  { type: "setting", key: "sync" },
  { type: "setting", key: "showBadges" },
  { type: "row", children: [{ type: "setting", key: "fontSize" }, { type: "setting", key: "opacity" }] },
  { type: "section", title: "More", children: [{ type: "setting", key: "region" }, { type: "setting", key: "nickname" }] },
  { type: "button", label: "Done", onClick: "h:1" },
);

const doc = (images: string[], poster: string): Obj => ({
  type: "richText",
  key: "notes",
  chunk: 1100,
  doc: {
    v: 1,
    blocks: [
      ...images.map((src, i) => (i % 2 ? { t: "p", inl: [{ t: "img", src, alt: "" }] } : { t: "img", src, alt: "" })),
      { t: "clip", sources: [{ url: "https://video.akamai.steamstatic.com/c.webm" }], poster },
    ],
  },
});
const image = (i: number): Obj => ({ type: "image", src: `https://cdn.akamai.steamstatic.com/i/${i}.jpg`, alt: "", size: "thumb" });
const band = (n: number): string => "x".repeat(n);

/** Valid delivered trees by file name. */
export function validCases(): Record<string, unknown> {
  return {
    "settings--all-controls.json": deliver(settingsTree, SETTINGS_MANIFEST),
    "settings--legacy-bare.json": deliver(settingsTree, { settings: [] }),
    "limits--formatted-band.json": panel(
      { type: "text", text: band(4096 + 128) },
      { type: "listItem", label: "Formatted", description: band(4096 + 128) },
      { type: "field", label: "Formatted", value: band(4096 + 128) },
    ),
    // 198 images + a doc image + a doc image already counted + a clip poster = 200 distinct URLs.
    "limits--remote-images-200-with-doc.json": panel(
      ...Array.from({ length: 198 }, (_, i) => image(i)),
      doc(["https://cdn.akamai.steamstatic.com/i/doc-a.jpg", "https://cdn.akamai.steamstatic.com/i/0.jpg"], "https://cdn.akamai.steamstatic.com/i/doc-poster.jpg"),
    ),
  };
}

export interface InvalidCase {
  tree: unknown;
  pointer: string;
  code: string;
}

/** Invalid delivered trees by file name, with what the host reports. */
export function invalidCases(): Record<string, InvalidCase> {
  const all = deliver<Obj>(settingsTree, SETTINGS_MANIFEST);
  const kids = all.children as Obj[];
  const sync = kids[1]!;
  const fontSize = ((kids[3]!.children as Obj[])[0]!);
  const region = ((kids[4]!.children as Obj[])[0]!);
  const nickname = ((kids[4]!.children as Obj[])[1]!);
  const one = (n: Obj): Obj => panel(n);
  const without = (n: Obj, k: string): Obj => Object.fromEntries(Object.entries(n).filter(([x]) => x !== k));
  const at = "/children/0";
  return {
    "setting-toggle-value-type.json": { tree: one({ ...sync, value: "yes" }), pointer: `${at}/value`, code: "invalid-prop" },
    "setting-slider-out-of-range.json": { tree: one({ ...fontSize, value: 30 }), pointer: `${at}/value`, code: "invalid-prop" },
    "setting-slider-min-not-below-max.json": { tree: one({ ...fontSize, max: 10 }), pointer: `${at}/max`, code: "invalid-prop" },
    "setting-select-unknown-value.json": { tree: one({ ...region, value: "au" }), pointer: `${at}/value`, code: "invalid-prop" },
    "setting-select-duplicate-option.json": { tree: one({ ...region, options: [{ value: "eu", label: "A" }, { value: "eu", label: "B" }] }), pointer: `${at}/options/1/value`, code: "invalid-prop" },
    "setting-unknown-control.json": { tree: one({ ...nickname, control: "color" }), pointer: `${at}/control`, code: "invalid-prop" },
    "setting-prop-of-other-control.json": { tree: one({ ...sync, min: 0 }), pointer: `${at}/min`, code: "invalid-prop" },
    "setting-home-only-on-slider.json": { tree: one({ ...fontSize, homeOnly: true }), pointer: `${at}/homeOnly`, code: "invalid-prop" },
    "setting-expanded-without-control.json": { tree: one(without(sync, "control")), pointer: `${at}/homeOnly`, code: "invalid-prop" },
    "setting-missing-label.json": { tree: one(without(nickname, "label")), pointer: at, code: "missing-prop" },
    "setting-slider-missing-step.json": { tree: one(without(fontSize, "step")), pointer: at, code: "missing-prop" },
    "setting-unknown-prop.json": { tree: one({ ...nickname, secret: true }), pointer: `${at}/secret`, code: "unknown-prop" },
    // What the manifest rules for settings guarantee of anything hostd fills in (§3.2).
    "setting-key-not-a-setting-key.json": { tree: one({ ...nickname, key: "not a key!" }), pointer: `${at}/key`, code: "invalid-prop" },
    "setting-label-control-char.json": { tree: one({ ...sync, label: "Sync\u0007" }), pointer: `${at}/label`, code: "invalid-prop" },
    "setting-label-blank.json": { tree: one({ ...sync, label: "   " }), pointer: `${at}/label`, code: "invalid-prop" },
    "setting-option-label-empty.json": { tree: one({ ...region, options: [{ value: "eu", label: "" }, { value: "us", label: "US" }] }), pointer: `${at}/options/0/label`, code: "invalid-prop" },
    "setting-option-value-too-long.json": { tree: one({ ...region, value: "eu", options: [{ value: "eu", label: "EU" }, { value: "u".repeat(65), label: "Long" }] }), pointer: `${at}/options/1/value`, code: "invalid-prop" },
    "setting-text-value-too-long.json": { tree: one({ ...nickname, value: "n".repeat(1025) }), pointer: `${at}/value`, code: "invalid-prop" },
    "setting-text-value-control-char.json": { tree: one({ ...nickname, value: "Deck\u202e" }), pointer: `${at}/value`, code: "invalid-prop" },
    "string-too-long-label.json": { tree: one({ type: "button", label: band(4097), onClick: "h:1" }), pointer: `${at}/label`, code: "string-too-long" },
    "string-too-long-setting-value.json": { tree: one({ ...nickname, value: band(4097) }), pointer: `${at}/value`, code: "string-too-long" },
    "string-too-long-formatted.json": { tree: one({ type: "text", text: band(4096 + 129) }), pointer: `${at}/text`, code: "string-too-long" },
    "too-many-remote-images-doc.json": {
      // 199 images + doc-a (200) + doc-b, an inline image (201).
      tree: panel(
        ...Array.from({ length: 199 }, (_, i) => image(i)),
        doc(["https://cdn.akamai.steamstatic.com/i/doc-a.jpg", "https://cdn.akamai.steamstatic.com/i/doc-b.jpg"], "https://cdn.akamai.steamstatic.com/i/doc-poster.jpg"),
      ),
      pointer: "/children/199/doc/blocks/1/inl/0/src",
      code: "too-many-remote-images",
    },
    // 199 images + the clip poster (200) + one more image (201).
    "too-many-remote-images-poster.json": {
      tree: panel(
        ...Array.from({ length: 199 }, (_, i) => image(i)),
        doc([], "https://cdn.akamai.steamstatic.com/i/doc-poster.jpg"),
        image(500),
      ),
      pointer: "/children/200/src",
      code: "too-many-remote-images",
    },
    "data-url-delivered.json": { tree: one({ type: "image", src: "data:image/png;base64,AAAA", alt: "" }), pointer: `${at}/src`, code: "invalid-prop" },
  };
}

<!-- SPDX-License-Identifier: MIT -->
# @bathysphere/sdk

The SDK for writing [Bathysphere](../../docs/spec/SPEC.md) plugins, for host API **1.2.0** (SPEC
v1.2). A plugin runs in the host's sandbox (a QuickJS runtime, never inside Steam) and describes its
UI as declarative trees. The host draws them in Bathysphere Home, the overlay, the phone UI and,
where healthy, inside Steam.

The SDK provides:

- `definePlugin`: registers render functions, commands, menu actions and lifecycle hooks, and
  answers the host's invokes for you (surface instances, modals, handler ids, re-rendering).
- `host.*`: a typed promise API for every broker method of SPEC §5.3 (host API 1.2.0, Phases A, B,
  D and H): storage, secrets, files, home-folder and system-file reads, toasts, network, Steam
  (library, launch options, game files, artwork, the L2 allowlist), system (info, sensors, TDP, GPU,
  CPU boost, power conflicts, charge limit), hardware (governor, energy holds, boost, EPP, CPU
  limits, SoC balance, GPU range, fan, charge behaviour, profile rules, leases), display looks,
  session environment, user units, clipboard, host dialogs, modals and the open-URL sheet, and
  navigation, Python backend calls and root actions.
- `ui.*` builders, capitalised components and a JSX runtime for every node of SPEC §6 (v1, Phase A
  and Phase B), all producing the same nodes, checked with the host's own rules before sending.

It has no runtime dependencies and uses only what the Bathysphere runtime provides
(`globalThis.__bathys`, timers, `TextEncoder`/`TextDecoder`, `atob`/`btoa`, `structuredClone`).

## Tutorial: a per-game notes plugin

### 1. Manifest

`manifest.json` declares what the plugin contributes and which permissions it needs (SPEC §3.2,
§3.3). Users see the permissions in the consent prompt. A plugin that uses any v1.1 field, method or
node declares `"api": "^1.1"`.

```json
{
  "manifestVersion": 1,
  "id": "io.github.alice.game-notes",
  "name": "Game Notes",
  "version": "1.0.0",
  "description": "Keep notes per game.",
  "authors": ["alice"],
  "license": "MIT",
  "api": "^1.1",
  "main": "main.js",
  "contributes": {
    "panels": [{ "id": "main", "title": "Game Notes" }],
    "gamePageSections": [{ "id": "notes", "title": "Notes" }],
    "commands": [{ "id": "clear", "title": "Clear all notes" }]
  },
  "permissions": ["storage", "notifications", "steam.apps.read"],
  "settings": [{ "key": "showCount", "type": "toggle", "label": "Show note count", "default": true }]
}
```

### 2. Code

`src/main.tsx`:

```tsx
import { definePlugin, host, Panel, Section, Text, Button, TextField, List, ListItem, Setting } from "@bathysphere/sdk";

type Notes = Record<string, string[]>;
let notes: Notes = {};
let draft = "";

async function save(): Promise<void> {
  await host.storage.set("notes", notes);
}

export default definePlugin({
  async activate() {
    notes = (await host.storage.get<Notes>("notes")) ?? {};
  },

  // One render function per contributed surface. Return a tree; the SDK serializes it.
  panels: {
    main: (ctx) => (
      <Panel title="Game Notes">
        <Section title="All games">
          <List>
            {Object.entries(notes).map(([appid, list]) => (
              <ListItem key={appid} label={`App ${appid}`} trailing={String(list.length)} />
            ))}
          </List>
        </Section>
        {/* The host draws the manifest setting's own control. */}
        <Setting key="showCount" />
      </Panel>
    ),
  },

  // One game-page section instance per game: ctx is {appid, name, isShortcut, installed}.
  gamePageSections: {
    notes: ({ appid, name }) => (
      <Panel title={`Notes for ${name}`}>
        {(notes[appid] ?? []).map((n, i) => <Text key={i} wrap>{n}</Text>)}
        <TextField
          label="New note"
          value={draft}
          onChange={(v) => { draft = v; }}
          onSubmit={async (v) => {
            (notes[appid] ??= []).push(v);
            draft = "";
            await save();
          }}
        />
      </Panel>
    ),
  },

  commands: {
    clear: async () => {
      notes = {};
      await save();
      await host.toasts.show("Notes cleared");
    },
  },
});
```

The same tree without JSX:

```ts
import { ui } from "@bathysphere/sdk";

ui.panel({ title: `Notes for ${name}` },
  (notes[appid] ?? []).map((n, i) => ui.text(n, { key: String(i), wrap: true })),
  ui.textField({ label: "New note", value: draft, onChange: (v) => { draft = v; }, onSubmit }),
);
```

### 3. Build

`bathys-plugin build` (from `@bathysphere/plugin-cli`) bundles `src/main.tsx` into one ES module,
`main.js`, and writes the package tree to `dist/`; `bathys-plugin pack` builds and then writes the
`.bpk`. If you bundle yourself, use esbuild with
`bundle: true, format: "esm", jsx: "automatic", jsxImportSource: "@bathysphere/sdk"`.

`tsconfig.json` for type checking:

```json
{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "lib": ["ES2023"],
    "types": ["@bathysphere/sdk/runtime-globals"],
    "strict": true,
    "jsx": "react-jsx",
    "jsxImportSource": "@bathysphere/sdk"
  }
}
```

Leave `"DOM"` and Node types out of `lib`/`types`: neither exists in the sandbox.
`@bathysphere/sdk/runtime-globals` types the globals the runtime does provide (`console`, timers,
`queueMicrotask`, `TextEncoder`/`TextDecoder`, `atob`/`btoa`, `structuredClone`). There is no `Intl`:
format dates and numbers with the `date` and `number` props, which the host formats.

## Choosing a look

A plugin picks how it is drawn with `look` in its manifest (SPEC §3.2). `"bathysphere"`, the default, is
everything this README shows. `"elements"` is coming: it is specified (SPEC §6.8, §6.9) but not built yet.

| | Bathysphere look (`"bathysphere"`) | Element look (`"elements"`: HTML, CSS and Steam's components) |
|---|---|---|
| Pros | Drawn the same everywhere: Steam, Home, the overlay and the web UI. The host handles controller focus, text size and themes. The smallest trees and the fastest updates. Keeps working in Home when a Steam update pauses the in-Steam points. No CSS to write or have checked. | Full control of layout and styling. Steam's real components, so it looks native. The easiest port of a Decky plugin: the same React patterns. |
| Cons | A fixed set of building blocks and less control over layout. It looks like Bathysphere, not exactly like Steam's own menus. | The exact look is only inside Steam; Home, the overlay and the web UI show a simplified version. It relies on in-Steam points and lookups of Steam's components, which a Steam update can pause. Bigger trees and slower updates (at most 4 trees a second into Steam). Its elements and CSS must pass the host's checks: nothing from the network, and only its own area. More to test across Steam builds. |

## How rendering works

- **Surface instances.** The host keeps one instance per panel and Quick Access tab, and one per
  (game-page section, game). Each has an `inst` number; several renderers (Home, the overlay, the
  phone, Steam) share one instance. The host sends `render` when an instance opens, and again (same
  `inst`) when its ctx changes, for example when the game on screen changes.
- **Context.** Your render function gets `{surface, id, inst, refresh(), ...ctx}`:
  - game-page sections: `{appid, name, isShortcut, installed}`;
  - panels and Quick Access tabs: `{appid?}`, the game page on screen, else the running game, else
    no `appid` (never Bathysphere Home itself);
  - commands get `{appid?}`, library context-menu entries `{appid, name, isShortcut, installed}`.
- **Handlers.** Handler props (`onClick`, `onChange`, `onSubmit`, `onToggle`, `onIndexChange`, and
  the `handler` of each `actions` entry) are functions. The SDK replaces them with `"h:<n>"` ids in
  the sent tree and calls the function when the host reports the event. The ids are new on every
  render; a press that raced a re-render still reaches the handler of the tree the user saw.
- **Re-rendering.** After a UI handler, a command, a menu action or a settings change, the SDK
  re-renders every open instance and modal and pushes the new trees (`autoRefresh`, on by default).
  For changes driven by timers or events, call `ctx.refresh()` (that instance) or `refresh()` (all):

  ```ts
  import { definePlugin, host, refresh, ui } from "@bathysphere/sdk";

  let battery = "?";
  host.events.on("battery.changed", ({ percent, ac }) => {
    battery = `${percent}%${ac ? " (charging)" : ""}`;
    void refresh();
  });
  ```

- `refresh()` never rejects. It resolves `false` when nothing was pushed: the instance is closed,
  or rendering failed (the error goes to the plugin log).
- **Errors.** Anything your code throws comes back to the host with the error's §5.2 code when it
  has one (a `HostError` from a `host.*` call keeps `EPERM`, `EBUSY`, …), else `EPLUGIN`, with your
  message. The host shows an error card, and the plugin keeps running.
- **Timeouts.** The host gives `render` and `activate` 5 s, `deactivate` 2 s, and handlers, commands
  and events 30 s (paused while one of your dialogs or modals is open). A render that needs longer
  returns a skeleton (`<Skeleton shape="lines" />`) and calls `ctx.refresh()` when the data is there.

### Modals and host dialogs

```tsx
const ok = await host.ui.confirm({ title: "Delete all notes?", body: "This cannot be undone.", ok: "Delete", destructive: true });

await host.ui.details({ title: "About", body: "Version 1.2", lines: ["Made by Alice"] });

const modal = await host.ui.modal.open(ctx, (m) => (
  <Panel title="Pick a profile">
    <Chips value={profile} options={profiles} onChange={(v) => { profile = v; void m.close(); }} />
  </Panel>
));
await modal.closed; // B, close(), or the parent surface closing
```

A plugin has at most one modal and one dialog open at a time (`EBUSY`), and both need an open
surface. A modal's render function is re-rendered like a surface (its handlers work the same way).

### Checking trees before sending

Before a tree is sent, the SDK checks it with the host's own rules (SPEC §6; `validateWireTree`
gives the same error code and JSON Pointer as `bathys_proto::ui::validate_tree`), so a mistake fails
your render with a precise message instead of an error card:

- the root of every surface and modal is a `panel`, and `panel` appears nowhere else; `list`
  children are list items; only `panel`, `section`, `row`, `column`, `list`, `tabs` and `card` have
  children;
- only the props in the table below; `null` and `undefined` props are left out (except
  `progress.value`, where `null` means busy);
- `key` is required on `video`, `mediaGallery`, `setting` and a `collapsible` section, and keys are
  unique within a tree;
- a `card` with `onClick`, `actions` or `details` holds no focusable nodes;
- `instructions` and `setting` name your manifest's own `contributes.instructions` and `settings`;
- at most 2,000 nodes, depth 32 (the root counts), 500 handler props (a function used on two
  buttons counts twice; `actions` count), strings of 4 KiB in UTF-8, 512 KiB per tree (960 KiB with
  `richText`), 200 distinct remote image URLs;
- image sources (`image.src`/`srcFull`, `video.poster`, gallery `thumb`/`full`/`poster`) are
  `asset("path/in/package.png")` (`.png`, `.jpg`, `.jpeg`, `.webp`), a
  `data:image/png|jpeg|webp;base64,…` URL of at most 256 KiB, or an `https://` URL (≤ 2,048 bytes, a
  public hostname, no userinfo, no port). Remote images and videos must also be on your manifest's
  `media` hosts (for example `@steam-media`), or the host draws a placeholder.

Limits written in characters count Unicode scalar values (an emoji is one), not UTF-16 units.
Lone UTF-16 surrogates (from cutting a string through an emoji) are sent as U+FFFD.

### Nodes

Every builder has a lowercase JSX tag of the same name and a capitalised component.

| Builder / tag / component | Props |
|---|---|
| `ui.panel` / `Panel` | `title?` |
| `ui.section` / `Section` | `title?`, `subtitle?`, `collapsible?`, `defaultOpen?`, `onToggle?(open)` |
| `ui.row` / `Row` | `gap?: 0..4`, `align?: start \| center \| end`, `wrap?` |
| `ui.column` / `Column` | `gap?`, `align?` |
| `ui.text` / `Text` | `text` (or children), `variant?: body \| caption \| heading \| mono \| muted`, `wrap?`, `tone?`, `focusStop?`, `date?`, `dateStyle?`, `number?`, `icon?` |
| `ui.image` / `Image` | `src`, `alt`, `width?`, `height?` (1–4,096), `srcFull?`, `fit?: contain \| cover`, `aspect?` (`"16:9"`), `size?: thumb \| inline \| hero`, `lazy?`, `zoomable?` |
| `ui.divider`, `ui.spacer` | none |
| `ui.progress` / `Progress` | `value` (0..1, or `null` for busy), `label?`, `tone?` |
| `ui.badge` / `Badge` | `text` (or children), `tone?`, `icon?` |
| `ui.button` / `Button` | `label` (or children), `icon?`, `variant?: primary \| secondary \| danger`, `disabled?`, `onClick`, `details?`, `actionLabel?`, `actions?` |
| `ui.toggle` / `Toggle` | `label`, `description?`, `value`, `disabled?`, `onChange(value)`, `details?`, `actionLabel?`, `actions?` |
| `ui.slider` / `Slider` | `label`, `min`, `max`, `step`, `value`, `valueLabel?`, `notches?`, `onChange(value)`, `details?`, `actions?` |
| `ui.select` / `Select` | `label`, `options: {value, label}[]` (1–64), `value`, `onChange(value)`, `details?`, `actionLabel?`, `actions?` |
| `ui.textField` / `TextField` | `label`, `value`, `placeholder?`, `secret?`, `onChange?(value)`, `onSubmit?(value)` |
| `ui.list` / `List` | children: list items only |
| `ui.listItem` / `ListItem` | `label` (or children), `description?`, `icon?`, `trailing?`, `onClick?`, `tone?`, `details?`, `actionLabel?`, `actions?`, `date?`, `dateStyle?`, `number?` |
| `ui.tabs` / `Tabs` | `tabs: {id, label}[]` (1–12), `value`, `onChange(id)`; children are the current tab's content |
| `ui.code` / `Code` | `text` (or children), `copy?` (default true: a host Copy button) |
| `ui.callout` / `Callout` | `text` (or children), `title?`, `tone?`, `focusStop?` |
| `ui.instructions` / `Instructions` | `id` (one of `contributes.instructions`), `steps?: number[]` |
| `ui.setting` / `Setting` | `key` (one of `settings`): the host draws that setting's control |
| `ui.video` / `Video` | `key`, `poster`, `sources: {url, type?}[]` (1–8), `title?`, `dash?`, `autoplay?: muted \| off`, `loop?` |
| `ui.richText` / `RichText` | `html` (or children; 1 B–256 KiB), `format?: html \| bbcode \| markdown`, `chunk?`, `clamp?` |
| `ui.mediaGallery` / `MediaGallery` | `key`, `items` (1–64 images or videos with unique keys), `dwellMs?`, `startIndex?`, `onIndexChange?(index)` |
| `ui.card` / `Card` | `tone?`, `onClick?`, `actionLabel?`, `actions?`, `details?`, `clampLines?`; children |
| `ui.chips` / `Chips` | `value`, `options: {value, label}[]` (1–12), `onChange(value)` |
| `ui.skeleton` / `Skeleton` | `shape: lines \| hero \| strip \| bars`, `count?: 1..12` |
| `ui.tags` / `Tags` | `items: string[]` (1–64 of 1–64 chars) |
| `ui.field` / `Field` | `label`, `value?`, `date?`, `dateStyle?`, `number?` |

- `tone` is `neutral`, `good`, `warn` or `bad`. `icon` is one of the `ICON_NAMES` (SPEC §6.7) or an
  `asset()` image.
- `details` is `{title, body, lines?}`: Y opens a host dialog with it. `actions` is
  `{secondary?: {label, handler}, options?: {label, handler}}`: X runs `secondary`, Y runs `options`
  (not together with `details`). `actionLabel` is the A legend.
- `date` is Unix seconds and `number` any number; the host formats them in the user's locale. With
  `text` (or `description` on a list item, `value` on a field) present as well, it holds `{}` once
  and the formatted value replaces it: `<Text text="Updated {}" date={ts} dateStyle="long" />`.
  (In JSX children, `{}` is an empty expression, so use the prop or `{"{}"}`.)

Every node also takes `key` (string or number), which renderers use to keep focus and a collapsible
section's open state across re-renders. In containers, strings become `text` nodes. `null`,
`undefined` and booleans are dropped, so `{cond && <Badge>New</Badge>}` works. Fragments (`<>…</>`)
and arrays are flattened.

## Host API

Every method returns a promise. On failure it rejects with a `HostError` whose `code` is one of
`EPERM` (permission not granted, layer not declared, or no recent user action), `EINVAL`, `ENOTSUP`
(not on this device), `ERATE`, `EQUOTA`, `ENET`, `ETIMEDOUT`, `EINTERNAL`, `ENOENT` (not found) or
`EBUSY` (busy, or refused for now). The wrappers check argument types first (`EINVAL`, nothing sent),
and bytes they send against the 768 KiB inline rule (`EQUOTA`, nothing sent; use `saveTo` or ranges
for more).

| Call | Permission |
|---|---|
| `host.plugin.info()`, `host.plugin.asset.read/readBytes/json(path)`, `host.settings.get()`, `host.events.on/once/subscribe` | none |
| `host.ui.refresh/confirm/details`, `host.ui.modal.open/close`, `host.system.hardware.release(knobs?)` | none |
| `host.storage.get/set/delete/keys` (JSON values) | `storage` |
| `host.secrets.get/set/delete` (strings) | `secrets` |
| `host.fs.read/readBytes(path, {offset, length})`, `write(path, data, {append})`, `append`, `list`, `delete`, `stat` (the plugin's own `files/`) | `files.plugin` |
| `host.fs.home.read/readBytes/stat(path)` (the manifest's `homeRead` paths) | `fs.home.read` |
| `host.fs.system.read/readBytes/stat(path)` (the manifest's exact `systemRead` paths) | `fs.system.read` |
| `host.toasts.show(title, body?)` | `notifications` |
| `host.net.fetch(url, init?)` (`saveTo` needs `files.plugin`) | `network` + host listed in `network` |
| `host.steam.apps.list/details/current` · `.launch` | `steam.apps.read` · `steam.apps.launch` |
| `host.steam.apps.launchOptions.get/set(appid, {vars, args})` (the manifest's `launchOptions`) | `steam.apps.launchOptions` (L2) |
| `host.steam.gamefiles.find/stat/read/readBytes/fileVersion(appid, root, …)` | `steam.gamefiles.read` |
| shortcuts in `steam.apps.list` and `details().shortcut` | `steam.shortcuts.read` |
| `host.steam.user.current()` | `steam.user.read` |
| `host.steam.artwork.set(appid, kind, path)/reset` | `steam.artwork` |
| `host.steam.call(method, ...args)`, `host.steam.store.get(store, path)` | `steam.shim` (L2) + the entry's permission |
| `host.system.info()`, `host.system.hardware.get()` | `system.info` |
| `host.system.sensors.read({gpuClocks?})` (`packageW` also needs `system.power.advanced`) | `system.sensors` |
| `host.system.tdp/gpu/gpu.powerProfile/profile/cpuBoost.get/set`, `host.system.power.conflicts()` | `system.performance` |
| `host.system.cpuGovernor/energy/boost.get/set` (leased) | `system.performance` |
| `host.system.epp/cpuLimits/socBalance/gpu.range.get/set` (leased; a hardware provider) | `system.power.advanced` |
| `host.system.fan.get/set` (leased) | `system.fan` |
| `host.system.profiles.get/set/clear` | `system.profiles` (+ each rule knob's permission) |
| `host.system.chargeLimit.get/set`, `host.system.chargeBehaviour.get/set` (leased) | `system.battery` |
| `host.display.look.set(id)/clear()` | `display.looks` |
| `host.session.env.read("session" \| "steam")` (the manifest's `envRead` names) | `session.env.read` |
| `host.systemd.user.units()` (the manifest's `userUnits`) | `systemd.user.read` |
| `host.clipboard.write(text)` (within 2 s of a press) | `clipboard.write` |
| `host.ui.openUrl(url)` (within 2 s of a press; the user confirms) | `ui.openUrl` |
| `host.ui.navigate(path)`, `host.ui.styles(sheets)` and `host.ui.ref(target, key, op, args?)` (element trees in Steam, SPEC §6.8, §6.9), `host.backend.call(method, ...args)` (manifest `backend`), `host.actions.run(id)` (a declared action the user approved) | none |

```ts
import { host, isHostError } from "@bathysphere/sdk";

try {
  const tdp = await host.system.tdp.get();
} catch (e) {
  if (isHostError(e, "ENOTSUP")) { /* no TDP control on this device */ }
}

// Launch options: only the vars and args the manifest declares; null removes a var.
const { text, managed, warnings } = await host.steam.apps.launchOptions.get(appid);
await host.steam.apps.launchOptions.set(appid, { vars: { XESS: "1", XESS_LOG: null }, args: { add: ["-dx12"] } });

// Game files: the install dir or the Proton prefix, read-only.
const { files } = await host.steam.gamefiles.find(appid, "install", ["libxess*.dll"]);
const version = await host.steam.gamefiles.fileVersion(appid, "install", files[0]!.path);
```

`host.net.fetch` works like `fetch`. The response has `status`, `ok`, case-insensitive `headers`,
`saved` (with `saveTo`), and `text()`, `json()`, `arrayBuffer()` and `bytes()`; call `clone()` to read
the body twice. The host allows only https to hosts in your manifest's `network` list (a `when` host
only while its toggle is on), methods GET, HEAD, POST, PUT, PATCH and DELETE, and at most 8 fetches
in flight. It does not follow redirects: check `headers.get("location")` and fetch again if that host
is allowed. Bodies over 768 KiB encoded need `saveTo`; read the file back in ranges.

```ts
const res = await host.net.fetch("https://api.example.com/v1/games", {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ q: "portal" }),
});
if (res.ok) console.log(await res.json());

await host.net.fetch("https://cdn.example.com/pack.zip", { saveTo: "downloads/pack.zip" });
const head = await host.fs.readBytes("downloads/pack.zip", { offset: 0, length: 4 });
```

### Hardware

Every `system.*.set` needs an open surface of the plugin (`EPERM`), allows 2 calls per second per
method (charge limit and charge behaviour: 1 per 10 s; profiles: 1/s) with one `system.*.set` call in
flight across all of them (`ERATE`), and is never clamped: a value
outside the backend's range is `EINVAL` and nothing is written. The host reads every write back; a
mismatch is `EBUSY` naming the owner. Names of levels, profiles, governors and modes are the
backend's, so take them from the `get` result. A backend that is missing is `ENOTSUP`.

The knobs `governor`, `energy`, `boost`, `epp`, `cpuLimits`, `socBalance`, `gpuRange`, `fan` and
`chargeBehaviour` are leased: a successful set (or an accepted profile rule) makes the plugin their
owner, and another plugin's set fails with `EBUSY` until the user moves the lease in Home. Release a
lease with `host.system.hardware.release()`; the host then restores the knob. The Steam-owned knobs
(TDP, GPU level and power profile, performance profile, CPU boost, charge limit) have no lease.

Some first writes need the user to confirm in Home or the overlay: the first non-default fan mode,
the first non-`auto` charge behaviour and the first charge limit below 80. The call waits; a decline
is `EPERM`, and with no Home or overlay surface of the plugin open it is `EBUSY`.

```ts
const hw = await host.system.hardware.get();
const boost = hw.knobs.find((k) => k.knob === "boost");
if (boost?.available && boost.owner !== "other") {
  const { min, max } = await host.system.boost.get();
  await host.system.boost.set({ mode: "manual", watts: Math.min(max, Math.max(min, 25)) });
}

// Rules hostd applies by itself, also while the plugin is stopped (SPEC §11.8).
await host.system.profiles.set([
  { id: "on-battery", when: { power: "battery" }, set: { energy: "power-saver", fan: "quiet" } },
  { id: "game-570", when: { app: 570, power: "ac" }, set: { boost: { mode: "manual", watts: 25 } } },
]);

host.events.on("hardware.changed", ({ knob, reason }) => {
  if (reason === "lease-ended") log.info(`${knob} is no longer ours`);
});
```

### Events

`host.events.on(name, listener)` subscribes lazily and sends the whole set the plugin wants (the
host replaces the set on every `events.subscribe`); removing the last listener of a name drops it.

| Event | Payload | Permission |
|---|---|---|
| `app.started`, `app.stopped`, `gamePage.opened` | `{appid}` | `steam.apps.read` (`gamePage.opened` also needs L2 declared) |
| `steam.apps.running` | `{appids}` | `steam.apps.read` |
| `session.resume`, `session.suspend`, `overlay.shown`, `overlay.hidden` | `{}` | none |
| `battery.changed` | `{percent, charging, ac}` | `system.info` |
| `power.ac` | `{online}` | `system.info` |
| `hardware.changed` | `{knob, reason}` (`lease-ended`, `rule`, `not-applied`, `changed`, `available`, `unavailable`, or a provider reason such as `reasserted-ac` or `reverted-temperature`) | `system.info` |

Names the host would refuse (an unknown name, a permission the manifest does not request, or
`gamePage.opened` without L2) are left out with one warning each, so one mistake does not block the
rest; the listener of a name left out never runs. `bathys-plugin validate` reports such a listener
(`events.permission-missing`), and `bathys-plugin test` runs fake-host in strict mode, where the
warning fails the test. List names in manifest `events` to have the host start a stopped plugin for
them.

### Runtime information

`runtime.manifest`, `runtime.layers`, `runtime.locale` (BCP 47, e.g. `pt-BR`) and
`runtime.steamLanguage` (Steam's own name, e.g. `brazilian`, when known); `activate` gets the same.
`declaredLayers(manifest)` and `robustness(manifest)` compute what SPEC §3.3/§3.4 compute.

`log.debug/info/warn/error` (and `console.*`) write to the plugin log, which `bathys` and Home can
show (at most 50 lines per second; lines are cut to 4 KiB).

## Testing plugins

The SDK talks only to `globalThis.__bathys`. In tests, install a fake bridge (see
`@bathysphere/fake-host`), import your plugin, and drive it with invokes such as
`render {surface, id, inst, ctx}` and `ui.event {surface, id, inst, handler, value}`. After a
`ui.event` the SDK re-renders and pushes the tree (`autoRefresh`) once the handler's reply has
gone; fake-host's `click`, `change` and `event` wait for that push (they settle) before they
resolve, so a test can read the new tree straight away.

## Licence

MIT. Plugins that use the SDK can use any licence (see `LICENSING.md` at the repository root).

<!-- SPDX-License-Identifier: MIT -->
# @bathysphere/decky

Decky frontends in [Bathysphere](../../docs/spec/SPEC.md) (SPEC §5.6). `bathys-plugin build --decky`
bundles a fork's unchanged frontend with this package: `@decky/ui`, `@decky/api`, `decky-frontend-lib` and
`react-dom` resolve to `src/index.ts` (`@decky/ui/dist/logger` to `src/logger.ts`), `react` to React 18.3.1,
`scheduler` to `src/scheduler.ts`, and the bundle's entry calls `start` (`src/loader.ts`) with the plugin's
`definePlugin` callback.

- `src/renderer.ts`: the react-reconciler 0.29.2 host config. Decky components are host types of their own
  name; after each commit the instances that changed become §6 nodes again and the tree is pushed, or element-tree
  nodes for a `render` with `format: "elements"` (§6.8), whose refs hold records of their nodes, with the renderer's
  `document` (§6.8 rule 11).
- `src/index.ts`: the stand-ins: every name the plugins of Decky's database import, the component map's host
  types, the APIs as §5.6 maps them (`backend.call`, `toasts.show`, `net.fetch`, `ui.openUrl`, `ui.navigate`
  for `Navigation`'s `Navigate`, `NavigateBack` and `CloseSideMenus`,
  `steam.call` and its registrations, Steam's older sleep and wake ones through the listed `User.*` entries,
  `ui.modal.open`), the class maps' tokens, and ENOTSUP for what Bathysphere does not provide yet.
- `src/globals.ts`: `window` (with `innerWidth` and `innerHeight`), `SP_REACT`, `SP_REACTDOM`, `DFL`, `document`,
  `Event`, `EventTarget`, `CustomEvent`,
  `localStorage` on `storage.*` (read before the plugin's modules run), `fetch` on `net.fetch`, `SteamClient`,
  `open` on `Navigation`, `navigator`'s languages, `requestAnimationFrame` on timers, a `Date` in the device's time
  zone (the runtime's latest offsets), and `Audio`, `XMLHttpRequest` and `getComputedStyle` (ENOTSUP).
- `src/intl.ts`: `Intl.DateTimeFormat`, `Intl.NumberFormat` and the `toLocale…String` methods, on `src/locales.ts`,
  which `scripts/locales.mjs` generates from Node's CLDR data with what that Node's own `Intl` makes of
  `test/intl-cases.ts` (`test/intl.json`). Regenerate both with
  `node --experimental-strip-types scripts/locales.mjs`.
- `src/loader.ts`: the invokes of §5.2: `activate`, `render` (the Quick Access tab, `gamePageSections`' components
  and routes), `ui.event`, `layout`, `surface.closed`, `backend.event`, `steam.callback`, `deactivate`.

The stand-ins are written from the names, signatures and behaviour Decky plugins rely on, never from Decky's
code.

Porting a plugin: [docs/porting-decky.md](../../docs/porting-decky.md) says what works, what falls back and what to
change, and `bathys-port-check` (`tools/port-check`) reports it for a fork.

`npm test -w @bathysphere/decky` typechecks and runs the tests against a stub of the runtime's bridge;
`packages/plugin-cli` tests `build --decky` end to end.

## License

MIT; `src/locales.ts` holds data from the Unicode CLDR (Unicode-3.0, `LICENSES/Unicode-3.0.txt`), whose notice
stays in every bundle

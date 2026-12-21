<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# @bathysphere/shim-store

The store-page bundle (SPEC §7.4): `dist/shim-store.js`, which hostd evaluates in an isolated world of a game's
Steam store page while L3 is on. It draws the `storePageSections` hostd names in `store.sections` with
`@bathysphere/renderer`, inside a closed shadow root, so the store's own scripts can neither read nor change them,
and talks to hostd only through the injection's binding, which only that world sees. No plugin code runs there.

`npm run build` writes `dist/shim-store.js` and `dist/shim-store.meta.json`; `npm test` also injects the bundle into
Chromium the way hostd does (`test/browser/store.test.ts`).

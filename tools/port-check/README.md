<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# bathys-port-check

What a Decky fork meets in Bathysphere, for its developer. [docs/porting-decky.md](../../docs/porting-decky.md)
(section 7) says how to read the report.

```sh
npx bathys-port-check <fork-dir> [--no-build] [--json]
```

It reuses what Bathysphere runs:

- `src/scan.ts` reads the fork's `src/` with TypeScript's parser: the stand-ins' `ENOTSUP` exports
  (`packages/decky/src/unsupported.ts`), globals and ref methods that throw, and `SteamClient` calls checked against
  the plugin-callable list hostd compiles in.
- `src/run.ts` runs `dist/` in `@bathysphere/fake-host` and renders each contribution once as element trees. hostd's
  own checks (bathys-proto, through plugin-cli's wasm) check the trees and stylesheets; `element-components.json`,
  shim-l3's component list and the shipped anchor packs say what is drawn as a `div`.
- `src/paint.ts` and `src/page.ts` run shim-l3's paint budget in Chromium (Playwright; `BATHYS_CHROMIUM` picks the
  browser).

`npm test -w tools/port-check` checks the test fork in `test/fixtures/fork` (one of each finding, and copies that throw
in `activate` or send too much CSS) and hostd's end-to-end Decky fork (none).

# Licensing

Bathysphere uses three licences, chosen so that the host stays copyleft (like Decky Loader)
while plugin authors can copy the SDK, template and examples into their own projects under
any licence they like.

| Path | Licence | Why |
|---|---|---|
| everything not listed below (`crates/`, `apps/`, `packages/shim`, `packages/shim-l3`, `packages/shim-store`, `tools/`, `installer/`, `store-template/`, `docs/`) | GPL-2.0-or-later (`LICENSES/GPL-2.0-or-later.txt`, also `LICENSE`) | The host. Same family as Decky Loader (GPL-2.0); "or later" keeps the option of GPL-3.0 compatibility. |
| `packages/sdk`, `packages/renderer`, `packages/plugin-cli`, `packages/fake-host`, `packages/codemod`, `packages/decky`, `schemas/`, `crates/bathys-runtime`, `crates/bathys-proto`, `tools/hw-conformance` | MIT (`LICENSES/MIT.txt`) | Code that ends up inside, or builds, third-party plugins (`packages/decky`: the React renderer and the stand-ins for Decky's APIs that forks run with). The runtime evaluates a plugin's `main.js` in the same JavaScript context as its own prelude and bridge, and bathys-proto is compiled into the runtime, so both are MIT as well. A permissive licence means a plugin's own licence is the author's choice. `tools/hw-conformance` is MIT so hardware provider authors can run and adapt it whatever their own licence. |
| `template/`, `examples/` | BSD-3-Clause (`LICENSES/BSD-3-Clause.txt`) | Same licence as Decky's plugin template, so authors can start from it freely. |
| `plugins/enhancedgv` | BSD-3-Clause (its own `LICENSE`) | The Bathysphere port of EnhancedGV keeps EnhancedGV's licence. |

Every source file starts with an SPDX line, for example `// SPDX-License-Identifier: GPL-2.0-or-later`.
A directory's `package.json` or `Cargo.toml` states the same licence.

Plugins are separate works. Running a plugin in the host, or calling the host's API from it,
does not put the plugin under the GPL: plugins talk to the host only through a message protocol
across a process and sandbox boundary, and the only code a plugin is combined with is permissive: the SDK
or `packages/decky` and React it bundles, the runtime and protocol types that run it inside the sandbox
(all MIT), and for a Python backend the Decky stand-ins (MIT), the CPython build releases ship and the
libraries it is built with (PSF License, OpenSSL's Apache-2.0, SQLite, libffi and others; their notices in the
release's `LICENSES/`).

Decky's interfaces are reimplemented from their public definitions, never from Decky's code;
the plugin template's `decky.pyi` (BSD-3-Clause) may be used with its notice.

Code adapted from EnhancedGV (BSD-3-Clause, Copyright (c) 2026, Featherwolf) is in three packages.
Each one's `NOTICE` lists what was adapted and carries EnhancedGV's licence:

- `packages/shim/NOTICE`
- `packages/shim-l3/NOTICE` (it also covers the renderer and SDK code its bundle contains)
- `packages/renderer/NOTICE` (it also covers Project Nayuki's QR Code generator, MIT,
  `src/vendor/qrcodegen.ts`)

`apps/web/NOTICE` covers the web UI, whose bundle contains `@bathysphere/renderer`; its build
writes the web UI's and the renderer's notices to `dist/app/NOTICE.txt`, which hostd serves with
the page. A release collects the notices of everything it ships in
`LICENSES/THIRD-PARTY-NOTICES.txt` (`installer/release/README.md`).

`packages/decky/src/locales.ts` holds language data from the Unicode CLDR (Unicode-3.0,
`LICENSES/Unicode-3.0.txt`); its notice stays in the plugins that bundle it.

Contributions are accepted under the licence of the directory they change, with a DCO sign-off
(see `CONTRIBUTING.md`).

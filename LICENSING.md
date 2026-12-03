# Licensing

Bathysphere uses three licences, chosen so that the host stays copyleft (like Decky Loader)
while plugin authors can copy the SDK, template and examples into their own projects under
any licence they like.

| Path | Licence | Why |
|---|---|---|
| everything not listed below (`crates/`, `apps/`, `packages/shim`, `packages/shim-l3`, `tools/`, `installer/`, `store-template/`, `docs/`) | GPL-2.0-or-later (`LICENSES/GPL-2.0-or-later.txt`, also `LICENSE`) | The host. Same family as Decky Loader (GPL-2.0); "or later" keeps the option of GPL-3.0 compatibility. |
| `packages/sdk`, `packages/renderer`, `packages/plugin-cli`, `packages/fake-host`, `packages/codemod`, `packages/decky`, `schemas/`, `crates/bathys-runtime`, `crates/bathys-proto`, `tools/hw-conformance` | MIT (`LICENSES/MIT.txt`) | Code that ends up inside, or builds, third-party plugins (`packages/decky`: the React renderer and the stand-ins for Decky's APIs that forks run with). The runtime evaluates a plugin's `main.js` in the same JavaScript context as its own prelude and bridge, and bathys-proto is compiled into the runtime, so both are MIT as well. A permissive licence means a plugin's own licence is the author's choice. `tools/hw-conformance` is MIT so hardware provider authors can run and adapt it whatever their own licence. |
| `template/`, `examples/` | BSD-3-Clause (`LICENSES/BSD-3-Clause.txt`) | Same licence as Decky's plugin template, so authors can start from it freely. |
| `plugins/enhancedgv` | BSD-3-Clause (its own `LICENSE`) | The Bathysphere version of EnhancedGV keeps EnhancedGV's licence, as every fork keeps its plugin's licence and notices. |

Every source file starts with an SPDX line, for example `// SPDX-License-Identifier: GPL-2.0-or-later`.
A directory's `package.json` or `Cargo.toml` states the same licence.

Plugins are separate works. Running a plugin in the host, or calling the host's API from it,
does not put the plugin under the GPL: plugins talk to the host only through a message protocol
across a process and sandbox boundary, and the only code a plugin is combined with is permissive: the SDK
or `packages/decky` and React it bundles, the runtime and protocol types that run it inside the sandbox
(all MIT), and for a Python backend the Decky stand-ins (MIT) and the CPython build releases ship (PSF
License, its notice in the release's `LICENSES/`).

Decky's interfaces are reimplemented from their public definitions (names, signatures, constants), never
by copying Decky's code: decky-loader is GPL-2.0, @decky/ui and @decky/api are LGPL-2.1. The plugin
template's `decky.pyi` (BSD-3-Clause) may be used with its notice.

`packages/shim-l3` contains code adapted from EnhancedGV (BSD-3-Clause, Copyright (c) 2026 Featherwolf
and contributors); its notice is kept in `packages/shim-l3/NOTICE`.

Contributions are accepted under the licence of the directory they change, with a DCO sign-off
(see `CONTRIBUTING.md`).

<!-- SPDX-License-Identifier: MIT -->
# {{name}}

{{description}}

A [Bathysphere](https://github.com/Featherwolf/bathysphere) plugin. It runs in Bathysphere's
sandbox and describes its UI as trees that Bathysphere Home, the overlay and Steam draw.

## Develop

```sh
npm install
npx bathys-plugin dev        # preview at http://127.0.0.1:5175/ (1280x800), reloads on every save
npx bathys-plugin test       # builds, then runs test/*.test.ts against @bathysphere/fake-host
npx bathys-plugin validate   # manifest, files, bundle and permissions
npx bathys-plugin pack       # {{id}}-<version>.bpk
```

In the preview, use the arrow keys, Enter (A), Escape (B), X, Y and Q/E (LB/RB), or a gamepad.

## Files

- `manifest.json`: what the plugin contributes and the permissions it asks for.
- `src/main.tsx`: the plugin, bundled into `main.js` by `bathys-plugin build`.
- `assets/`: images and data shipped in the package.
- `test/`: tests run by `bathys-plugin test` (`BATHYS_PLUGIN_DIR` is the built package).

## Install on a device

With developer mode on: `bathys install --file {{id}}-0.1.0.bpk`.

## Licence

MIT, see `LICENSE`.

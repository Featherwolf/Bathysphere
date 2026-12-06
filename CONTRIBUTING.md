# Contributing

Thanks for helping. A few rules keep the project healthy and legally clean. The platform's
non-negotiables are in [RULES.md](RULES.md).

## Developer Certificate of Origin

Every commit must be signed off (`git commit -s`), which certifies the Developer Certificate of
Origin 1.1 (https://developercertificate.org/): you wrote the change, or otherwise have the right to
submit it under the licence of the directory it touches (see `LICENSING.md`).

## AI-assisted contributions

Welcome. Code is judged by what it does, not by who or what wrote it. You are still responsible for
every line you submit: understand it, test it, and sign off on it.

## Building and testing

Prerequisites (Debian and Ubuntu package names):

- Rust from rustup. `rust-toolchain.toml` pins the toolchain (the workspace `rust-version`, 1.97)
  with rustfmt, clippy and the `wasm32-wasip1` and `x86_64-unknown-linux-musl` targets; rustup
  installs them on first use.
- Node 22 and npm.
- Python 3.11 or later, with pytest and jsonschema (`tools/compat-ci/requirements-dev.txt`).
- `pkg-config` and `libudev-dev`, for bathys-overlay.
- `clang`, `llvm` (`llvm-ar-18`), `lld` (`wasm-ld`), `wasi-libc` and `libclang-rt-18-dev-wasm32`,
  for the C code (QuickJS, libwebp) in runtime.wasm and media.wasm. `.cargo/config.toml` points
  the wasm32-wasip1 C build at them and sets `WASI_SDK=/usr`, so the build downloads no wasi-sdk.
- `musl-tools`, for the static musl builds (a release, and hostd's end-to-end tests).
- For the tests that otherwise skip with a `SKIP` line: `bubblewrap` (the sandbox's Full isolation;
  Ubuntu 24.04 also needs `sysctl kernel.apparmor_restrict_unprivileged_userns=0`), `strace` (the
  sandbox's launch-order test), `dbus`, Chromium, and `xvfb`, `xdotool`, `x11-apps`, `x11-utils` and
  `imagemagick` for bathys-overlay's Xvfb tests. The browser tests take Playwright from a global
  install (`npm install -g playwright`, `playwright install chromium`,
  `NODE_PATH="$(npm root -g)"`); hostd's and bathys-steam's CDP tests take Chromium from
  `BATHYS_TEST_CHROMIUM` and `BATHYS_CHROMIUM` (default `/opt/pw-browsers/chromium`).

Several tests use other parts' build outputs, so the order matters. `.github/workflows/ci.yml`
runs the same steps, with fmt and clippy, the cargo tests (in four parts) and the npm tests on
separate machines at once:

```sh
npm ci && npm run build --workspaces --if-present   # hostd's e2e tests bundle plugins with the SDK
npm run build-tests -w packages/shim                 # hostd's steam_cdp tests load its test page
cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm   # runtime.wasm
cargo build -p bathys-media --target wasm32-wasip1 --release                  # media.wasm
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm test --workspaces --if-present
node examples/scripts/check.mjs
python3 -m pytest tools installer/release
(cd tools/hw-conformance && cargo fmt --check && cargo test)       # its own Cargo workspace
(cd packages/plugin-cli/wasm && cargo fmt --check && cargo test)  # its own Cargo workspace
```

- runtime.wasm and media.wasm come before `cargo test`: the bathys-sandbox tests fail without
  runtime.wasm, and the media, doctor and hostd tests load media.wasm. They are built with the
  release's profiles (`installer/release/artifacts.tsv`). The tests look for both under `target/`;
  with another `CARGO_TARGET_DIR`, the crates' READMEs name the variables that point at them.
- The npm tests come after `cargo test`: fake-host, codemod, the examples check and apps/web's
  proto check use the native `bathys-runtime` and the compiled bathys-proto in `target/debug/`, and
  plugin-cli's pack test uses `bathys-catalog` (it skips without it). CI's npm part builds them
  with `cargo build -p bathys-runtime -p bathys-store` instead.

## Before you open a pull request

- The tests of what you changed pass. Every suite (`cargo test --workspace`, `npm test --workspaces`,
  `python3 -m pytest tools installer/release`) runs at the end of each wave, and CI runs the commands
  above on every pull request.
- New source files start with an SPDX licence line.
- In-Steam code (`packages/shim*`) passes `tools/compat-ci` lint: L2 code may use only the stable
  seams listed in `docs/spec/SPEC.md`; anything else lives in `packages/shim-l3`.
- Reviews follow [RULES.md](RULES.md): one reviewer per change, plus an adversarial review for the
  sandbox, broker, consent, egress, store signatures and hardware guards.

## Conduct

Be kind and assume good faith. Harassment, discrimination or personal attacks are not tolerated, and
maintainers may remove comments, commits or contributors that break this.

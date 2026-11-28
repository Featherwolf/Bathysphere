// SPDX-License-Identifier: GPL-2.0-or-later
// A test double of packages/shim-l3's bundle for hostd's CDP tests (tests/steam_cdp.rs). It keeps
// the bundle's load contract (SPEC §7.1, §7.3): the nonce, the boot object and the binding name
// are literals hostd replaces, the boot object carries the build and the data pack. On load it
// reports every point's self-test as passed; window.__l3 lets the test report again.
(() => {
  const binding = "__BATHYS_SHIM_BINDING__";
  const nonce = "__BATHYS_SHIM_NONCE__";
  const boot = "__BATHYS_L3_BOOT__";
  const page = window;
  let id = 1000;
  const send = (op, p) => page[binding](JSON.stringify({ nonce, id: ++id, op, p }));
  const report = (point, ok, reason) => {
    const p = { point, ok };
    if (reason !== undefined) p.reason = reason;
    send("l3.health", p);
  };
  page.__l3 = { boot, report, loads: (page.__l3 ? page.__l3.loads : 0) + 1 };
  for (const point of ["resolver", "gamePage", "quickAccessTab", "contextMenu", "media"]) report(point, true);
  return true;
})()

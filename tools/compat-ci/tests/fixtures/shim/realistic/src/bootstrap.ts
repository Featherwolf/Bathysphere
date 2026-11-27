// SPDX-License-Identifier: GPL-2.0-or-later
// The bundle entry: hostd replaces __BATHYS_TOKEN__ at injection time; the token stays in this closure.
import { start } from "./bridge";

(() => {
  const token = "__BATHYS_TOKEN__";
  const build = (window as any).App?.BuildID ?? null;
  const stop = start(token, build == null ? null : String(build));
  window.addEventListener("beforeunload", stop, { once: true });
  const g = globalThis as { __bathysShimLoaded?: boolean };
  g.__bathysShimLoaded = true;
})();

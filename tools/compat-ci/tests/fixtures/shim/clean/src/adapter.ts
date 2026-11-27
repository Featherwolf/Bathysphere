// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L2-adapter
// The shim's only door to SteamClient: probe typeof, check arity against the contract.
import { CONTRACT, type ContractMethod } from "./contract.generated";

export function call(key: ContractMethod, ...args: unknown[]): unknown {
  const [ns, m] = key.split(".") as [string, string];
  const sc = (globalThis as any).SteamClient;
  const f = sc?.[ns]?.[m];
  if (typeof f !== "function") throw new Error(`capability ${key} unavailable on this Steam build`);
  const a = CONTRACT.METHODS[key];
  if (a !== null && (args.length < a.min || args.length > a.max)) {
    throw new Error(`${key}: expected ${a.min}..${a.max} args, got ${args.length}`);
  }
  return f.apply(sc[ns], args);
}

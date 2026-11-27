// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L2-adapter
import { CONTRACT, type ContractMethod } from "./contract.generated";

export function call(key: ContractMethod, ...args: unknown[]): unknown {
  const [ns, m] = key.split(".") as [string, string];
  const sc = (globalThis as any).SteamClient;
  const f = sc?.[ns]?.[m];
  if (typeof f !== "function") throw new Error(`${key} unavailable on this Steam build`);
  const a = CONTRACT.METHODS[key];
  if (a && (args.length < a.min || args.length > a.max)) throw new Error(`${key}: bad arity ${args.length}`);
  return f.apply(sc[ns], args);
}

export const probeRunGame = () => typeof SteamClient.Apps.RunGame === "function";
export const probeBad = () => typeof SteamClient.Apps.NotInContract === "function";

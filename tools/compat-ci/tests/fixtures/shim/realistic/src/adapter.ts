// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L2-adapter
import { CONTRACT, type ContractMethod } from "./contract.generated";

declare global {
  interface Window { SteamClient?: Record<string, Record<string, unknown>>; }
}
type Fn = (...args: unknown[]) => unknown;

export class ContractError extends Error {
  constructor(readonly code: string, message: string) { super(message); }
}

function steam(): Record<string, Record<string, unknown>> | undefined {
  return (window as unknown as Window).SteamClient;
}

export function probe(): { ok: boolean; missing: string[]; arity: string[] } {
  const missing: string[] = [];
  for (const key of Object.keys(CONTRACT.METHODS) as ContractMethod[]) {
    const [ns, m] = key.split(".");
    if (typeof steam()?.[ns]?.[m] !== "function") missing.push(key);
  }
  return { ok: missing.length === 0, missing, arity: [] };
}

export function call(key: ContractMethod, ...args: unknown[]): unknown {
  const [ns, m] = key.split(".") as [string, string];
  const f = steam()?.[ns]?.[m] as Fn | undefined;
  if (typeof f !== "function") throw new ContractError("ENOTSUP", `${key} unavailable`);
  const a = CONTRACT.METHODS[key];
  if (a !== null && (args.length < a.min || args.length > a.max)) {
    throw new ContractError("EINVAL", `${key}: expected ${a.min}..${a.max} args, got ${args.length}`);
  }
  return f.apply(steam()![ns], args);
}

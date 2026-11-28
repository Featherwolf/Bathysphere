// SPDX-License-Identifier: MIT
/**
 * Where a converted project gets the Bathysphere packages. They are not on a public registry yet,
 * so when bathys-codemod runs from a Bathysphere source checkout the project's package.json links
 * that checkout's `packages/sdk`, `packages/fake-host` and `packages/plugin-cli` with `file:` paths
 * (relative to the project), and `npm install` works; otherwise it gets version ranges.
 */
import { readFileSync, realpathSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

export type DepsMode = "auto" | "registry" | "checkout";

export interface BathysphereSpecs {
  sdk: string;
  fakeHost: string;
  pluginCli: string;
}

/**
 * The checkout's package directories, or undefined when this package was installed from a
 * registry (it then lives under a `node_modules` directory) or a sibling is missing.
 */
export function checkoutPackages(): BathysphereSpecs | undefined {
  try {
    const here = realpathSync(join(dirname(fileURLToPath(import.meta.url)), ".."));
    if (here.split(sep).includes("node_modules")) return undefined;
    const sibling = (dir: string, name: string) => {
      const p = join(here, "..", dir);
      return (JSON.parse(readFileSync(join(p, "package.json"), "utf8")) as { name?: string }).name === name ? p : undefined;
    };
    if ((JSON.parse(readFileSync(join(here, "package.json"), "utf8")) as { name?: string }).name !== "@bathysphere/codemod") return undefined;
    const sdk = sibling("sdk", "@bathysphere/sdk");
    const fakeHost = sibling("fake-host", "@bathysphere/fake-host");
    const pluginCli = sibling("plugin-cli", "@bathysphere/plugin-cli");
    return sdk && fakeHost && pluginCli ? { sdk, fakeHost, pluginCli } : undefined;
  } catch {
    return undefined;
  }
}

/** A `file:` dependency on `target` from the project directory `from` (always with `/`). */
export function fileSpec(from: string, target: string): string {
  const rel = relative(from, target).split(sep).join("/");
  return `file:${rel.startsWith(".") ? rel : `./${rel}`}`;
}

/**
 * The package.json specs for `output`: `file:` paths to the checkout (mode `checkout`, or `auto`
 * when there is one), else `^<version>` ranges. Throws for `checkout` without a checkout.
 */
export function bathysphereSpecs(output: string, mode: DepsMode, version: string): { specs: BathysphereSpecs; deps: "checkout" | "registry" } {
  const c = mode === "registry" ? undefined : checkoutPackages();
  if (mode === "checkout" && !c) throw new Error("--deps checkout: bathys-codemod does not run from a Bathysphere source checkout");
  if (!c) return { specs: { sdk: `^${version}`, fakeHost: `^${version}`, pluginCli: `^${version}` }, deps: "registry" };
  return { specs: { sdk: fileSpec(output, c.sdk), fakeHost: fileSpec(output, c.fakeHost), pluginCli: fileSpec(output, c.pluginCli) }, deps: "checkout" };
}

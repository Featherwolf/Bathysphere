// SPDX-License-Identifier: MIT
/**
 * What a conversion finds and needs, shared by every file's transform: the constructs for the
 * report, permissions with the reasons for them, compatibility features, network and media hosts,
 * Python backend methods, icons, routes, dependencies and assets.
 */
import type { Confidence } from "./mappings.js";

export type Category =
  | "entry"
  | "ui"
  | "dom"
  | "react"
  | "backend"
  | "dialogs"
  | "navigation"
  | "steam"
  | "l3"
  | "network"
  | "browser"
  | "deps";

export const CATEGORY_TITLES: Readonly<Record<Category, string>> = {
  entry: "Plugin entry (definePlugin)",
  ui: "@decky/ui components",
  dom: "DOM elements and styling",
  react: "React",
  backend: "Python backend calls",
  dialogs: "Toasts, modals and dialogs",
  navigation: "Navigation and routes",
  steam: "Steam client",
  l3: "Steam internals (L3-only)",
  network: "Network",
  browser: "Browser APIs",
  deps: "Dependencies, icons and assets",
};

export const CATEGORY_ORDER: readonly Category[] = ["entry", "ui", "dom", "react", "backend", "dialogs", "navigation", "steam", "l3", "network", "browser", "deps"];

export interface Site {
  /** Relative to the Decky plugin directory, `/`-separated. */
  file: string;
  line: number;
}

export interface Construct extends Site {
  category: Category;
  /** What it is, e.g. `ToggleField`, `callable("add")`, `SteamClient.Apps.RunGame`. */
  name: string;
  /** What it became (or would become) in Bathysphere. */
  mapping: string;
  confidence: Confidence;
  /** Props left out, with why (UI components). */
  dropped?: Record<string, string>;
  /** Something to do by hand. */
  todo?: string;
  /** Closest Bathysphere contribution, for L3-only constructs. */
  contribution?: string;
}

export interface BackendUse {
  name: string;
  /** The TypeScript type arguments of `callable<[a: T], R>` (source text), if any. */
  argsType?: string;
  resultType?: string;
  /** decky-frontend-lib v3 `callPluginMethod`. */
  legacy: boolean;
  sites: Site[];
}

export interface RouteUse {
  path: string;
  /** The component's source text (an identifier, usually). */
  component: string;
  exact: boolean;
  site: Site;
}

export interface EntryInfo extends Site {
  name?: string;
  title?: string;
  /** Source text of `content`. */
  content?: string;
  icon?: string;
  onDismount: boolean;
  alwaysRender: boolean;
  /** decky-frontend-lib v3: the factory takes `serverApi`. */
  serverApi: boolean;
  /** titleView/title held buttons or other controls (not drawn: Bathysphere draws the title). */
  titleControls: boolean;
}

export interface StubbedDep {
  default: boolean;
  namespace: boolean;
  names: Set<string>;
}

export class Collector {
  readonly constructs: Construct[] = [];
  readonly permissions = new Map<string, Set<string>>();
  readonly features = new Set<string>();
  readonly network = new Map<string, Site[]>();
  /** Hosts found but refused by the §3.2 hostname rules (or http://), with why. */
  readonly refusedHosts = new Map<string, string>();
  readonly dynamicFetches: Site[] = [];
  /** `@steam-media` and media hostnames (images shown from remote URLs). */
  readonly media = new Map<string, Site[]>();
  /** https URL hosts mentioned anywhere (for the report). */
  readonly mentionedHosts = new Map<string, Site[]>();
  readonly backend = new Map<string, BackendUse>();
  readonly icons = new Map<string, string | undefined>();
  /** Module key -> names the runtime does not provide (stubbed in src/decky/missing.ts). */
  readonly missing = new Map<string, Set<string>>();
  readonly deps = new Map<string, string>();
  readonly stubbedDeps = new Map<string, StubbedDep>();
  readonly routes: RouteUse[] = [];
  /** Absolute source path -> package path (`assets/...`). */
  readonly assets = new Map<string, string>();
  entry: EntryInfo | undefined;
  /** Converted files: output path (relative to the output root) -> text. */
  readonly files = new Map<string, string>();
  /** Source files reachable from the entry that could not be parsed or converted. */
  readonly failures: Array<{ file: string; error: string }> = [];

  add(c: Construct): void {
    this.constructs.push(c);
  }

  permit(permission: string, reason: string): void {
    let s = this.permissions.get(permission);
    if (!s) this.permissions.set(permission, (s = new Set()));
    s.add(reason);
  }

  feature(name: string): void {
    this.features.add(name);
  }

  missingName(module: string, name: string): void {
    let s = this.missing.get(module);
    if (!s) this.missing.set(module, (s = new Set()));
    s.add(name);
  }

  backendUse(name: string, legacy: boolean, site: Site, argsType?: string, resultType?: string): BackendUse {
    const key = legacy ? `legacy:${name}` : name;
    let b = this.backend.get(key);
    if (!b) {
      b = { name, legacy, sites: [] };
      this.backend.set(key, b);
    }
    if (argsType && !b.argsType) b.argsType = argsType;
    if (resultType && !b.resultType) b.resultType = resultType;
    b.sites.push(site);
    return b;
  }

  host(map: Map<string, Site[]>, host: string, site: Site): void {
    let s = map.get(host);
    if (!s) map.set(host, (s = []));
    s.push(site);
  }
}

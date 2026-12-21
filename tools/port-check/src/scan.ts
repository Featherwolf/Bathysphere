// SPDX-License-Identifier: GPL-2.0-or-later
// The fork's frontend source, read for what Bathysphere does not provide (SPEC §5.4, §5.6, §6.8 rule 11): uses that
// throw ENOTSUP or are refused, wherever they are, drawn or not.
import { readFileSync } from "node:fs";
import { relative } from "node:path";
import ts from "typescript";
import { sourceFiles } from "@bathysphere/plugin-cli";
import { FINDS_NOTHING, UNSUPPORTED } from "../../../packages/decky/src/unsupported";

export interface Finding {
  what: string;
  why: string;
  /** `file:line`, or where in a tree or stylesheet. */
  at?: string;
}

const DECKY = new Set(["@decky/ui", "@decky/api", "decky-frontend-lib", "react-dom"]);
const ENOTSUP = "throws ENOTSUP";
/** The stand-ins' exports that do not work: those that throw and the searches of Steam that find nothing. */
const STANDINS = new Map<string, string>([
  ...UNSUPPORTED.map((n) => [n, ENOTSUP] as const),
  ...FINDS_NOTHING.map((n) => [n, "finds nothing: Steam's modules are not in the sandbox"] as const),
]);
/** Globals the sandbox leaves out or makes throw. */
const GLOBALS = new Map(Object.entries({ Intl: ENOTSUP, Audio: ENOTSUP, XMLHttpRequest: ENOTSUP, getComputedStyle: ENOTSUP, WebSocket: "not in the sandbox", appDetailsStore: "not in the sandbox" }));
/** What the stand-ins' `appStore` and `collectionStore` have (packages/decky/src/library.ts). */
const STORES = new Map(Object.entries({
  appStore: new Set(["GetAppOverviewByAppID", "GetAppOverviewByGameID", "allApps", "GetLocalizationForStoreTag", "GetVerticalCapsuleURLForApp"]),
  collectionStore: new Set(["GetCollection", "BIsHidden"]),
}));
/** Methods (called) that throw: the stand-ins' and those of refs. */
const METHODS = new Map(Object.entries({
  addGlobalComponent: ENOTSUP,
  removeGlobalComponent: ENOTSUP,
  executeInTab: ENOTSUP,
  injectCssIntoTab: ENOTSUP,
  removeCssFromTab: ENOTSUP,
  execCommand: ENOTSUP,
  getContext: `${ENOTSUP} (a canvas stays blank)`,
}));
/** Steam's older sleep and wake registrations and its artwork methods, which the stand-ins map to what the host has (§5.6). */
const MAPPED = new Set(["Apps.RegisterForAppDetails", "Apps.SetCustomArtworkForApp", "Apps.ClearCustomArtworkForApp", "System.RegisterForOnSuspendRequest", "System.RegisterForOnResumeFromSuspend"]);

/** Uses in `root`'s `src/` that throw or are refused; `callable` is the plugin-callable list (§7.2), `writes` the manifest's `steamWrites`, `permissions` its `permissions`. */
export function scan(root: string, callable: Record<string, { kind: string }>, writes: Set<string>, permissions: string[] = []): Finding[] {
  const out: Finding[] = [];
  for (const file of sourceFiles(root, ["src"])) {
    const sf = ts.createSourceFile(file, readFileSync(file, "utf8"), ts.ScriptTarget.Latest, true);
    const add = (what: string, why: string, n: ts.Node) => out.push({ what, why, at: `${relative(root, file)}:${sf.getLineAndCharacterOfPosition(n.getStart(sf)).line + 1}` });
    const spaces = new Set<string>();
    const visit = (n: ts.Node): void => {
      const p = n.parent;
      // what the stand-ins' Intl has (packages/decky/src/intl.ts)
      if (/^(?:(?:window|globalThis)\.)?Intl(?:\?)?\.(?:DateTimeFormat|NumberFormat)$/.test(ts.isPropertyAccessExpression(n) ? n.getText(sf) : "")) return;
      const called = p && (ts.isCallExpression(p) || ts.isNewExpression(p)) && p.expression === n;
      if (ts.isImportDeclaration(n) && ts.isStringLiteral(n.moduleSpecifier) && DECKY.has(n.moduleSpecifier.text)) {
        const b = n.importClause?.namedBindings;
        if (b && ts.isNamespaceImport(b)) spaces.add(b.name.text);
        else if (b) for (const s of b.elements) if (STANDINS.has((s.propertyName ?? s.name).text)) add((s.propertyName ?? s.name).text, STANDINS.get((s.propertyName ?? s.name).text)!, s);
      } else if (ts.isIdentifier(n) && GLOBALS.has(n.text) && (called || (p && ts.isPropertyAccessExpression(p) && p.expression === n))) {
        add(n.text, GLOBALS.get(n.text)!, n);
      } else if (ts.isPropertyAccessExpression(n)) {
        const name = n.name.text;
        const store = /(?:^|\.)(appStore|collectionStore)$/.exec(n.expression.getText(sf))?.[1];
        if (store) {
          if (!permissions.includes("steam.apps.read")) add(store, "not there without permission steam.apps.read", n);
          else if (!STORES.get(store)!.has(name)) add(`${store}.${name}`, `not in the stand-in's ${store}`, n);
        }
        const steam = ts.isPropertyAccessExpression(n.expression) && /(?:^|\.)SteamClient$/.test(n.expression.expression.getText(sf)) ? `${n.expression.name.text}.${name}` : undefined;
        if (ts.isIdentifier(n.expression) && /^(?:window|globalThis)$/.test(n.expression.text) && GLOBALS.has(name)) add(name, GLOBALS.get(name)!, n);
        else if (ts.isIdentifier(n.expression) && spaces.has(n.expression.text) && STANDINS.has(name)) add(name, STANDINS.get(name)!, n);
        else if (called && METHODS.has(name)) add(name, METHODS.get(name)!, n);
        else if (called && name === "click" && !(p as ts.CallExpression).arguments.length) add("click()", `${ENOTSUP} on a ref`, n);
        else if (name === "innerHTML" && p && ts.isBinaryExpression(p) && p.left === n && p.operatorToken.kind === ts.SyntaxKind.EqualsToken) add("innerHTML =", `${ENOTSUP} but on a style element`, n);
        else if (called && name === "addPatch") {
          const path = (p as ts.CallExpression).arguments[0];
          if (path && ts.isStringLiteralLike(path) && path.text !== "/library/app/:appid") add(`routerHook.addPatch("${path.text}")`, ENOTSUP, n);
        } else if (steam && !MAPPED.has(steam) && !ts.isPropertyAccessExpression(p)) {
          const entry = Object.hasOwn(callable, steam) ? callable[steam] : undefined;
          if (!entry) add(`SteamClient.${steam}`, "refused (EPERM): not on the plugin-callable list", n);
          else if (entry.kind === "write" && !writes.has(steam)) add(`SteamClient.${steam}`, "refused (EPERM) until the manifest's steamWrites lists it", n);
        }
      }
      ts.forEachChild(n, visit);
    };
    visit(sf);
  }
  return out;
}

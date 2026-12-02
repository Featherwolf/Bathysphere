// SPDX-License-Identifier: MIT
/**
 * @bathysphere/codemod: converts a Decky Loader plugin into a Bathysphere plugin skeleton and a
 * porting report.
 *
 * ```ts
 * import { convert, checkOutput } from "@bathysphere/codemod";
 * const result = await convert({ input: "my-decky-plugin", output: "my-plugin" });
 * const { results } = await checkOutput(result.output);
 * result.addCheck(results);
 * ```
 */
export { convert, listFiles, REPORT_JSON, REPORT_MD, runtimeDir } from "./convert.js";
export type { ConvertOptions, ConvertResult } from "./convert.js";
export { checkOutput, pluginCliPath, renderPanels, runPluginCli } from "./check.js";
export { bathysphereSpecs, checkoutPackages, fileSpec } from "./checkout.js";
export type { BathysphereSpecs, DepsMode } from "./checkout.js";
export type { CliRun, RenderOutcome } from "./check.js";
export { Collector, CATEGORY_ORDER, CATEGORY_TITLES } from "./collect.js";
export type { BackendUse, Category, Construct, EntryInfo, RouteUse, Site } from "./collect.js";
export { planManifest, repositoryUrl, stripControl } from "./manifest.js";
export type { FieldNote, ManifestOptions, ManifestPlan, PanelPlan } from "./manifest.js";
export {
  API_EXPORTS,
  BROWSER_GLOBALS,
  COMPONENT_RULES,
  DOM_EXPORTS,
  iconFor,
  REACT_DOM_EXPORTS,
  REACT_EXPORTS,
  REACT_TYPES,
  RUNTIME_COMPONENTS,
  steamMapping,
  UI_EXPORTS,
  UI_TYPES,
} from "./mappings.js";
export type { ComponentRule, Confidence, PropRule } from "./mappings.js";
export { projectFiles, readProject, resolveImport } from "./project.js";
export type { DeckyProject } from "./project.js";
export { analyzePython } from "./python.js";
export type { PyMethod, PythonReport } from "./python.js";
export { groupConstructs, renderJson, renderMarkdown, REPORT_SCHEMA, todos } from "./report.js";
export type { CheckResult, Group, ReportInput, Todo } from "./report.js";
export { Rewriter } from "./rewriter.js";
export { routeId, STEAM_MEDIA_HOSTS, transformFile } from "./transform.js";
export type { TransformOptions, TransformResult } from "./transform.js";

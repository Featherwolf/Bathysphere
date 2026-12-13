// SPDX-License-Identifier: MIT
/**
 * @bathysphere/plugin-cli: `bathys-plugin` and its programmatic API.
 *
 * ```ts
 * import { loadProject, analyze, buildProject, packProject, createProject, startDev, runTests } from "@bathysphere/plugin-cli";
 * const project = loadProject("my-plugin");
 * const { diagnostics } = await analyze(project);          // validate
 * const built = await buildProject(project);                // dist/
 * const packed = await packProject(project);                // <id>-<version>.bpk
 * ```
 */
export { analyze, archiveLimits, checkManifest } from "./analyze.js";
export type { Analysis, AnalyzeOptions } from "./analyze.js";
export { buildProject, prettyInput, sizeReport, writeDirAtomically } from "./build.js";
export type { BuildOptions, BuildResult, SizeReport } from "./build.js";
export { bundle, checkBundle } from "./bundle.js";
export type { BundleInput, BundleOptions, BundleResult } from "./bundle.js";
export { checkoutPackages, createProject, remoteToHttps, SOURCE_PLACEHOLDER, templateDir, TEMPLATE_VARIANTS, variantDirs } from "./create.js";
export type { CreateOptions, CreateResult, TemplateVariant } from "./create.js";
export { crc32, deflateRaw, gunzipStrict, gzip, GZIP_HEADER, inflateRaw, InflateError } from "./deflate.js";
export { startDev } from "./dev/server.js";
export type { BuildStatus, DevEvent, DevOptions, DevServer } from "./dev/server.js";
export { CliError, countLine, formatDiagnostics, hasErrors, UsageError } from "./diagnostics.js";
export type { Diagnostic, Severity } from "./diagnostics.js";
export { HOST_ALIASES, methodForHostPath } from "./hostmap.js";
export { packProject } from "./pack.js";
export type { PackOptions, PackResult } from "./pack.js";
export { permissionDiagnostics, permissionTable } from "./permcheck.js";
export type { PermissionUse } from "./permcheck.js";
export { ASSET_EXTENSIONS, caseClashes, checkStaticFiles, collectStaticFiles, ENTRY_CANDIDATES, loadProject, sniff } from "./project.js";
export type { PackageSource, Project, ProjectOptions } from "./project.js";
export { protoCheckCss, protoCheckElements, protoCheckPackage, protoTables, protoValidateManifest, protoWasmPath } from "./proto.js";
export type { ProtoDropped, ProtoIssue, ProtoResult, ProtoSummary, ProtoTables } from "./proto.js";
export { locateReview, reviewDiagnostics, reviewPermissionTable, reviewStaleness, runReview } from "./review.js";
export type { ReviewFinding, ReviewReport } from "./review.js";
export { manifestSchemaPath, schemaValidate } from "./schema.js";
export { ArchiveError, isArchivePath, packBpk, packTar, paxRecord, readBpk, readTar } from "./tar.js";
export type { Archive, TarEntry } from "./tar.js";
export { findTestFiles, runTests } from "./test-runner.js";
export type { TestOptions, TestResult } from "./test-runner.js";
export { scanUses, sourceFiles } from "./usage.js";
export type { Use } from "./usage.js";

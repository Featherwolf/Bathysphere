// SPDX-License-Identifier: MIT
/**
 * @bathysphere/fake-host: a host emulator for Bathysphere plugins (host API 1.2.0).
 *
 * `FakeHost.start({ pluginDir | bundle | entry, manifest, fixtures })` runs a plugin through the
 * native `bathys-runtime` over the §5.2 protocol (mode `native`) or in a `node:vm` sandbox with a
 * JavaScript bridge that behaves the same (mode `vm`), answers every §5.3 broker method with
 * in-memory fakes under hostd's rules, and drives the plugin like a user and a device would.
 */
export { FakeHost, SurfaceHandle, EventsApi, DialogsApi } from "./host.js";
export type { DialogRecord, ErrorCard, FakeHostOptions, LogRecord, Problem, TreePush } from "./host.js";
export { BrokerError, brokerError, ERROR_CODES, FakeHostError, InvokeError, isErrorCode } from "./errors.js";
export type { ErrorCode } from "./errors.js";
export type {
  AppFixture,
  DeviceFixtures,
  DialogScript,
  FileFixture,
  Fixtures,
  KnobFixtures,
  NetFixtures,
  NetRequest,
  NetResponse,
  NetRoute,
  Responders,
  SteamFixtures,
} from "./fixtures.js";
export { DEFAULT_APPS, DEFAULT_KNOBS } from "./fixtures.js";
export type { CallRecord, DialogRequest, MethodContext } from "./broker/index.js";
export { BrokerState, MemTree } from "./broker/index.js";
export { ManualClock, RealClock } from "./clock.js";
export type { Clock } from "./clock.js";
export { locateRuntime } from "./transport/process.js";
export type { Mode, SandboxExit } from "./transport/types.js";
export { decodeRuntimeLine, encodeHostMessage, jsonNestingDepth, ProtocolViolation, MAX_JSON_DEPTH, MAX_LINE_BYTES } from "./protocol.js";
export type { HostMessage, RuntimeMessage } from "./protocol.js";
export { normalizeParams } from "./broker/params.js";
export { isPublicIp } from "./broker/net.js";
export { applyLaunchOptions, getLaunchOptions, parse as parseLaunchOptions, quoteArg, valueAllowed } from "./launch-options.js";
export { find, findAll, handlersOf, locateHandler, textContent, walk } from "./tree.js";
export type { NodeQuery, WireNode } from "./tree.js";
export { PROTO_TABLES } from "./tables.js";
export { HOST_RELEASE_VERSION } from "./version.js";
export { HOST_INTERNAL_METHODS, HOST_INTERNAL_STORES, isHostInternalMember, memberNever, methodNever } from "./callable.js";
export { startPreview, rendererDist } from "./dev/preview.js";
export type { PreviewOptions, PreviewServer } from "./dev/preview.js";
export { deliver } from "./dev/deliver.js";

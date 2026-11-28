// SPDX-License-Identifier: MIT
/** Every in-memory method implementation, by method name. */
import type { MethodImpl } from "./broker.js";
import { dataMethods } from "./data.js";
import { netMethods } from "./net.js";
import { steamMethods } from "./steam.js";
import { systemMethods } from "./system.js";
import { uiMethods } from "./ui.js";

export const METHOD_IMPLS: Readonly<Record<string, MethodImpl>> = {
  ...dataMethods,
  ...netMethods,
  ...steamMethods,
  ...systemMethods,
  ...uiMethods,
};

export { Broker, type CallRecord, type DialogRequest, type HostServices, type MethodContext, type MethodImpl } from "./broker.js";
export { BrokerState, MemTree } from "./state.js";

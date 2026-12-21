// SPDX-License-Identifier: MIT
/** The stand-ins' exports Bathysphere does not provide yet (§5.6): each throws ENOTSUP, and `bathys-port-check` lists a plugin's uses. */
export const UNSUPPORTED = [
  "afterPatch", "beforePatch", "callOriginal", "classMap", "createModuleMapping", "createPortal", "createReactTreePatcher",
  "fakeRenderComponent", "getFocusNavController", "getGamepadNavigationTrees", "getReactRoot", "openFilePicker",
  "removeHookStubs", "replacePatch", "wrapReactType",
] as const;

/**
 * Searches of Steam's modules, classes and window (§5.6): none of them is in the sandbox, so each finds nothing and
 * returns `undefined`, as in Decky when a search misses; `bathys-port-check` lists a plugin's uses.
 */
export const FINDS_NOTHING = [
  "findClass", "findClassModule", "findModule", "findModuleByExport", "findModuleChild", "findModuleDetailsByExport",
  "findModuleExport", "findSP", "findVar",
] as const;

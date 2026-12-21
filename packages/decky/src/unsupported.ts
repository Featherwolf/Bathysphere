// SPDX-License-Identifier: MIT
/** The stand-ins' exports Bathysphere does not provide yet (§5.6): each throws ENOTSUP, and `bathys-port-check` lists a plugin's uses. */
export const UNSUPPORTED = [
  "afterPatch", "beforePatch", "callOriginal", "classMap", "createModuleMapping", "createPortal", "createReactTreePatcher",
  "fakeRenderComponent", "findSP", "getFocusNavController", "getGamepadNavigationTrees", "getReactRoot", "openFilePicker",
  "removeHookStubs", "replacePatch", "wrapReactType",
] as const;

/**
 * Searches of Steam's modules and classes (§5.6): none of them is in the sandbox, so each finds nothing and returns
 * `undefined`, as in Decky when a search misses (`findSP`, which never misses there, throws instead);
 * `bathys-port-check` lists a plugin's uses.
 */
export const FINDS_NOTHING = [
  "findClass", "findClassModule", "findModule", "findModuleByExport", "findModuleChild", "findModuleDetailsByExport",
  "findModuleExport", "findVar",
] as const;

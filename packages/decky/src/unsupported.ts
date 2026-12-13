// SPDX-License-Identifier: MIT
/** The stand-ins' exports Bathysphere does not provide yet (§5.6): each throws ENOTSUP, and `bathys-port-check` lists a plugin's uses. */
export const UNSUPPORTED = [
  "afterPatch", "beforePatch", "callOriginal", "classMap", "createModuleMapping", "createPortal", "createReactTreePatcher",
  "fakeRenderComponent", "findClass", "findClassModule", "findInReactTree", "findInTree", "findModule", "findModuleByExport",
  "findModuleChild", "findModuleDetailsByExport", "findModuleExport", "findSP", "getFocusNavController",
  "getGamepadNavigationTrees", "getReactRoot", "openFilePicker", "removeHookStubs", "replacePatch", "showContextMenu",
  "wrapReactType",
] as const;

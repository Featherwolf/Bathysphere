// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// The SteamClient methods the stand-in sends through host.steam.call (SPEC §7.2). bathys-codemod
// writes this file into each converted plugin from the plugin-callable list hostd compiles in
// (callableModule in src/callable.ts); this copy is the default for type checking.
export const CALLABLE: ReadonlySet<string> = new Set<string>(["Apps.SetAppResolutionOverride", "InstallFolder.GetInstallFolders", "Settings.GetCurrentLanguage"]);

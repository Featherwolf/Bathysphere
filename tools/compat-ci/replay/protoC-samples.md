<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# L2 contract replay

23 builds from 2025-11-26 (CLSTAMP 10265914) to 2026-11-25 (CLSTAMP 11272995), 22 transitions.
Contract: 610 SteamClient methods, 13 stores, 11 vgp events, 30 GamepadButton values (built at CLSTAMP 11272995).
L3 comparison set: 26 class-map lookups (@decky/ui 4.16.5 (52d1173) findClassModule filters + EnhancedGV AppDetailsContainer).

## Totals

| transitions | count | L2 names lost | store/vgp/GamepadButton breaks | arity flags | red transitions | L3 lookups that stopped resolving |
|---|---|---|---|---|---|---|
| webpack>webpack | 20 | 0 | 0 | 17 in 7 transitions | 7 | 0 (at most 24 resolved before) |
| webpack>vite | 1 | 0 | 0 | 0 in 0 transitions | 0 | 24 (at most 24 resolved before) |
| vite>vite | 1 | 0 | 0 | 0 in 0 transitions | 0 | 0 (at most 0 resolved before) |
| all | 22 | 0 | 0 | 17 in 7 transitions | 7 | 24 (at most 24 resolved before) |

## Transitions

| from → to | dates | CLSTAMP | kind | L2 | arity flags | L3 resolved before → after |
|---|---|---|---|---|---|---|
| f8303b0c → 72771de8 | 2025-11-26 → 2025-12-31 | 10265914 → 10339929 | webpack>webpack | RED | 2 | 24 → 24 |
| 72771de8 → 097c8890 | 2025-12-31 → 2026-01-09 | 10339929 → 10352188 | webpack>webpack | green | 0 | 24 → 24 |
| 097c8890 → 62869c37 | 2026-01-09 → 2026-01-31 | 10352188 → 10416591 | webpack>webpack | green | 0 | 24 → 24 |
| 62869c37 → 891b13a3 | 2026-01-31 → 2026-02-27 | 10416591 → 10481922 | webpack>webpack | green | 0 | 24 → 24 |
| 891b13a3 → a80ff4ad | 2026-02-27 → 2026-03-27 | 10481922 → 10557221 | webpack>webpack | RED | 1 | 24 → 24 |
| a80ff4ad → ed492d68 | 2026-03-27 → 2026-04-02 | 10557221 → 10572858 | webpack>webpack | green | 0 | 24 → 24 |
| ed492d68 → 79adf888 | 2026-04-02 → 2026-04-30 | 10572858 → 10623317 | webpack>webpack | RED | 8 | 24 → 24 |
| 79adf888 → 555d8163 | 2026-04-30 → 2026-05-30 | 10623317 → 10696456 | webpack>webpack | RED | 1 | 24 → 24 |
| 555d8163 → 9eac8a81 | 2026-05-30 → 2026-06-01 | 10696456 → 10699890 | webpack>webpack | green | 0 | 24 → 24 |
| 9eac8a81 → 34571aa4 | 2026-06-01 → 2026-06-26 | 10699890 → 10776939 | webpack>webpack | green | 0 | 24 → 24 |
| 34571aa4 → 7f18fd1a | 2026-06-26 → 2026-07-29 | 10776939 → 10864582 | webpack>webpack | RED | 1 | 24 → 24 |
| 7f18fd1a → ccc6860d | 2026-07-29 → 2026-08-06 | 10864582 → 10887002 | webpack>webpack | RED | 2 | 24 → 24 |
| ccc6860d → 2bf6479c | 2026-08-06 → 2026-08-31 | 10887002 → 10952648 | webpack>webpack | green | 0 | 24 → 24 |
| 2bf6479c → 82f6831a | 2026-08-31 → 2026-09-27 | 10952648 → 11042841 | webpack>webpack | RED | 2 | 24 → 24 |
| 82f6831a → d0fa0890 | 2026-09-27 → 2026-09-30 | 11042841 → 11056303 | webpack>webpack | green | 0 | 24 → 24 |
| d0fa0890 → 3dd6737b | 2026-09-30 → 2026-10-02 | 11056303 → 11070472 | webpack>webpack | green | 0 | 24 → 24 |
| 3dd6737b → 16135065 | 2026-10-02 → 2026-10-29 | 11070472 → 11182608 | webpack>webpack | green | 0 | 24 → 24 |
| 16135065 → 9ef4b790 | 2026-10-29 → 2026-11-03 | 11182608 → 11201321 | webpack>webpack | green | 0 | 24 → 24 |
| 9ef4b790 → 9ca4ae3e | 2026-11-03 → 2026-11-10 | 11201321 → 11221496 | webpack>webpack | green | 0 | 24 → 24 |
| 9ca4ae3e → 7857b7d4 | 2026-11-10 → 2026-11-12 | 11221496 → 11229305 | webpack>webpack | green | 0 | 24 → 24 |
| 7857b7d4 → a1743f64 | 2026-11-12 → 2026-11-19 | 11229305 → 11255874 | webpack>vite | green | 0 | 24 → 0 |
| a1743f64 → eadba96c | 2026-11-19 → 2026-11-25 | 11255874 → 11272995 | vite>vite | green | 0 | 0 → 0 |

## Details

### f8303b0c → 72771de8 (2025-12-31, CLSTAMP 10339929)
- arity `Apps.ScanForInstalledNonSteamApps`: [0] → [1]
- arity `ServerBrowser.CreateServerGameInfoDialog`: [4] → [5]

### 891b13a3 → a80ff4ad (2026-03-27, CLSTAMP 10557221)
- arity `Window.MoveToLocation`: [1, 2] → [1, 2, 3]

### ed492d68 → 79adf888 (2026-04-30, CLSTAMP 10623317)
- arity `Downloads.EnableAllDownloads`: [1] → [2]
- arity `Downloads.PauseAppUpdate`: [1] → [2]
- arity `Downloads.QueueAppUpdate`: [1] → [2]
- arity `Downloads.RemoveFromDownloadList`: [1] → [2]
- arity `Downloads.ResumeAppUpdate`: [1] → [2]
- arity `Downloads.SetQueueIndex`: [2] → [3]
- arity `Downloads.SuspendDownloadThrottling`: [1] → [2]
- arity `Downloads.SuspendLanPeerContent`: [1] → [2]

### 79adf888 → 555d8163 (2026-05-30, CLSTAMP 10696456)
- arity `Input.TriggerHapticPulse`: [3] → [4]

### 34571aa4 → 7f18fd1a (2026-07-29, CLSTAMP 10864582)
- arity `Auth.StartSignInFromCache`: [2] → [1]

### 7f18fd1a → ccc6860d (2026-08-06, CLSTAMP 10887002)
- arity `Input.ClearSelectedConfigForApp`: [2] → [3]
- arity `Input.SaveEditingControllerConfiguration`: [2] → [3]

### 2bf6479c → 82f6831a (2026-09-27, CLSTAMP 11042841)
- arity `Installs.OpenInstallWizard`: [1] → [2]
- arity `Installs.OpenUninstallWizard`: [2] → [3]
- no longer called directly (arity unverifiable): User.ForceShutdown

### 7857b7d4 → a1743f64 (2026-11-19, CLSTAMP 11255874)
- L3 lookups that stopped resolving (24): `EnhancedGV basicAppDetailsSectionStylerClasses.AppDetailsContainer`; `findClassModule((m) => m.AchievementListItemBase && !m.Page)`; `findClassModule((m) => m.AchievementListItemBase && m.Page)`; `findClassModule((m) => m.AppDetailsRoot)`; `findClassModule((m) => m.BasicContextMenuModal)`; `findClassModule((m) => m.BasicUiRoot)`; `findClassModule((m) => m.BatteryPercentageLabel && m.PanelSection && !m['vr-dashboard-bar-height'] && !m.QuickAccessMenu && !m.QuickAccess && !m.PerfProfileInfo)`; `findClassModule((m) => m.FocusRingRoot)`; `findClassModule((m) => m.GamepadDialogContent && !m.BindingButtons)`; `findClassModule((m) => m.GamepadLibrary)`; `findClassModule((m) => m.GamepadTabbedPage)`; `findClassModule((m) => m.HeaderLoaded)`; `findClassModule((m) => m.LongTitles && m.GreyBackground)`; `findClassModule((m) => m.MainBrowserContainer)`; `findClassModule((m) => m.OOBEUpdateStatusContainer)`; `findClassModule((m) => m.PlayBarDetailLabel)`; `findClassModule((m) => m.PlayButtonContainer)`; `findClassModule((m) => m.QuickAccessFooter)`; `findClassModule((m) => m.ScrollPanel)`; `findClassModule((m) => m.SearchAndTitleContainer)`; `findClassModule((m) => m.SliderControlPanelGroup)`; `findClassModule((m) => m.SpinnerLoaderContainer)`; `findClassModule((m) => m.Title && m.QuickAccessMenu)`; `findClassModule((m) => m.TopCapsule)`

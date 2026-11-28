<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# L2 contract replay

Every consecutive pair of the 114 builds whose JS is in the research clone (13 of the 127 builds in the year, all between 2026-09-01 and 2026-11-07, were not fetched there and are skipped): `replay --all --no-l3 --offline --skip-unavailable`. Arity only; the L3 comparison is in protoC-samples.md.

114 builds from 2025-11-26 (CLSTAMP 10265914) to 2026-11-25 (CLSTAMP 11272995), 113 transitions.
Contract: 610 SteamClient methods, 13 stores, 11 vgp events, 30 GamepadButton values (built at CLSTAMP 11272995).

## Totals

| transitions | count | L2 names lost | store/vgp/GamepadButton breaks | arity flags | red transitions | L3 lookups that stopped resolving |
|---|---|---|---|---|---|---|
| webpack>webpack | 111 | 0 | 0 | 17 in 7 transitions | 7 | n/a |
| webpack>vite | 1 | 0 | 0 | 0 in 0 transitions | 0 | n/a |
| vite>vite | 1 | 0 | 0 | 0 in 0 transitions | 0 | n/a |
| all | 113 | 0 | 0 | 17 in 7 transitions | 7 | n/a |

## Transitions

| from → to | dates | CLSTAMP | kind | L2 | arity flags | L3 resolved before → after |
|---|---|---|---|---|---|---|
| f8303b0c → 5735497c | 2025-11-26 → 2025-11-29 | 10265914 → 10272347 | webpack>webpack | green | 0 | n/a |
| 5735497c → 5667ba9d | 2025-11-29 → 2025-12-02 | 10272347 → 10275519 | webpack>webpack | green | 0 | n/a |
| 5667ba9d → 2c399631 | 2025-12-02 → 2025-12-03 | 10275519 → 10280331 | webpack>webpack | green | 0 | n/a |
| 2c399631 → c47a57f7 | 2025-12-03 → 2025-12-05 | 10280331 → 10288224 | webpack>webpack | green | 0 | n/a |
| c47a57f7 → e20fa3d3 | 2025-12-05 → 2025-12-16 | 10288224 → 10321015 | webpack>webpack | RED | 2 | n/a |
| e20fa3d3 → 116341cf | 2025-12-16 → 2025-12-17 | 10321015 → 10322314 | webpack>webpack | green | 0 | n/a |
| 116341cf → c0519982 | 2025-12-17 → 2025-12-18 | 10322314 → 10328877 | webpack>webpack | green | 0 | n/a |
| c0519982 → b3dedbfd | 2025-12-18 → 2025-12-19 | 10328877 → 10331538 | webpack>webpack | green | 0 | n/a |
| b3dedbfd → f4ede9ba | 2025-12-19 → 2025-12-20 | 10331538 → 10332729 | webpack>webpack | green | 0 | n/a |
| f4ede9ba → c99ddfa0 | 2025-12-20 → 2025-12-25 | 10332729 → 10335774 | webpack>webpack | green | 0 | n/a |
| c99ddfa0 → 72771de8 | 2025-12-25 → 2025-12-31 | 10335774 → 10339929 | webpack>webpack | green | 0 | n/a |
| 72771de8 → 097c8890 | 2025-12-31 → 2026-01-09 | 10339929 → 10352188 | webpack>webpack | green | 0 | n/a |
| 097c8890 → 6420b76f | 2026-01-09 → 2026-01-15 | 10352188 → 10367629 | webpack>webpack | green | 0 | n/a |
| 6420b76f → 142f142f | 2026-01-15 → 2026-01-16 | 10367629 → 10370054 | webpack>webpack | green | 0 | n/a |
| 142f142f → 3ae74d02 | 2026-01-16 → 2026-01-17 | 10370054 → 10374260 | webpack>webpack | green | 0 | n/a |
| 3ae74d02 → dd480b19 | 2026-01-17 → 2026-01-20 | 10374260 → 10375301 | webpack>webpack | green | 0 | n/a |
| dd480b19 → 2f101dc7 | 2026-01-20 → 2026-01-21 | 10375301 → 10379850 | webpack>webpack | green | 0 | n/a |
| 2f101dc7 → fda6a2a7 | 2026-01-21 → 2026-01-21 | 10379850 → 10385587 | webpack>webpack | green | 0 | n/a |
| fda6a2a7 → 0f051e70 | 2026-01-21 → 2026-01-27 | 10385587 → 10397577 | webpack>webpack | green | 0 | n/a |
| 0f051e70 → 62869c37 | 2026-01-27 → 2026-01-31 | 10397577 → 10416591 | webpack>webpack | green | 0 | n/a |
| 62869c37 → 4550fd66 | 2026-01-31 → 2026-02-06 | 10416591 → 10428675 | webpack>webpack | green | 0 | n/a |
| 4550fd66 → c534c249 | 2026-02-06 → 2026-02-11 | 10428675 → 10442474 | webpack>webpack | green | 0 | n/a |
| c534c249 → f60c5a5a | 2026-02-11 → 2026-02-13 | 10442474 → 10448825 | webpack>webpack | green | 0 | n/a |
| f60c5a5a → 5ad15964 | 2026-02-13 → 2026-02-14 | 10448825 → 10450452 | webpack>webpack | green | 0 | n/a |
| 5ad15964 → 19ba27e5 | 2026-02-14 → 2026-02-25 | 10450452 → 10473630 | webpack>webpack | green | 0 | n/a |
| 19ba27e5 → 891b13a3 | 2026-02-25 → 2026-02-27 | 10473630 → 10481922 | webpack>webpack | green | 0 | n/a |
| 891b13a3 → 6134769c | 2026-02-27 → 2026-03-03 | 10481922 → 10483172 | webpack>webpack | green | 0 | n/a |
| 6134769c → 92176784 | 2026-03-03 → 2026-03-05 | 10483172 → 10496599 | webpack>webpack | green | 0 | n/a |
| 92176784 → e399d6ff | 2026-03-05 → 2026-03-07 | 10496599 → 10505001 | webpack>webpack | green | 0 | n/a |
| e399d6ff → 4e8a88ed | 2026-03-07 → 2026-03-10 | 10505001 → 10508970 | webpack>webpack | green | 0 | n/a |
| 4e8a88ed → 60a1d5df | 2026-03-10 → 2026-03-10 | 10508970 → 10511022 | webpack>webpack | green | 0 | n/a |
| 60a1d5df → 3f1e9aae | 2026-03-10 → 2026-03-11 | 10511022 → 10515066 | webpack>webpack | green | 0 | n/a |
| 3f1e9aae → ddf1a78a | 2026-03-11 → 2026-03-13 | 10515066 → 10520954 | webpack>webpack | green | 0 | n/a |
| ddf1a78a → cc9a259a | 2026-03-13 → 2026-03-20 | 10520954 → 10538461 | webpack>webpack | RED | 1 | n/a |
| cc9a259a → 29f8d5c9 | 2026-03-20 → 2026-03-24 | 10538461 → 10546225 | webpack>webpack | green | 0 | n/a |
| 29f8d5c9 → 7a3f765c | 2026-03-24 → 2026-03-26 | 10546225 → 10554822 | webpack>webpack | green | 0 | n/a |
| 7a3f765c → a80ff4ad | 2026-03-26 → 2026-03-27 | 10554822 → 10557221 | webpack>webpack | green | 0 | n/a |
| a80ff4ad → ed492d68 | 2026-03-27 → 2026-04-02 | 10557221 → 10572858 | webpack>webpack | green | 0 | n/a |
| ed492d68 → e7812d38 | 2026-04-02 → 2026-04-03 | 10572858 → 10576194 | webpack>webpack | RED | 8 | n/a |
| e7812d38 → 085dc629 | 2026-04-03 → 2026-04-07 | 10576194 → 10580514 | webpack>webpack | green | 0 | n/a |
| 085dc629 → 0b5a0a37 | 2026-04-07 → 2026-04-08 | 10580514 → 10582820 | webpack>webpack | green | 0 | n/a |
| 0b5a0a37 → a132d27c | 2026-04-08 → 2026-04-09 | 10582820 → 10585181 | webpack>webpack | green | 0 | n/a |
| a132d27c → dd662a80 | 2026-04-09 → 2026-04-11 | 10585181 → 10588915 | webpack>webpack | green | 0 | n/a |
| dd662a80 → 3d319914 | 2026-04-11 → 2026-04-17 | 10588915 → 10596293 | webpack>webpack | green | 0 | n/a |
| 3d319914 → 7306d3fb | 2026-04-17 → 2026-04-21 | 10596293 → 10599777 | webpack>webpack | green | 0 | n/a |
| 7306d3fb → 6f373081 | 2026-04-21 → 2026-04-21 | 10599777 → 10604413 | webpack>webpack | green | 0 | n/a |
| 6f373081 → d0def659 | 2026-04-21 → 2026-04-25 | 10604413 → 10613780 | webpack>webpack | green | 0 | n/a |
| d0def659 → 03583799 | 2026-04-25 → 2026-04-28 | 10613780 → 10618182 | webpack>webpack | green | 0 | n/a |
| 03583799 → b9766fad | 2026-04-28 → 2026-04-28 | 10618182 → 10620104 | webpack>webpack | green | 0 | n/a |
| b9766fad → 79adf888 | 2026-04-28 → 2026-04-30 | 10620104 → 10623317 | webpack>webpack | green | 0 | n/a |
| 79adf888 → 0422e110 | 2026-04-30 → 2026-05-01 | 10623317 → 10626862 | webpack>webpack | green | 0 | n/a |
| 0422e110 → ba414b25 | 2026-05-01 → 2026-05-02 | 10626862 → 10630932 | webpack>webpack | green | 0 | n/a |
| ba414b25 → 3f87fb90 | 2026-05-02 → 2026-05-04 | 10630932 → 10632637 | webpack>webpack | green | 0 | n/a |
| 3f87fb90 → 317206c1 | 2026-05-04 → 2026-05-07 | 10632637 → 10639469 | webpack>webpack | green | 0 | n/a |
| 317206c1 → 845da3c7 | 2026-05-07 → 2026-05-08 | 10639469 → 10643595 | webpack>webpack | green | 0 | n/a |
| 845da3c7 → e13adfc5 | 2026-05-08 → 2026-05-09 | 10643595 → 10644581 | webpack>webpack | green | 0 | n/a |
| e13adfc5 → 6d4360f3 | 2026-05-09 → 2026-05-12 | 10644581 → 10648358 | webpack>webpack | green | 0 | n/a |
| 6d4360f3 → bd361a0d | 2026-05-12 → 2026-05-13 | 10648358 → 10653520 | webpack>webpack | green | 0 | n/a |
| bd361a0d → 021f13db | 2026-05-13 → 2026-05-15 | 10653520 → 10658227 | webpack>webpack | green | 0 | n/a |
| 021f13db → 332904bc | 2026-05-15 → 2026-05-19 | 10658227 → 10666857 | webpack>webpack | RED | 1 | n/a |
| 332904bc → 58be7d75 | 2026-05-19 → 2026-05-21 | 10666857 → 10673661 | webpack>webpack | green | 0 | n/a |
| 58be7d75 → ea5980e5 | 2026-05-21 → 2026-05-22 | 10673661 → 10679237 | webpack>webpack | green | 0 | n/a |
| ea5980e5 → 51e262b9 | 2026-05-22 → 2026-05-27 | 10679237 → 10685090 | webpack>webpack | green | 0 | n/a |
| 51e262b9 → ce1401b7 | 2026-05-27 → 2026-05-27 | 10685090 → 10688737 | webpack>webpack | green | 0 | n/a |
| ce1401b7 → 01bf1e6b | 2026-05-27 → 2026-05-29 | 10688737 → 10693665 | webpack>webpack | green | 0 | n/a |
| 01bf1e6b → 555d8163 | 2026-05-29 → 2026-05-30 | 10693665 → 10696456 | webpack>webpack | green | 0 | n/a |
| 555d8163 → 9eac8a81 | 2026-05-30 → 2026-06-01 | 10696456 → 10699890 | webpack>webpack | green | 0 | n/a |
| 9eac8a81 → 44f37550 | 2026-06-01 → 2026-06-05 | 10699890 → 10710793 | webpack>webpack | green | 0 | n/a |
| 44f37550 → 53132b27 | 2026-06-05 → 2026-06-06 | 10710793 → 10716098 | webpack>webpack | green | 0 | n/a |
| 53132b27 → b850a669 | 2026-06-06 → 2026-06-09 | 10716098 → 10718869 | webpack>webpack | green | 0 | n/a |
| b850a669 → 24407eba | 2026-06-09 → 2026-06-11 | 10718869 → 10727820 | webpack>webpack | green | 0 | n/a |
| 24407eba → dd604cc7 | 2026-06-11 → 2026-06-12 | 10727820 → 10735059 | webpack>webpack | green | 0 | n/a |
| dd604cc7 → d8c88a28 | 2026-06-12 → 2026-06-19 | 10735059 → 10757734 | webpack>webpack | green | 0 | n/a |
| d8c88a28 → 53f7c565 | 2026-06-19 → 2026-06-23 | 10757734 → 10765843 | webpack>webpack | green | 0 | n/a |
| 53f7c565 → 8dadd688 | 2026-06-23 → 2026-06-25 | 10765843 → 10771855 | webpack>webpack | green | 0 | n/a |
| 8dadd688 → 34571aa4 | 2026-06-25 → 2026-06-26 | 10771855 → 10776939 | webpack>webpack | green | 0 | n/a |
| 34571aa4 → e55ec259 | 2026-06-26 → 2026-07-02 | 10776939 → 10792670 | webpack>webpack | green | 0 | n/a |
| e55ec259 → 17c15d16 | 2026-07-02 → 2026-07-02 | 10792670 → 10795000 | webpack>webpack | green | 0 | n/a |
| 17c15d16 → aa5cf61a | 2026-07-02 → 2026-07-07 | 10795000 → 10798853 | webpack>webpack | green | 0 | n/a |
| aa5cf61a → 8ee99c97 | 2026-07-07 → 2026-07-09 | 10798853 → 10809994 | webpack>webpack | green | 0 | n/a |
| 8ee99c97 → 292afdbd | 2026-07-09 → 2026-07-10 | 10809994 → 10815360 | webpack>webpack | green | 0 | n/a |
| 292afdbd → 92ed31fd | 2026-07-10 → 2026-07-14 | 10815360 → 10820650 | webpack>webpack | green | 0 | n/a |
| 92ed31fd → 873b890b | 2026-07-14 → 2026-07-15 | 10820650 → 10825840 | webpack>webpack | green | 0 | n/a |
| 873b890b → a008171c | 2026-07-15 → 2026-07-21 | 10825840 → 10837459 | webpack>webpack | green | 0 | n/a |
| a008171c → 385fcd8b | 2026-07-21 → 2026-07-21 | 10837459 → 10840511 | webpack>webpack | green | 0 | n/a |
| 385fcd8b → 2cd20e8c | 2026-07-21 → 2026-07-24 | 10840511 → 10852122 | webpack>webpack | RED | 1 | n/a |
| 2cd20e8c → 7f18fd1a | 2026-07-24 → 2026-07-29 | 10852122 → 10864582 | webpack>webpack | green | 0 | n/a |
| 7f18fd1a → ccc6860d | 2026-07-29 → 2026-08-06 | 10864582 → 10887002 | webpack>webpack | RED | 2 | n/a |
| ccc6860d → 71184c2f | 2026-08-06 → 2026-08-07 | 10887002 → 10888341 | webpack>webpack | green | 0 | n/a |
| 71184c2f → 52f0aa0f | 2026-08-07 → 2026-08-12 | 10888341 → 10902039 | webpack>webpack | green | 0 | n/a |
| 52f0aa0f → 85337b02 | 2026-08-12 → 2026-08-13 | 10902039 → 10908584 | webpack>webpack | green | 0 | n/a |
| 85337b02 → 263a8f34 | 2026-08-13 → 2026-08-19 | 10908584 → 10921138 | webpack>webpack | green | 0 | n/a |
| 263a8f34 → 4440557e | 2026-08-19 → 2026-08-27 | 10921138 → 10938119 | webpack>webpack | green | 0 | n/a |
| 4440557e → 2bf6479c | 2026-08-27 → 2026-08-31 | 10938119 → 10952648 | webpack>webpack | green | 0 | n/a |
| 2bf6479c → 82f6831a | 2026-08-31 → 2026-09-27 | 10952648 → 11042841 | webpack>webpack | RED | 2 | n/a |
| 82f6831a → d0fa0890 | 2026-09-27 → 2026-09-30 | 11042841 → 11056303 | webpack>webpack | green | 0 | n/a |
| d0fa0890 → 3dd6737b | 2026-09-30 → 2026-10-02 | 11056303 → 11070472 | webpack>webpack | green | 0 | n/a |
| 3dd6737b → 641b4e0b | 2026-10-02 → 2026-10-06 | 11070472 → 11085805 | webpack>webpack | green | 0 | n/a |
| 641b4e0b → a49f7860 | 2026-10-06 → 2026-10-08 | 11085805 → 11101041 | webpack>webpack | green | 0 | n/a |
| a49f7860 → a3f88941 | 2026-10-08 → 2026-10-10 | 11101041 → 11113017 | webpack>webpack | green | 0 | n/a |
| a3f88941 → 8e29d23f | 2026-10-10 → 2026-10-11 | 11113017 → 11115265 | webpack>webpack | green | 0 | n/a |
| 8e29d23f → 488db2da | 2026-10-11 → 2026-10-13 | 11115265 → 11118705 | webpack>webpack | green | 0 | n/a |
| 488db2da → d27073ee | 2026-10-13 → 2026-10-13 | 11118705 → 11123049 | webpack>webpack | green | 0 | n/a |
| d27073ee → a8aa6f6b | 2026-10-13 → 2026-10-16 | 11123049 → 11127589 | webpack>webpack | green | 0 | n/a |
| a8aa6f6b → 6b7154d1 | 2026-10-16 → 2026-10-17 | 11127589 → 11140839 | webpack>webpack | green | 0 | n/a |
| 6b7154d1 → 3ee5e72b | 2026-10-17 → 2026-10-22 | 11140839 → 11157609 | webpack>webpack | green | 0 | n/a |
| 3ee5e72b → 16135065 | 2026-10-22 → 2026-10-29 | 11157609 → 11182608 | webpack>webpack | green | 0 | n/a |
| 16135065 → 9ef4b790 | 2026-10-29 → 2026-11-03 | 11182608 → 11201321 | webpack>webpack | green | 0 | n/a |
| 9ef4b790 → c7c35348 | 2026-11-03 → 2026-11-07 | 11201321 → 11217542 | webpack>webpack | green | 0 | n/a |
| c7c35348 → 9ca4ae3e | 2026-11-07 → 2026-11-10 | 11217542 → 11221496 | webpack>webpack | green | 0 | n/a |
| 9ca4ae3e → 7857b7d4 | 2026-11-10 → 2026-11-12 | 11221496 → 11229305 | webpack>webpack | green | 0 | n/a |
| 7857b7d4 → a1743f64 | 2026-11-12 → 2026-11-19 | 11229305 → 11255874 | webpack>vite | green | 0 | n/a |
| a1743f64 → eadba96c | 2026-11-19 → 2026-11-25 | 11255874 → 11272995 | vite>vite | green | 0 | n/a |

## Details

### c47a57f7 → e20fa3d3 (2025-12-16, CLSTAMP 10321015)
- arity `Apps.ScanForInstalledNonSteamApps`: [0] → [1]
- arity `ServerBrowser.CreateServerGameInfoDialog`: [4] → [5]

### ddf1a78a → cc9a259a (2026-03-20, CLSTAMP 10538461)
- arity `Window.MoveToLocation`: [1, 2] → [1, 2, 3]

### ed492d68 → e7812d38 (2026-04-03, CLSTAMP 10576194)
- arity `Downloads.EnableAllDownloads`: [1] → [2]
- arity `Downloads.PauseAppUpdate`: [1] → [2]
- arity `Downloads.QueueAppUpdate`: [1] → [2]
- arity `Downloads.RemoveFromDownloadList`: [1] → [2]
- arity `Downloads.ResumeAppUpdate`: [1] → [2]
- arity `Downloads.SetQueueIndex`: [2] → [3]
- arity `Downloads.SuspendDownloadThrottling`: [1] → [2]
- arity `Downloads.SuspendLanPeerContent`: [1] → [2]

### 021f13db → 332904bc (2026-05-19, CLSTAMP 10666857)
- arity `Input.TriggerHapticPulse`: [3] → [4]

### 385fcd8b → 2cd20e8c (2026-07-24, CLSTAMP 10852122)
- arity `Auth.StartSignInFromCache`: [2] → [1]

### 7f18fd1a → ccc6860d (2026-08-06, CLSTAMP 10887002)
- arity `Input.ClearSelectedConfigForApp`: [2] → [3]
- arity `Input.SaveEditingControllerConfiguration`: [2] → [3]

### 2bf6479c → 82f6831a (2026-09-27, CLSTAMP 11042841)
- arity `Installs.OpenInstallWizard`: [1] → [2]
- arity `Installs.OpenUninstallWizard`: [2] → [3]
- no longer called directly (arity unverifiable): User.ForceShutdown

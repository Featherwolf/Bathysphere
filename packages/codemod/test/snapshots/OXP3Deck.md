# Porting report: OXP3Deck

Converted from the Decky Loader plugin in `OXP3Deck` by bathys-codemod 0.1.0, for Bathysphere host API 1.1.0 (SPEC v1.1). The converted project builds; it is a skeleton to port from, not a finished port.

## Summary

| | |
|---|---|
| Decky API | @decky/api + @decky/ui (v4) |
| Frontend files converted | 59 |
| Constructs found | 524: 268 high, 105 medium, 78 low, 73 none |
| Python backend | 62 methods in main.py's class Plugin, 62 called from the frontend; plugin.json flags: `root` |
| Permissions | `notifications`, `steam.apps.read`, `storage` |
| Panels | `main`, `oxp3deck` (route /oxp3deck) |
| Robustness label | "Runs outside Steam" (declared layers: l0, l1) |
| TODO items | 74 |

Confidence: **high**: the same behaviour in Bathysphere; **medium**: works, with the differences noted; **low**: an approximation, review it; **none**: no equivalent, port it by hand.

## How the port works

- `src/main.tsx` is the Bathysphere plugin (SPEC §5.2): `activate` runs the Decky `definePlugin()` callback once, the panel `main` draws Decky's Quick Access `content`, each Decky route becomes a panel of its own, `deactivate` calls `onDismount`.
- `src/ported/` is the Decky frontend, converted in place: @decky/ui components that have a Bathysphere node were rewritten to it (`B.Section`, `B.Toggle`, …, with `B` the SDK), `toaster.toast` became `host.toasts.show`, `fetch` and `fetchNoCors` became `host.net.fetch`, `showModal(<ConfirmModal>)` became `host.ui.confirm`, Python calls became stubs. Each file keeps `// @ts-nocheck` until it is ported.
- `src/decky/` is the compatibility runtime that keeps the rest running: a small React-like renderer (elements render top-down on every change; `useState`, `useEffect`, context and class components work per component position, and every state change re-renders the whole surface), stand-ins for the remaining @decky/ui components and @decky/api, and for `SteamClient`, `window`, `document` and `localStorage`. Trees it builds are checked with the host's own rules (the SDK's `validateWireTree`) and repaired where they break them, with a line in the plugin log.
- Plugin code never runs inside Steam in Bathysphere (SPEC §0). What Decky did by patching Steam's pages becomes a contribution the host draws (a game-page section, a Quick Access tab, a library context-menu entry), and the Python backend becomes TypeScript in the sandbox, user-run instructions, or a hardware provider.

## Manifest

| Field | Value | From | Confidence |
|---|---|---|---|
| id | io.github.featherwolf.oxp3deck | plugin.json author and name | low |
| name | OXP3Deck | plugin.json name | high |
| version | 0.6.0 | package.json version | high |
| description | oxp3-tool's fixes and xess-xmx-linux (XeSS on the XMX cores) for the ONEXPLAYER 3, installed, configured and updated from one Quick Access panel. | plugin.json publish.description | high |
| authors | Featherwolf | plugin.json author | high |
| license | MIT | package.json license | high |
| categories | onexplayer, oxp3, intel, xess | plugin.json publish.tags | medium |
| icon | (none) | no icon or logo image under assets/ (Decky's icon is a React element) | none |
| permissions: notifications | notifications | toaster.toast → host.toasts.show | high |
| permissions: steam.apps.read | steam.apps.read | Router.MainRunningApp; SteamClient.Apps.RegisterForAppDetails; SteamClient.GameSessions.RegisterForAppLifetimeNotifications | high |
| permissions: storage | storage | localStorage → kept in memory and saved to host.storage (one key) | high |

## Python backend

Python backends do not run in Bathysphere. Plugin code runs only in the host's sandbox (QuickJS in WASI, SPEC §5): no Python, no processes, no files outside the plugin's own, no root (SPEC §1). Each method the frontend called is a stub in `src/decky/backend.ts` that rejects with `ENOTSUP`. Port each one to:

- **the plugin**: TypeScript in `src/`, using broker methods (`host.storage`, `host.net.fetch`, `host.steam.*`, `host.fs.*`, `host.system.*`, SPEC §5.3) with the permissions they need;
- **contributes.instructions** (SPEC §3.2): commands the user runs themselves in Desktop Mode, shown as a "Run this yourself" card, with an Administrator banner for `sudo`, `systemctl` and the like; the host never runs them;
- **a Hw1 provider** (SPEC §11): privileged hardware control (power limits, fan, charge behaviour, …) lives in a system package that runs as its own non-root user and that hostd talks to over D-Bus. Use the `system.*` broker methods from the plugin; a provider is never part of a plugin.

The Decky backend ran **as root** (`flags` in plugin.json). Bathysphere never runs plugin code as root, so everything privileged needs one of the last two routes.

| Method | Called from | Does | Port to | How |
|---|---|---|---|---|
| `get_overview()` main.py:442 | src/api.ts:15 | D-Bus, Steam files, files, network, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `file_fresh(file)` main.py:493 | src/api.ts:16 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_status()` main.py:511 | src/api.ts:19 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_catalog()` main.py:520 | src/api.ts:20 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_plan(fixes, opts)` main.py:523 | src/api.ts:21 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_apply(fixes, opts)` main.py:533 | src/api.ts:22 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_revert(fixes)` main.py:538 | src/api.ts:23 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_kernel()` main.py:543 | src/api.ts:24 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_kernel_try(pkg)` main.py:546 | src/api.ts:25 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_kernel_keep()` main.py:551 | src/api.ts:26 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_diagnose()` main.py:555 | src/api.ts:27 | D-Bus, files, network, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `oxp3_update_check()` main.py:570 | src/api.ts:28 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `oxp3_install(source)` main.py:573 | src/api.ts:29 | files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `xess_state()` main.py:582 | src/api.ts:32 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `xess_check_update()` main.py:585 | src/api.ts:33 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `xess_install()` main.py:588 | src/api.ts:34 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `xess_uninstall()` main.py:592 | src/api.ts:35 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `xess_set_driver(prefix)` main.py:596 | src/api.ts:36 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `xess_shim_system_protons()` main.py:602 | src/api.ts:37 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `xess_remove_folder(path)` main.py:608 | src/api.ts:38 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `game_info(appid)` main.py:616 | src/api.ts:41 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `opti_info(appid)` main.py:638 | src/api.ts:44 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `opti_install(appid, choices)` main.py:641 | src/api.ts:45 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `opti_set(appid, choices)` main.py:646 | src/api.ts:46 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `opti_remove(appid)` main.py:652 | src/api.ts:47 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `opti_update(appid)` main.py:657 | src/api.ts:48 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `opti_options(opts)` main.py:662 | src/api.ts:49 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `auto_state()` main.py:676 | src/api.ts:52 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `auto_enable(on, confirmed)` main.py:679 | src/api.ts:53 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `auto_pending(appids)` main.py:682 | src/api.ts:54 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `auto_plan(appid, facts)` main.py:689 | src/api.ts:55 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `auto_record(appid, change)` main.py:692 | src/api.ts:56 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `auto_mode(appid, mode, why)` main.py:695 | src/api.ts:57 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `auto_undo(appid, change_id, reason)` main.py:698 | src/api.ts:58 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `auto_retry(appid, change_id)` main.py:712 | src/api.ts:59 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `auto_session(appid, event)` main.py:715 | src/api.ts:60 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `auto_opti_install(appid, accepted)` main.py:718 | src/api.ts:61 | Steam files, files, plugin data, procfs, settings, system config, user home | broker | Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). |
| `power_info(refresh)` main.py:726 | src/api.ts:64 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_state()` main.py:730 | src/api.ts:65 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_enable(on)` main.py:733 | src/api.ts:66 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_options(opts)` main.py:736 | src/api.ts:67 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_set(key, slot, values)` main.py:739 | src/api.ts:68 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_profile(appid, name, on)` main.py:743 | src/api.ts:69 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_game(appid, order)` main.py:747 | src/api.ts:70 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_take_control()` main.py:750 | src/api.ts:71 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_import_sdtdp()` main.py:753 | src/api.ts:72 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_fix(cid)` main.py:756 | src/api.ts:73 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_fix_all(cids)` main.py:760 | src/api.ts:74 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_unfix(cid)` main.py:764 | src/api.ts:75 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_selftest()` main.py:768 | src/api.ts:77 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_measure(mode)` main.py:774 | src/api.ts:78 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_advice(appid)` main.py:780 | src/api.ts:79 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_advice_dismiss(appid, kind, pl1_w)` main.py:784 | src/api.ts:80 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `power_live()` main.py:788 | src/api.ts:76 | files, sysfs | broker | Reads or writes hardware state: use system.info, system.sensors.read and the system.* knobs (SPEC §5.3, §11); world-readable files can also be declared in manifest systemRead (fs.system.read). |
| `extras_info()` main.py:795 | src/api.ts:81 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `extras_set(opts)` main.py:808 | src/api.ts:82 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `extras_take_control(what)` main.py:811 | src/api.ts:83 | D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, timers, user home | provider | Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. |
| `job_status(job_id)` main.py:817 | src/api.ts:86 | files, plugin data, settings, user home | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `job_list()` main.py:827 | src/api.ts:87 | files, plugin data, settings, user home | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `reboot()` main.py:831 | src/api.ts:88 | Steam files, files, network, plugin data, procfs, runs commands, settings, system config, timers, user home | instructions | Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). |
| `get_setting(key)` main.py:857 | src/api.ts:89 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `set_setting(key, value)` main.py:867 | src/api.ts:90 | computation | plugin | Pure logic: port it to TypeScript in the plugin (no permission needed). |

Lifecycle:

- `_main` (main.py:248; D-Bus, Steam files, files, network, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home) → the plugin's `activate` (5 s) and timers; `contributes.background: true` keeps it running
- `_unload` (main.py:403; D-Bus, files, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home) → `deactivate` (2 s)
- `_uninstall` (main.py:436) → nothing: hostd deletes the plugin's data on uninstall

`py_modules/` (`oxp3deck`) is not used: Python does not run.

## Constructs

### Plugin entry (definePlugin)

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `content` | 1 | src/index.tsx:14 | the panel "main" (Bathysphere Home, the overlay and the phone; also a Quick Access tab with --qam) | high |
| `definePlugin` | 1 | src/index.tsx:14 | Bathysphere definePlugin in src/main.tsx: activate runs the Decky callback, panel "main" draws `content`, deactivate calls onDismount | high |
| `icon` | 1 | src/index.tsx:14 | a React icon cannot be a manifest icon: the manifest icon is a PNG/JPEG/WebP under assets/ (see the Manifest section) | low |
| `onDismount` | 1 | src/index.tsx:14 | deactivate (2 s timeout) | high |
| `titleView` | 1 | src/index.tsx:14 | the panel title "OXP3 Deck" | low |

### @decky/ui components

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `ButtonItem` | 60 | src/components/AutoLaunch.tsx:81, src/components/AutoSetup.tsx:414, src/components/AutoSetup.tsx:463 (+57) | Button: a button labelled with its children; Decky's `label` and `description` become caption texts Props left out: `layout` ×60 (Bathysphere lays controls out itself). | high |
| `ConfirmModal` | 2 | src/components/confirm.tsx:43, src/components/confirm.tsx:74 | a section with OK and Cancel buttons (inside a modal) (drawn by the compatibility runtime, src/decky/ui.ts) | medium |
| `DialogButton` | 7 | src/components/FileRows.tsx:32, src/components/Hint.tsx:94, src/components/Hint.tsx:98 (+4) | Button: a button labelled with its children Props left out: `aria-label` (renderers label nodes from their text), `style` ×7 (no inline styles). | high |
| `DropdownItem` | 10 | src/components/AutoSetup.tsx:479, src/components/CpuControls.tsx:214, src/components/ExtrasControls.tsx:90 (+7) | Select: a select; options keep Decky's `data` (non-string data is matched by position) Props left out: `bottomSeparator` ×3 (no separators between rows), `childrenContainerWidth` ×3 (Bathysphere lays controls out itself), `disabled` ×7 (a select cannot be disabled in Bathysphere), `layout` ×3 (Bathysphere lays controls out itself). | high |
| `DropdownItem` | 7 | src/components/GameControls.tsx:340, src/components/GameControls.tsx:345, src/components/GameControls.tsx:362 (+4) | kept as <DropdownItem> for the compatibility runtime (it has spread props, so the codemod cannot map them): a select; options keep Decky's `data` (non-string data is matched by position) | medium |
| `Field` | 9 | src/components/Group.tsx:86, src/components/JobView.tsx:85, src/components/JobView.tsx:88 (+6) | Text: a label-only field: a text Props left out: `bottomSeparator` ×9 (no separators between rows), `focusable` ×7 (focus follows the node type), `highlightOnFocus` (the host draws focus), `onActivate` ×4 (only cards and controls take A), `onOKActionDescription` ×4 (no such handler on the Bathysphere node), `onOptionsActionDescription` (map it to actions.options by hand), `onOptionsButton` (map it to actions.options by hand). | high |
| `Field` | 2 | src/components/Hint.tsx:62, src/components/Hint.tsx:127 | kept as <Field> for the compatibility runtime (it has spread props, so the codemod cannot map them): a label-only field: a text | medium |
| `Focusable` | 1 | src/components/Hint.tsx:42 | Column: a column (a row with flow-children="horizontal"); focus moves between the controls inside it Props left out: `onOptionsActionDescription` (map it to actions.options by hand), `onOptionsButton` (map it to actions.options by hand). | medium |
| `Focusable` | 4 | src/components/Hint.tsx:92, src/components/PerfRows.tsx:77, src/components/PerfRows.tsx:296 (+1) | Row: a row (flow-children="horizontal") Props left out: `flow-children` ×3 (rows and columns set the direction), `style` ×4 (no inline styles). | medium |
| `PanelSection` | 37 | src/components/Boundary.tsx:50, src/components/Group.tsx:84, src/components/JobView.tsx:104 (+34) | Section: a section; `spinner` becomes a busy progress bar at its top | high |
| `PanelSectionRow` | 99 | src/components/Boundary.tsx:50, src/components/Boundary.tsx:51, src/components/CpuControls.tsx:111 (+96) | its children (rows are implicit: its children go straight into the section) | high |
| `SidebarNavigation` | 1 | src/pages/Full.tsx:32 | tabs (one per page; the route of each page is not used) (drawn by the compatibility runtime, src/decky/ui.ts) | medium |
| `SliderField` | 12 | src/components/CpuControls.tsx:113, src/components/CpuControls.tsx:129, src/components/CpuControls.tsx:137 (+9) | Slider: a slider; `notchLabels` → `notches`, `showValue`/`valueSuffix` → `valueLabel` Props left out: `disabled` ×9 (a slider cannot be disabled in Bathysphere; leave it out or show a text instead), `editableValue` ×5 (values change with the D-pad by `step`), `notchTicksVisible` ×2 (notches are drawn when given). | high |
| `SliderField` | 2 | src/components/PowerControls.tsx:394, src/components/PowerControls.tsx:404 | kept as <SliderField> for the compatibility runtime (it has spread props, so the codemod cannot map them): a slider; `notchLabels` → `notches`, `showValue`/`valueSuffix` → `valueLabel` | medium |
| `TextField` | 2 | src/components/CopyLaunch.tsx:42, src/components/UpdateRows.tsx:99 | TextField: a text field; Decky's onChange(event) is adapted to onChange(value) Props left out: `bShowCopyAction` ×2 (the host draws the field). | high |
| `ToggleField` | 23 | src/components/AutoSetup.tsx:280, src/components/CpuControls.tsx:148, src/components/CpuControls.tsx:171 (+20) | Toggle: a toggle: `checked` → `value` Props left out: `bottomSeparator` ×7 (no separators between rows). | high |

### DOM elements and styling

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `<br>` | 1 | src/components/CopyLaunch.tsx:23 | a line break in text (the compatibility runtime decides at render time) | medium |
| `<div>` | 24 | src/actions.tsx:78, src/components/AutoSetup.tsx:411, src/components/PowerControls.tsx:214 (+3) | its children (a text when it holds only text; a row when display: flex) (the compatibility runtime decides at render time) | low |
| `<span>` | 17 | src/components/Group.tsx:91, src/components/Hint.tsx:17, src/components/PerfRows.tsx:88 | text (the compatibility runtime decides at render time) | medium |
| `className=` | 1 | src/index.tsx:30 | ignored: renderers style nodes themselves | low |
| `style=` | 44 | src/actions.tsx:80, src/components/FileRows.tsx:32, src/components/Group.tsx:89 (+6) | ignored, except `display: none` (hides the element) and `display: flex` (a row) | low |

### React

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `class Boundary extends Component` | 1 | src/components/Boundary.tsx:20 | a class component through the compatibility runtime (state, setState, render, componentDidMount/WillUnmount) | low |
| `createContext` | 1 | src/components/Group.tsx:40 | context through the compatibility runtime (providers work: elements render top-down) | medium |
| `useContext` | 1 | src/components/Group.tsx:5 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useEffect` | 16 | src/components/AutoSetup.tsx:7, src/components/ConflictRow.tsx:5, src/components/CopyLaunch.tsx:5 (+13) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useMemo` | 4 | src/components/GameControls.tsx:10, src/components/PowerControls.tsx:6, src/pages/Buttons.tsx:5 (+1) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useReducer` | 4 | src/components/ConflictRow.tsx:5, src/components/Group.tsx:5, src/components/PowerControls.tsx:6 (+1) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useRef` | 10 | src/actions.tsx:4, src/components/AutoSetup.tsx:7, src/components/ExtrasControls.tsx:5 (+7) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useState` | 19 | src/actions.tsx:4, src/components/AutoLaunch.tsx:6, src/components/AutoSetup.tsx:7 (+16) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |

### Python backend calls

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `callable("auto_enable")` | 1 | src/api.ts:53 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("auto_mode")` | 1 | src/api.ts:57 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("auto_opti_install")` | 1 | src/api.ts:61 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("auto_pending")` | 1 | src/api.ts:54 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("auto_plan")` | 1 | src/api.ts:55 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("auto_record")` | 1 | src/api.ts:56 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("auto_retry")` | 1 | src/api.ts:59 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("auto_session")` | 1 | src/api.ts:60 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("auto_state")` | 1 | src/api.ts:52 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("auto_undo")` | 1 | src/api.ts:58 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("extras_info")` | 1 | src/api.ts:81 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("extras_set")` | 1 | src/api.ts:82 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("extras_take_control")` | 1 | src/api.ts:83 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("file_fresh")` | 1 | src/api.ts:16 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("game_info")` | 1 | src/api.ts:41 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("get_overview")` | 1 | src/api.ts:15 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("get_setting")` | 1 | src/api.ts:89 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("job_list")` | 1 | src/api.ts:87 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("job_status")` | 1 | src/api.ts:86 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("opti_info")` | 1 | src/api.ts:44 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("opti_install")` | 1 | src/api.ts:45 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("opti_options")` | 1 | src/api.ts:49 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("opti_remove")` | 1 | src/api.ts:47 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("opti_set")` | 1 | src/api.ts:46 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("opti_update")` | 1 | src/api.ts:48 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_apply")` | 1 | src/api.ts:22 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_catalog")` | 1 | src/api.ts:20 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_diagnose")` | 1 | src/api.ts:27 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_install")` | 1 | src/api.ts:29 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_kernel")` | 1 | src/api.ts:24 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_kernel_keep")` | 1 | src/api.ts:26 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_kernel_try")` | 1 | src/api.ts:25 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_plan")` | 1 | src/api.ts:21 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_revert")` | 1 | src/api.ts:23 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_status")` | 1 | src/api.ts:19 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("oxp3_update_check")` | 1 | src/api.ts:28 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_advice")` | 1 | src/api.ts:79 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_advice_dismiss")` | 1 | src/api.ts:80 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_enable")` | 1 | src/api.ts:66 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_fix")` | 1 | src/api.ts:73 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_fix_all")` | 1 | src/api.ts:74 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_game")` | 1 | src/api.ts:70 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_import_sdtdp")` | 1 | src/api.ts:72 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_info")` | 1 | src/api.ts:64 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_live")` | 1 | src/api.ts:76 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_measure")` | 1 | src/api.ts:78 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_options")` | 1 | src/api.ts:67 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_profile")` | 1 | src/api.ts:69 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_selftest")` | 1 | src/api.ts:77 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_set")` | 1 | src/api.ts:68 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_state")` | 1 | src/api.ts:65 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_take_control")` | 1 | src/api.ts:71 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("power_unfix")` | 1 | src/api.ts:75 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("reboot")` | 1 | src/api.ts:88 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("set_setting")` | 1 | src/api.ts:90 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("xess_check_update")` | 1 | src/api.ts:33 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("xess_install")` | 1 | src/api.ts:34 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("xess_remove_folder")` | 1 | src/api.ts:38 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("xess_set_driver")` | 1 | src/api.ts:36 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("xess_shim_system_protons")` | 1 | src/api.ts:37 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("xess_state")` | 1 | src/api.ts:32 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("xess_uninstall")` | 1 | src/api.ts:35 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |

### Toasts, modals and dialogs

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `showModal(<ConfirmModal>)` | 2 | src/components/confirm.tsx:42, src/components/confirm.tsx:74 | host.ui.confirm({title, body, ok, cancel, destructive}) → onOK/onCancel (the body is plain text, ≤ 4 KiB) Props left out: `bAlertDialog` (no equivalent in a host confirm dialog). | high |
| `toaster.toast` | 1 | src/util.ts:5 | host.toasts.show({title, body, durationMs}) (1/s, 10/min; title ≤ 64 and body ≤ 300 chars, icons and click handlers are not shown) | high |

### Navigation and routes

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `Navigation.CloseSideMenus` | 1 | src/nav.ts:11 | nothing: Bathysphere surfaces are not Steam's side menus | high |
| `Navigation.Navigate(…)` | 1 | src/nav.ts:10 | a route the plugin registered opens as a modal over the current surface; Steam's own pages cannot be opened | medium |
| `routerHook.addRoute("/oxp3deck")` | 1 | src/index.tsx:16 | a page of its own: panel "oxp3deck" in Bathysphere Home (L1); Navigate() to it opens it as a modal | medium |

### Steam client

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `Router.MainRunningApp` | 1 | src/steam.ts:20 | host.steam.apps.current(), cached and kept fresh from app.started/app.stopped ({appid, display_name}) | medium |
| `SteamClient.Apps.GetAvailableCompatTools` | 1 | src/steam.ts:224 | not on the plugin-callable allowlist (SPEC §7.2); read the data from a broker method (§5.3) or ask for an allowlist entry | none |
| `SteamClient.Apps.RegisterForAppDetails` | 1 | src/steam.ts:4 | host.steam.apps.details(appid) once, adapted to Steam's field names (unAppID, strDisplayName, iInstallFolder, …); later changes are not reported | medium |
| `SteamClient.GameSessions.RegisterForAppLifetimeNotifications` | 1 | src/steam.ts:77 | events app.started / app.stopped (SPEC §5.2) | medium |
| `SteamClient.System.CopyFilesToClipboard` | 1 | src/clipboard.ts:2 | no equivalent: writes to Steam become typed broker methods only (SPEC §7.2); the stand-in rejects with ENOTSUP | none |

### Steam internals (L3-only)

Decky plugins reach into Steam's own code (webpack modules, React trees, the router, CSS classes). In Bathysphere that is L3-only: the host's shim-l3 owns the few quarantined points (game-page section, Quick Access tab, library context menu) and draws the plugin's own trees there, health-gated per Steam build (SPEC §7.3). The last column is the closest contribution, or "not supported".

| Construct | Count | Where | In Bathysphere | Closest contribution |
|---|---|---|---|---|
| `staticClasses.*` | 1 | src/index.tsx:30 | empty strings: Steam's CSS class maps are L3-only (renderers style Bathysphere nodes themselves) | not supported |

### Browser APIs

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `document` | 8 | src/clipboard.ts:70, src/store.ts:336 | dkDocument: a stand-in `document`: queries find nothing, created elements are never drawn | none |
| `localStorage` | 2 | src/util.ts:36 | dkLocalStorage: kept in memory and saved to host.storage (one key) | high |
| `window` | 3 | src/steam.ts:16 | dkWindow: a stand-in `window`: the runtime's globals and the stand-ins below; DOM members are undefined | low |

### Dependencies, icons and assets

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `FaChevronDown (react-icons)` | 1 | src/components/Group.tsx:6 | as an `icon` prop: "chevron-down" (SPEC §6.7); as an element: nothing | medium |
| `FaChevronRight (react-icons)` | 1 | src/components/Group.tsx:6 | as an `icon` prop: "chevron-right" (SPEC §6.7); as an element: nothing | medium |
| `MdAutoAwesome (react-icons)` | 1 | src/pages/Full.tsx:7 | nothing: no matching icon name (SPEC §6.7 has a fixed set) | low |
| `MdBolt (react-icons)` | 1 | src/pages/Full.tsx:7 | as an `icon` prop: "bolt" (SPEC §6.7); as an element: nothing | medium |
| `MdBuild (react-icons)` | 1 | src/pages/Full.tsx:7 | nothing: no matching icon name (SPEC §6.7 has a fixed set) | low |
| `MdGamepad (react-icons)` | 1 | src/pages/Full.tsx:7 | as an `icon` prop: "gamepad" (SPEC §6.7); as an element: nothing | medium |
| `MdHistory (react-icons)` | 1 | src/pages/Full.tsx:7 | as an `icon` prop: "refresh" (SPEC §6.7); as an element: nothing | medium |
| `MdMemory (react-icons)` | 1 | src/pages/Full.tsx:7 | as an `icon` prop: "cpu" (SPEC §6.7); as an element: nothing | medium |
| `MdSettings (react-icons)` | 1 | src/index.tsx:4 | as an `icon` prop: "settings" (SPEC §6.7); as an element: nothing | medium |
| `MdSportsEsports (react-icons)` | 1 | src/pages/Full.tsx:7 | nothing: no matching icon name (SPEC §6.7 has a fixed set) | low |
| `MdVideogameAsset (react-icons)` | 1 | src/index.tsx:4 | as an `icon` prop: "video" (SPEC §6.7); as an element: nothing | medium |

## TODO

1. [ ] The Decky backend ran as root (plugin.json flags). Nothing in Bathysphere runs as root: move admin work to contributes.instructions and hardware control to the system.* broker methods or a Hw1 provider (SPEC §1, §3.2, §11)
2. [ ] Choose the plugin id (reverse-DNS of a domain or repository you control; pass --id)
3. [ ] Port the Python method auto_enable() (main.py:679): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:53)
4. [ ] Port the Python method auto_mode() (main.py:695): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:57)
5. [ ] Port the Python method auto_opti_install() (main.py:718): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:61)
6. [ ] Port the Python method auto_pending() (main.py:682): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:54)
7. [ ] Port the Python method auto_plan() (main.py:689): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:55)
8. [ ] Port the Python method auto_record() (main.py:692): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:56)
9. [ ] Port the Python method auto_retry() (main.py:712): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:59)
10. [ ] Port the Python method auto_session() (main.py:715): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:60)
11. [ ] Port the Python method auto_state() (main.py:676): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:52)
12. [ ] Port the Python method auto_undo() (main.py:698): Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2). (src/api.ts:58)
13. [ ] Port the Python method extras_info() (main.py:795): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:81)
14. [ ] Port the Python method extras_set() (main.py:808): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:82)
15. [ ] Port the Python method extras_take_control() (main.py:811): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:83)
16. [ ] Port the Python method file_fresh() (main.py:493): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:16)
17. [ ] Port the Python method game_info() (main.py:616): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:41)
18. [ ] Port the Python method get_overview() (main.py:442): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:15)
19. [ ] Port the Python method get_setting() (main.py:857): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:89)
20. [ ] Port the Python method job_list() (main.py:827): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:87)
21. [ ] Port the Python method job_status() (main.py:817): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:86)
22. [ ] Port the Python method opti_info() (main.py:638): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:44)
23. [ ] Port the Python method opti_install() (main.py:641): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:45)
24. [ ] Port the Python method opti_options() (main.py:662): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:49)
25. [ ] Port the Python method opti_remove() (main.py:652): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:47)
26. [ ] Port the Python method opti_set() (main.py:646): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:46)
27. [ ] Port the Python method opti_update() (main.py:657): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:48)
28. [ ] Port the Python method oxp3_apply() (main.py:533): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:22)
29. [ ] Port the Python method oxp3_catalog() (main.py:520): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:20)
30. [ ] Port the Python method oxp3_diagnose() (main.py:555): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:27)
31. [ ] Port the Python method oxp3_install() (main.py:573): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:29)
32. [ ] Port the Python method oxp3_kernel() (main.py:543): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:24)
33. [ ] Port the Python method oxp3_kernel_keep() (main.py:551): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:26)
34. [ ] Port the Python method oxp3_kernel_try() (main.py:546): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:25)
35. [ ] Port the Python method oxp3_plan() (main.py:523): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:21)
36. [ ] Port the Python method oxp3_revert() (main.py:538): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:23)
37. [ ] Port the Python method oxp3_status() (main.py:511): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:19)
38. [ ] Port the Python method oxp3_update_check() (main.py:570): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:28)
39. [ ] Port the Python method power_advice() (main.py:780): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:79)
40. [ ] Port the Python method power_advice_dismiss() (main.py:784): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:80)
41. [ ] Port the Python method power_enable() (main.py:733): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:66)
42. [ ] Port the Python method power_fix() (main.py:756): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:73)
43. [ ] Port the Python method power_fix_all() (main.py:760): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:74)
44. [ ] Port the Python method power_game() (main.py:747): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:70)
45. [ ] Port the Python method power_import_sdtdp() (main.py:753): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:72)
46. [ ] Port the Python method power_info() (main.py:726): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:64)
47. [ ] Port the Python method power_live() (main.py:788): Reads or writes hardware state: use system.info, system.sensors.read and the system.* knobs (SPEC §5.3, §11); world-readable files can also be declared in manifest systemRead (fs.system.read). (src/api.ts:76)
48. [ ] Port the Python method power_measure() (main.py:774): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:78)
49. [ ] Port the Python method power_options() (main.py:736): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:67)
50. [ ] Port the Python method power_profile() (main.py:743): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:69)
51. [ ] Port the Python method power_selftest() (main.py:768): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:77)
52. [ ] Port the Python method power_set() (main.py:739): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:68)
53. [ ] Port the Python method power_state() (main.py:730): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:65)
54. [ ] Port the Python method power_take_control() (main.py:750): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:71)
55. [ ] Port the Python method power_unfix() (main.py:764): Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code. (src/api.ts:75)
56. [ ] Port the Python method reboot() (main.py:831): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:88)
57. [ ] Port the Python method set_setting() (main.py:867): Pure logic: port it to TypeScript in the plugin (no permission needed). (src/api.ts:90)
58. [ ] Port the Python method xess_check_update() (main.py:585): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:33)
59. [ ] Port the Python method xess_install() (main.py:588): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:34)
60. [ ] Port the Python method xess_remove_folder() (main.py:608): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:38)
61. [ ] Port the Python method xess_set_driver() (main.py:596): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:36)
62. [ ] Port the Python method xess_shim_system_protons() (main.py:602): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:37)
63. [ ] Port the Python method xess_state() (main.py:582): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:32)
64. [ ] Port the Python method xess_uninstall() (main.py:592): Runs commands as root. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11). (src/api.ts:35)
65. [ ] Python _main (main.py:248) did background work (D-Bus, Steam files, files, network, plugin data, procfs, runs commands, settings, sysfs, system config, timers, user home): move it to the plugin's activate and timers (manifest contributes.background keeps a plugin running)
66. [ ] Remove the document uses (there is no document in the sandbox) (src/store.ts:336, src/clipboard.ts:70)
67. [ ] Replace SteamClient.Apps.GetAvailableCompatTools (src/steam.ts:224)
68. [ ] Replace SteamClient.System.CopyFilesToClipboard (src/clipboard.ts:2)
69. [ ] Remove the window uses (there is no window in the sandbox) (src/steam.ts:16)
70. [ ] Rewrite class Boundary as a render function (src/components/Boundary.tsx:20)
71. [ ] titleView held controls (a button?): Bathysphere draws the panel title itself, so put them in the panel (src/index.tsx:14)
72. [ ] Add a square PNG icon under assets/ and set manifest icon
73. [ ] Port the converted React components (src/ported/) to plain Bathysphere render functions over module state, then delete src/decky/ (see How the port works)
74. [ ] Write tests for what you port (test/main.test.ts only checks that every panel renders)

## Files

Generated: `.gitignore`, `BATHYSPHERE-PORT.md`, `LICENSE`, `bathysphere-port.json`, `manifest.json`, `package.json`, `src/decky/api.ts`, `src/decky/backend.ts`, `src/decky/callable.ts`, `src/decky/compat.ts`, `src/decky/dom.ts`, `src/decky/features/steam-apps.ts`, `src/decky/features/storage.ts`, `src/decky/features/toasts.ts`, `src/decky/icons.ts`, `src/decky/missing.ts`, `src/decky/steam.ts`, `src/decky/ui.ts`, `src/main.tsx`, `test/main.test.ts`, `test/tsconfig.json`, `tsconfig.json`.

Converted:

- `src/actions.tsx` → `src/ported/actions.tsx`
- `src/api.ts` → `src/ported/api.ts`
- `src/autolaunch.ts` → `src/ported/autolaunch.ts`
- `src/autosetup.ts` → `src/ported/autosetup.ts`
- `src/autostate.ts` → `src/ported/autostate.ts`
- `src/backend.ts` → `src/ported/backend.ts`
- `src/boundary.ts` → `src/ported/boundary.ts`
- `src/clipboard.ts` → `src/ported/clipboard.ts`
- `src/components/AutoLaunch.tsx` → `src/ported/components/AutoLaunch.tsx`
- `src/components/AutoSetup.tsx` → `src/ported/components/AutoSetup.tsx`
- `src/components/Boundary.tsx` → `src/ported/components/Boundary.tsx`
- `src/components/ConflictRow.tsx` → `src/ported/components/ConflictRow.tsx`
- `src/components/CopyLaunch.tsx` → `src/ported/components/CopyLaunch.tsx`
- `src/components/CpuControls.tsx` → `src/ported/components/CpuControls.tsx`
- `src/components/Effect.tsx` → `src/ported/components/Effect.tsx`
- `src/components/ExtrasControls.tsx` → `src/ported/components/ExtrasControls.tsx`
- `src/components/FileRows.tsx` → `src/ported/components/FileRows.tsx`
- `src/components/GameControls.tsx` → `src/ported/components/GameControls.tsx`
- `src/components/Group.tsx` → `src/ported/components/Group.tsx`
- `src/components/Hint.tsx` → `src/ported/components/Hint.tsx`
- `src/components/JobView.tsx` → `src/ported/components/JobView.tsx`
- `src/components/LiveRows.tsx` → `src/ported/components/LiveRows.tsx`
- `src/components/OptiControls.tsx` → `src/ported/components/OptiControls.tsx`
- `src/components/PerfRows.tsx` → `src/ported/components/PerfRows.tsx`
- `src/components/PowerControls.tsx` → `src/ported/components/PowerControls.tsx`
- `src/components/Reboot.tsx` → `src/ported/components/Reboot.tsx`
- `src/components/UpdateRows.tsx` → `src/ported/components/UpdateRows.tsx`
- `src/components/XessLog.tsx` → `src/ported/components/XessLog.tsx`
- `src/components/confirm.tsx` → `src/ported/components/confirm.tsx`
- `src/conflicts.ts` → `src/ported/conflicts.ts`
- `src/copyopts.ts` → `src/ported/copyopts.ts`
- `src/display.ts` → `src/ported/display.ts`
- `src/effects.ts` → `src/ported/effects.ts`
- `src/files.ts` → `src/ported/files.ts`
- `src/index.tsx` → `src/ported/index.tsx`
- `src/latest.ts` → `src/ported/latest.ts`
- `src/launchopts.ts` → `src/ported/launchopts.ts`
- `src/live.ts` → `src/ported/live.ts`
- `src/nav.ts` → `src/ported/nav.ts`
- `src/opti.ts` → `src/ported/opti.ts`
- `src/pages/Buttons.tsx` → `src/ported/pages/Buttons.tsx`
- `src/pages/Fixes.tsx` → `src/ported/pages/Fixes.tsx`
- `src/pages/Full.tsx` → `src/ported/pages/Full.tsx`
- `src/pages/Games.tsx` → `src/ported/pages/Games.tsx`
- `src/pages/Kernel.tsx` → `src/ported/pages/Kernel.tsx`
- `src/pages/Power.tsx` → `src/ported/pages/Power.tsx`
- `src/pages/Quick.tsx` → `src/ported/pages/Quick.tsx`
- `src/pages/Updates.tsx` → `src/ported/pages/Updates.tsx`
- `src/pages/XeSS.tsx` → `src/ported/pages/XeSS.tsx`
- `src/power.ts` → `src/ported/power.ts`
- `src/quickgroups.ts` → `src/ported/quickgroups.ts`
- `src/steam.ts` → `src/ported/steam.ts`
- `src/store.ts` → `src/ported/store.ts`
- `src/text.ts` → `src/ported/text.ts`
- `src/types.ts` → `src/ported/types.ts`
- `src/updates.ts` → `src/ported/updates.ts`
- `src/util.ts` → `src/ported/util.ts`
- `src/xesslog.ts` → `src/ported/xesslog.ts`
- `src/xessoffer.ts` → `src/ported/xessoffer.ts`

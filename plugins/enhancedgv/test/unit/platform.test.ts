// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// The system an emulated game is for, read from its shortcut (port of scripts/check_platform_detect.py) (M2).
import assert from "node:assert/strict";
import { test } from "node:test";
import { detectPlatform, PLATFORMS, platformNameIs, platformsFromHint, searchTitle } from "../../src/nonsteam/platform.js";

const SW = "Nintendo Switch", WIIU = "Wii U", WII = "Wii", GC = "Nintendo GameCube";
const N64 = "Nintendo 64", SNES = "Super Nintendo Entertainment System", NES = "Nintendo Entertainment System", FDS = "Family Computer Disk System";
const GB = "Game Boy", GBC = "Game Boy Color", GBA = "Game Boy Advance", DS = "Nintendo DS", N3DS = "Nintendo 3DS", VB = "Virtual Boy";
const PS1 = "PlayStation", PS2 = "PlayStation 2", PS3 = "PlayStation 3", PSP = "PlayStation Portable", VITA = "PlayStation Vita";
const XBOX = "Xbox", X360 = "Xbox 360";
const MD = "Sega Mega Drive/Genesis", SMS = "Sega Master System/Mark III", GG = "Sega Game Gear", SCD = "Sega CD", S32X = "Sega 32X", SAT = "Sega Saturn", DC = "Dreamcast";
const PCE = "TurboGrafx-16/PC Engine", A2600 = "Atari 2600";

/** Systems in the table's order, as detectPlatform returns them. */
const order = (...names: string[]): string[] => [...PLATFORMS.keys()].filter((p) => names.includes(p));

const LAUNCHES: Array<[string, string, string, string, string[]]> = [
  ["EmuDeck Ryujinx launcher + .nsp", '"/home/deck/Emulation/tools/launchers/ryujinx.sh"', '"/run/media/mmcblk0p1/Emulation/roms/switch/Super Mario Odyssey [0100000000010000].nsp"', '"/home/deck/Emulation/tools/launchers/"', order(SW)],
  ["yuzu AppImage + .xci", '"/home/deck/Applications/yuzu-mainline.AppImage"', '-f -g "/home/deck/Games/Zelda TOTK.xci"', '"/home/deck/Applications"', order(SW)],
  ["Eden Flatpak, game folder without an extension", '"/usr/bin/flatpak"', 'run dev.eden_emu.eden "/home/deck/Games/Some Game"', "", order(SW)],
  ["Citron on Windows", '"C:\\Emulators\\Citron\\citron.exe"', '"D:\\ROMs\\Switch\\Metroid Dread.nsp"', '"C:\\Emulators\\Citron\\"', order(SW)],
  ["Ryubing, emulator only", '"/home/u/Applications/Ryubing.AppImage"', "", "", order(SW)],
  ["RetroArch Flatpak, snes9x core + .sfc", '"flatpak"', 'run org.libretro.RetroArch -L /home/deck/.var/app/org.libretro.RetroArch/config/retroarch/cores/snes9x_libretro.so "/run/media/deck/SD/Emulation/roms/snes/Super Mario World (USA).sfc"', "", order(SNES)],
  ["RetroArch, zipped ROM in roms/snes", '"/home/deck/Emulation/tools/launchers/retroarch.sh"', '-L ~/.var/app/org.libretro.RetroArch/config/retroarch/cores/snes9x_libretro.so "/home/deck/Emulation/roms/snes/Chrono Trigger.zip"', "", order(SNES)],
  ["RetroArch, zipped ROM, folder only (gba)", '"/home/deck/Emulation/tools/launchers/retroarch.sh"', '"/home/deck/Emulation/roms/gba/Pokemon Emerald.zip"', "", order(GBA)],
  ["mGBA + .gb: the extension narrows the emulator", '"/usr/bin/mgba-qt"', '"/home/u/roms/Tetris.gb"', "", order(GB)],
  ["mGBA alone: its three systems", '"mgba-qt"', "", "", order(GB, GBC, GBA)],
  ["Dolphin + .rvz in roms/gc", '"/home/deck/Emulation/tools/launchers/dolphin-emu.sh"', '"/home/deck/Emulation/roms/gc/Metroid Prime.rvz"', "", order(GC)],
  ["Dolphin + .rvz in roms/wii", '"/home/deck/Emulation/tools/launchers/dolphin-emu.sh"', '"/home/deck/Emulation/roms/wii/Metroid Prime 3.rvz"', "", order(WII)],
  ["Dolphin Flatpak + .rvz anywhere: GameCube or Wii", '"flatpak"', 'run org.DolphinEmu.dolphin-emu -b -e "/home/u/Games/Metroid Prime.rvz"', "", order(GC, WII)],
  ["Dolphin + .wbfs", '"dolphin-emu"', '-e "/home/u/Games/Wii Sports.wbfs"', "", order(WII)],
  ["Slippi (a GameCube-only Dolphin)", '"/home/deck/Applications/Slippi_Online-x86_64.AppImage"', '-e "/home/deck/Games/Melee.iso"', "", order(GC)],
  ["Cemu + .wua", '"/home/deck/Applications/Cemu.AppImage"', '-g "/home/deck/Emulation/roms/wiiu/Mario Kart 8.wua"', "", order(WIIU)],
  ["Cemu + .rpx", '"Cemu.exe"', '-g "D:/WiiU/games/MK8/code/Turbo.rpx"', "", order(WIIU)],
  ["Azahar + .3ds", '"azahar"', '"/home/u/roms/n3ds/Pokemon Y.3ds"', "", order(N3DS)],
  ["melonDS + .nds", '"melonDS"', '"/home/u/roms/nds/Mario Kart DS.nds"', "", order(DS)],
  ["mupen64plus core + .z64", '"retroarch"', '-L cores/mupen64plus_next_libretro.so "/x/roms/n64/Super Mario 64.z64"', "", order(N64)],
  ["Nestopia + .fds", '"nestopia"', '"/x/Zelda no Densetsu.fds"', "", order(FDS)],
  ["DuckStation + .chd in roms/psx", '"/home/deck/Emulation/tools/launchers/duckstation.sh"', '"/home/deck/Emulation/roms/psx/Crash Bandicoot.chd"', "", order(PS1)],
  ["PCSX2 + an .iso whose title names another emulator", '"pcsx2-qt"', '"/home/u/Games/Garden of Eden.iso"', "", order(PS2)],
  ["PPSSPP + .cso", '"ppsspp"', '"/x/God of War.cso"', "", order(PSP)],
  ["RPCS3 + EBOOT.BIN", '"rpcs3"', '--no-gui "/home/u/PS3/dev_hdd0/game/BLUS30443/USRDIR/EBOOT.BIN"', "", order(PS3)],
  ["xemu", '"xemu"', '-dvd_path "/x/Halo.iso"', "", order(XBOX)],
  ["Xenia Canary", '"xenia_canary.exe"', '"D:/360/Halo 3.iso"', "", order(X360)],
  ["Flycast + .gdi", '"flycast"', '"/x/Sonic Adventure.gdi"', "", order(DC)],
  ["Genesis Plus GX + .md", '"retroarch"', '-L cores/genesis_plus_gx_libretro.so "/x/Sonic.md"', "", order(MD)],
  ["Genesis Plus GX + .gg", '"retroarch"', '-L cores/genesis_plus_gx_libretro.so "/x/Sonic.gg"', "", order(GG)],
  ["Genesis Plus GX + .chd in roms/segacd", '"retroarch"', '-L cores/genesis_plus_gx_libretro.so "/x/roms/segacd/Sonic CD.chd"', "", order(SCD)],
  ["RetroDECK Flatpak + roms/n64", '"flatpak"', "run net.retrodeck.retrodeck '/home/deck/retrodeck/roms/n64/Zelda OOT.z64'", "", order(N64)],
  ["Windows paths, spelled-out ROM folder", '"C:\\RetroArch\\retroarch.exe"', '"E:\\ROMs\\Nintendo 64\\Paper Mario.zip"', "", order(N64)],
  ["user called gg, ROM in roms/snes: SNES, not Game Gear", '"/home/gg/Emulation/tools/launchers/retroarch.sh"', '"/home/gg/Emulation/roms/snes/F-Zero.zip"', "", order(SNES)],
  ["an extension beats a contradicting folder", '"mgba"', '"/home/u/roms/snes/Wario Land.gba"', "", order(GBA)],
  ["a ROM named after an emulator is no clue", '"mgba"', '"/x/Dolphin Island.gba"', "", order(GBA)],
  ["Linux PC game", '"/home/deck/Games/Celeste/Celeste"', "", '"/home/deck/Games/Celeste"', []],
  ["Windows PC game", '"C:\\Games\\Hades\\Hades.exe"', "", '"C:\\Games\\Hades"', []],
  ["Playnite launch", '"C:\\Playnite\\Playnite.DesktopApp.exe"', "--start 1234-abcd", "", []],
  ["user called stella (an Atari emulator's name), PC game", '"/home/stella/Games/Celeste/Celeste"', "", '"/home/stella/Games/Celeste"', []],
  ["a Doom WAD is not a Wii channel", '"gzdoom"', '-iwad "/home/u/doom/DOOM2.WAD"', "", []],
];

test("the system comes from the shortcut's launch command", () => {
  for (const [label, exe, args, dir, want] of LAUNCHES) assert.deepEqual(detectPlatform({ exe, args, dir }), want, label);
  assert.deepEqual(detectPlatform(null), []);
  assert.deepEqual(detectPlatform({ exe: 5, args: null, dir: [] } as never), []);
  assert.deepEqual(detectPlatform({ exe: "x", args: "a".repeat(200_000), dir: "" }), []);
});

const NAMES: Array<[string, string[]]> = [
  ["Nintendo - Game Boy (Parent-Clone)", [GB]], ["Game Boy", [GB]], ["Game Boy Color", [GBC]], ["Nintendo - Game Boy Color (Parent-Clone)", [GBC]],
  ["Game Boy Advance", [GBA]], ["Nintendo - Game Boy Advance", [GBA]], ["SNES/Super Famicom", [SNES]], ["SNES", [SNES]],
  ["Nintendo - Super Nintendo Entertainment System", [SNES]], ["Super Famicom", [SNES]], ["NES", [NES]], ["NES/Famicom", [NES]],
  ["Nintendo - Nintendo Entertainment System (Headered)", [NES]], ["Nintendo Famicom & Entertainment System", [NES]], ["Family Computer", [NES]],
  ["Nintendo - Family Computer Disk System (FDS)", [FDS]], ["Family Computer Disk System", [FDS]], ["FDS", [FDS]],
  ["Nintendo 64", [N64]], ["Nintendo - Nintendo 64 (BigEndian)", [N64]], ["-Nintendo 64 (Rom Hacks)-", [N64]],
  ["Nintendo DS", [DS]], ["Nintendo - Nintendo DS (Decrypted)", [DS]], ["Nintendo DSi", [DS]],
  ["Nintendo 3DS", [N3DS]], ["Nintendo - Nintendo 3DS (Digital) (Deprecated)", [N3DS]], ["New Nintendo 3DS", [N3DS]],
  ["Nintendo - Wii", [WII]], ["Nintendo - Wii (Digital) (CDN)", [WII]], ["Wii", [WII]], ["Nintendo - Wii U", [WIIU]], ["Wii U", [WIIU]],
  ["Nintendo - Wii U (Digital) (CDN)", [WIIU]], ["Nintendo - GameCube", [GC]], ["Nintendo GameCube", [GC]], ["GameCube", [GC]],
  ["Nintendo Switch", [SW]], ["Nintendo Switch 2", []], ["Virtual Boy", [VB]], ["Nintendo - amiibo", []], ["Audio CD", []],
  ["Nintendo - Misc", []], ["Nintendo - Wallpapers", []], ["Game & Watch", []], ["Arcade", []], ["DOS", []], ["PC (Microsoft Windows)", []],
  ["Sony - PlayStation", [PS1]], ["Sony - PlayStation (PS one Classics) (PSN)", [PS1]], ["PlayStation", [PS1]], ["Sony - PlayStation 2", [PS2]],
  ["Sony - PlayStation 3", [PS3]], ["PlayStation 4", []], ["PSP", [PSP]], ["Sony PlayStation Portable", [PSP]],
  ["Sony - PlayStation Portable (PSN) (Decrypted)", [PSP]], ["Sony - PlayStation Vita (PSN) (Content)", [VITA]], ["PlayStation Vita", [VITA]],
  ["Microsoft - Xbox", [XBOX]], ["Xbox", [XBOX]], ["Microsoft - Xbox 360", [X360]], ["Xbox 360", [X360]], ["Xbox One", []], ["Xbox Series X|S", []],
  ["Sega - Mega Drive - Genesis", [MD]], ["Genesis/Mega Drive", [MD]], ["Sega Mega Drive & Genesis", [MD]], ["Sega Mega Drive/Genesis", [MD]],
  ["Megadrive 32X", [S32X]], ["Sega - 32X", [S32X]], ["Sega 32X", [S32X]], ["Sega - Mega CD & Sega CD", [SCD]], ["Sega Mega-CD & Sega CD", [SCD]],
  ["Sega CD", [SCD]], ["Sega - Master System - Mark III", [SMS]], ["Sega Mark III & Master System", [SMS]], ["Sega Master System/Mark III", [SMS]],
  ["Sega - Game Gear", [GG]], ["Sega Game Gear", [GG]], ["Sega - Saturn", [SAT]], ["Sega Saturn", [SAT]], ["Sega - Dreamcast", [DC]], ["Dreamcast", [DC]],
  ["PC Engine/TurboGrafx-16", [PCE]], ["TurboGrafx-16/PC Engine", [PCE]], ["Atari 2600 & VCS", [A2600]], ["Atari 2600", [A2600]],
];

test("platform names are told apart in every naming family", () => {
  for (const [name, want] of NAMES) {
    const got = [...PLATFORMS.keys()].filter((p) => platformNameIs(name, [p]));
    assert.deepEqual(got.sort(), [...want].sort(), name);
  }
  for (const [p, spec] of PLATFORMS) {
    for (const f of spec.filters) assert.ok(platformNameIs(f, [p]) || (p === FDS && f === "Disk System"), `${p}: its own filter ${f}`);
  }
});

test("hints name systems; searches drop tags and Apicalypse punctuation", () => {
  assert.deepEqual(platformsFromHint(`${GC}|${WII}`), order(GC, WII));
  assert.deepEqual(platformsFromHint("Sega Mega Drive"), order(MD));
  assert.deepEqual(platformsFromHint(""), []);
  assert.deepEqual(platformsFromHint("Toaster"), []);
  assert.equal(searchTitle('Super Mario Odyssey [0100000000010000] (USA)'), "Super Mario Odyssey");
  assert.equal(searchTitle('A "quoted"; title\\'), "A quoted title");
});

// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The system an emulated game is for, read from its shortcut's launch command (the ROM's file
 * extension, its ROM folder, the emulator), and matching of Hasheous' and IGDB's platform names.
 * Hasheous and IGDB list one title on many systems ("Link's Awakening" is a Game Boy, Game Boy
 * Color, 3DS and Switch game), so without the system a Switch game can be matched to a Game Boy
 * dump. Only the system's name ever leaves the device, never the shortcut's paths.
 */

interface PlatformSpec {
  /** Substrings of Hasheous' platform names to filter its search by. */
  filters: readonly string[];
  /** Recognises the platform in either service's names (lowercased). */
  include: RegExp;
  /** Near-misses it must not take ("Game Boy Color" is not the Game Boy). */
  exclude: RegExp | null;
}

/** IGDB's names, in table order (detection results are returned in this order). */
const PLATFORM_TABLE: ReadonlyArray<[string, PlatformSpec]> = [
  ["Nintendo Switch", { filters: ["Switch"], include: /\bswitch\b(?!\s*2\b)/, exclude: null }],
  ["Wii U", { filters: ["Wii U"], include: /\bwii\s*u\b/, exclude: null }],
  ["Wii", { filters: ["Wii"], include: /\bwii\b/, exclude: /\bwii\s*u\b/ }],
  ["Nintendo GameCube", { filters: ["GameCube"], include: /game\s*cube/, exclude: null }],
  ["Nintendo 64", { filters: ["Nintendo 64"], include: /nintendo\s*64|\bn64\b/, exclude: /64\s*dd/ }],
  ["Super Nintendo Entertainment System", { filters: ["SNES", "Super Nintendo"], include: /super\s*nintendo|\bsnes\b|super\s*famicom/, exclude: null }],
  [
    "Nintendo Entertainment System",
    { filters: ["NES", "Famicom"], include: /\bnes\b|famicom|nintendo\s*entertainment\s*system|family\s*computer/, exclude: /super|\bsnes\b|disk\s*system/ },
  ],
  ["Family Computer Disk System", { filters: ["Disk System", "FDS"], include: /disk\s*system|\bfds\b/, exclude: null }],
  ["Game Boy", { filters: ["Game Boy"], include: /game\s*boy/, exclude: /colou?r|advance|\bgbc\b|\bgba\b/ }],
  ["Game Boy Color", { filters: ["Game Boy Color"], include: /game\s*boy\s*colou?r|\bgbc\b/, exclude: null }],
  ["Game Boy Advance", { filters: ["Game Boy Advance"], include: /game\s*boy\s*advance|\bgba\b/, exclude: null }],
  ["Nintendo DS", { filters: ["Nintendo DS"], include: /nintendo\s*dsi?\b|\bnds\b/, exclude: /3ds/ }],
  ["Nintendo 3DS", { filters: ["3DS"], include: /3ds/, exclude: null }],
  ["Virtual Boy", { filters: ["Virtual Boy"], include: /virtual\s*boy/, exclude: null }],
  [
    "PlayStation",
    { filters: ["PlayStation"], include: /playstation(?!\s*(?:[2-5]|portable|vita|network|move|vr))|\bpsx\b|\bps1\b|\bps\s*one\b/, exclude: null },
  ],
  ["PlayStation 2", { filters: ["PlayStation 2"], include: /playstation\s*2|\bps2\b/, exclude: null }],
  ["PlayStation 3", { filters: ["PlayStation 3"], include: /playstation\s*3|\bps3\b/, exclude: null }],
  ["PlayStation Portable", { filters: ["PlayStation Portable", "PSP"], include: /playstation\s*portable|\bpsp\b/, exclude: null }],
  ["PlayStation Vita", { filters: ["Vita"], include: /\bvita\b/, exclude: null }],
  ["Xbox", { filters: ["Xbox"], include: /\bxbox\b(?!\s*(?:360|one|series))/, exclude: null }],
  ["Xbox 360", { filters: ["Xbox 360"], include: /xbox\s*360/, exclude: null }],
  ["Sega Mega Drive/Genesis", { filters: ["Mega Drive", "Genesis"], include: /mega\s*-?\s*drive|genesis/, exclude: /32x|mega\s*-?\s*cd|\bcd\b/ }],
  ["Sega Master System/Mark III", { filters: ["Master System"], include: /master\s*system|mark\s*iii/, exclude: null }],
  ["Sega Game Gear", { filters: ["Game Gear"], include: /game\s*gear/, exclude: null }],
  ["Sega CD", { filters: ["Sega CD", "Mega-CD"], include: /mega\s*-?\s*cd|sega\s*cd/, exclude: null }],
  ["Sega 32X", { filters: ["32X"], include: /\b32x\b/, exclude: null }],
  ["Sega Saturn", { filters: ["Saturn"], include: /\bsaturn\b/, exclude: null }],
  ["Dreamcast", { filters: ["Dreamcast"], include: /dreamcast/, exclude: null }],
  ["TurboGrafx-16/PC Engine", { filters: ["PC Engine", "TurboGrafx"], include: /pc\s*engine|turbo\s*grafx/, exclude: null }],
  ["Atari 2600", { filters: ["2600"], include: /\b2600\b/, exclude: null }],
];

export const PLATFORMS: ReadonlyMap<string, PlatformSpec> = new Map(PLATFORM_TABLE);
const PLATFORM_ORDER: readonly string[] = PLATFORM_TABLE.map(([name]) => name);

/** IGDB platform ids, for the per-platform search Hasheous runs on IGDB (the NES has two). */
export const IGDB_PLATFORM_IDS: Readonly<Record<string, readonly number[]>> = {
  "Nintendo Switch": [130], "Wii U": [41], Wii: [5], "Nintendo GameCube": [21], "Nintendo 64": [4],
  "Super Nintendo Entertainment System": [19], "Nintendo Entertainment System": [18, 99],
  "Family Computer Disk System": [51], "Game Boy": [33], "Game Boy Color": [22], "Game Boy Advance": [24],
  "Nintendo DS": [20], "Nintendo 3DS": [37], "Virtual Boy": [87], PlayStation: [7], "PlayStation 2": [8],
  "PlayStation 3": [9], "PlayStation Portable": [38], "PlayStation Vita": [46], Xbox: [11], "Xbox 360": [12],
  "Sega Mega Drive/Genesis": [29], "Sega Master System/Mark III": [64], "Sega Game Gear": [35], "Sega CD": [78],
  "Sega 32X": [30], "Sega Saturn": [32], Dreamcast: [23], "TurboGrafx-16/PC Engine": [86], "Atari 2600": [59],
};

const SW = ["Nintendo Switch"], WIIU = ["Wii U"], WII = ["Wii"], GC = ["Nintendo GameCube"];
const N64 = ["Nintendo 64"], SNES = ["Super Nintendo Entertainment System"];
const NES = ["Nintendo Entertainment System"], FDS = ["Family Computer Disk System"];
const GB = ["Game Boy"], GBC = ["Game Boy Color"], GBA = ["Game Boy Advance"];
const DS = ["Nintendo DS"], N3DS = ["Nintendo 3DS"], VB = ["Virtual Boy"];
const PS1 = ["PlayStation"], PS2 = ["PlayStation 2"], PS3 = ["PlayStation 3"], PSP = ["PlayStation Portable"], VITA = ["PlayStation Vita"];
const XBOX = ["Xbox"], X360 = ["Xbox 360"];
const MD = ["Sega Mega Drive/Genesis"], SMS = ["Sega Master System/Mark III"], GG = ["Sega Game Gear"];
const SCD = ["Sega CD"], S32X = ["Sega 32X"], SAT = ["Sega Saturn"], DC = ["Dreamcast"];
const PCE = ["TurboGrafx-16/PC Engine"], A2600 = ["Atari 2600"];

/**
 * ROM file extension → systems. Only extensions that name a system: disc images fit many and are
 * left to the folder or the emulator, and .wad is both a Wii channel and a Doom WAD.
 */
const PLATFORM_EXT: Readonly<Record<string, readonly string[]>> = {
  nsp: SW, nsz: SW, xci: SW, xcz: SW, nca: SW, nro: SW,
  wua: WIIU, wux: WIIU, wud: WIIU, rpx: WIIU,
  wbfs: WII, gcm: GC, rvz: [...GC, ...WII], gcz: [...GC, ...WII], ciso: [...GC, ...WII],
  z64: N64, n64: N64, v64: N64,
  sfc: SNES, smc: SNES, fig: SNES, swc: SNES,
  nes: NES, unf: NES, unif: NES, fds: FDS,
  gb: GB, gbc: GBC, gba: GBA,
  nds: DS, "3ds": N3DS, cia: N3DS, cci: N3DS, cxi: N3DS, "3dsx": N3DS,
  vb: VB, vboy: VB,
  cso: PSP, pbp: [...PSP, ...PS1],
  xbe: XBOX, xex: X360,
  md: MD, gen: MD, smd: MD, sms: SMS, gg: GG, "32x": S32X,
  cdi: DC, gdi: DC, pce: PCE, sgx: PCE, a26: A2600,
};

/** Files that are a game but don't name its system: they still mark which argument is the ROM. */
const ROMISH_EXT: ReadonlySet<string> = new Set([
  ...Object.keys(PLATFORM_EXT),
  "iso", "chd", "cue", "bin", "img", "m3u", "ecm", "mdf", "zip", "7z", "elf", "dol",
]);

/** ROM folder → systems, compared with case and punctuation dropped (EmuDeck, RetroDECK, ES-DE, Batocera). */
const PLATFORM_DIR: Readonly<Record<string, readonly string[]>> = {
  switch: SW, nintendoswitch: SW,
  wiiu: WIIU, wii: WII, gc: GC, ngc: GC, gamecube: GC, nintendogamecube: GC, n64: N64, nintendo64: N64,
  snes: SNES, sfc: SNES, snesna: SNES, supernintendo: SNES, superfamicom: SNES, nes: NES, famicom: NES, fds: FDS,
  gb: GB, gameboy: GB, gbc: GBC, gameboycolor: GBC, gba: GBA, gameboyadvance: GBA, nds: DS, nintendods: DS,
  n3ds: N3DS, "3ds": N3DS, nintendo3ds: N3DS, virtualboy: VB,
  psx: PS1, ps1: PS1, playstation: PS1, ps2: PS2, playstation2: PS2, ps3: PS3, playstation3: PS3, psp: PSP,
  psvita: VITA, vita: VITA, xbox: XBOX, xbox360: X360,
  genesis: MD, megadrive: MD, mastersystem: SMS, gamegear: GG, segacd: SCD, megacd: SCD, sega32x: S32X, "32x": S32X,
  saturn: SAT, dreamcast: DC, pcengine: PCE, tg16: PCE, turbografx16: PCE, atari2600: A2600,
};

/**
 * Emulator → systems, matched in file names only (a binary, launcher script, Flatpak id or
 * RetroArch core), never in folder names, where a user name could pass for one. First match wins,
 * so Slippi (a GameCube-only Dolphin) comes before Dolphin.
 */
const PLATFORM_EMU: ReadonlyArray<[RegExp, readonly string[]]> = [
  [/ryujinx|ryubing|yuzu|suyu|sudachi|citron|torzu|kenji-?nx|(?<![a-z0-9])eden(?![a-z])/, SW],
  [/cemu/, WIIU],
  [/slippi/, GC],
  [/dolphin|primehack/, [...GC, ...WII]],
  [/citra|lime3ds|azahar|panda3ds|mandarine/, N3DS],
  [/melonds|desmume|drastic|noods/, DS],
  [/gpsp/, GBA],
  [/mgba|vbam|vba-m|vba_next|visualboyadvance|skyemu/, [...GBA, ...GBC, ...GB]],
  [/gambatte|sameboy|gearboy|tgbdual/, [...GB, ...GBC]],
  [/snes9x|bsnes|mesen-s|supafaust/, SNES],
  [/nestopia|fceumm|fceux|punes|quicknes/, [...NES, ...FDS]],
  [/mupen64|simple64|parallel_n64|project64|rosalie|gopher64|(?<![a-z0-9])rmg(?![a-z])/, N64],
  [/duckstation|swanstation|pcsx_rearmed|pcsx-rearmed|pcsx-redux|pcsxr|beetle_psx|mednafen_psx|epsxe/, PS1],
  [/pcsx2|aethersx2|nethersx2|(?<![a-z0-9])play_libretro/, PS2],
  [/rpcs3/, PS3],
  [/ppsspp/, PSP],
  [/vita3k/, VITA],
  [/xemu/, XBOX],
  [/xenia/, X360],
  [/flycast|redream|reicast/, DC],
  [/yabause|kronos|yaba_?sanshiro|mednafen_saturn|beetle_saturn/, SAT],
  [/blastem/, MD],
  [/genesis_plus_gx|genesis-plus-gx|picodrive|kega|(?<![a-z0-9])gens(?![a-z])/, [...MD, ...SMS, ...GG, ...SCD, ...S32X]],
  [/mednafen_pce|beetle_pce|pce_fast/, PCE],
  [/mednafen_vb|beetle_vb/, VB],
  [/stella/, A2600],
];

/** Whether a Hasheous or IGDB platform name is one of `systems`. */
export function platformNameIs(name: unknown, systems: readonly string[]): boolean {
  const low = String(name ?? "").toLowerCase();
  return systems.some((s) => {
    const spec = PLATFORMS.get(s);
    return !!spec && spec.include.test(low) && !(spec.exclude?.test(low) ?? false);
  });
}

function inOrder(found: ReadonlySet<string>): string[] {
  return PLATFORM_ORDER.filter((p) => found.has(p));
}

/** A hint ("Nintendo GameCube|Wii", or free text such as "Sega Mega Drive") → the systems it names. */
export function platformsFromHint(hint: unknown): string[] {
  const named = new Set<string>();
  for (const raw of String(hint ?? "").split("|")) {
    const part = raw.trim();
    if (!part) continue;
    if (PLATFORMS.has(part)) named.add(part);
    else for (const p of PLATFORM_ORDER) if (platformNameIs(part, [p])) named.add(p);
  }
  return inOrder(named);
}

/**
 * A title as a search for Hasheous' IGDB proxy, which writes it into an IGDB query verbatim:
 * bracketed region and version tags dropped, and quotes, backslashes and semicolons blanked.
 */
export function searchTitle(title: unknown): string {
  let s = String(title ?? "").replace(/\s*[([][^)\]]*[)\]]/g, " ");
  s = s.replace(/["\\;]/g, " ");
  return [...s.replace(/\s+/g, " ").trim()].slice(0, 120).join("");
}

/** A command line's arguments, quoted or not, with Windows separators as forward slashes. */
export function launchTokens(s: unknown): string[] {
  const text = String(s ?? "").replaceAll("\\", "/");
  return [...text.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g)].map((m) => m[1] || m[2] || m[3] || "");
}

export interface Launch {
  exe: string;
  args: string;
  dir: string;
}

/**
 * The systems a shortcut's game can be for ([] when it doesn't say). The ROM's extension is the
 * strongest clue, then its folder, then the emulator; a later clue only narrows an earlier one, and
 * one that contradicts it is ignored.
 */
export function detectPlatform(launch: Launch | null | undefined): string[] {
  if (!launch || typeof launch !== "object") return [];
  const asText = (v: unknown, max: number) => (typeof v === "string" ? v.slice(0, max) : "");
  const exe = asText(launch.exe, 4096);
  const args = asText(launch.args, 8192);
  const start = asText(launch.dir, 4096);
  const byExt = new Set<string>();
  const byDir = new Set<string>();
  const names: string[] = [];
  for (const tok of [...launchTokens(exe), ...launchTokens(args)]) {
    const path = tok.trim().replace(/\/+$/, "");
    const base = (path.split("/").pop() ?? "").toLowerCase();
    const ext = base.includes(".") ? base.split(".").pop()! : "";
    if (!ROMISH_EXT.has(ext)) {
      names.push(base);
      continue;
    }
    for (const p of PLATFORM_EXT[ext] ?? []) byExt.add(p);
    const dirs = path.split("/").slice(0, -1).map((d) => d.toLowerCase().replace(/[^a-z0-9]/g, ""));
    const afterRoms: string[] = [];
    for (let i = 0; i < dirs.length - 1; i++) if (dirs[i] === "roms" || dirs[i] === "rom") afterRoms.push(dirs[i + 1]!);
    for (const d of afterRoms.length ? afterRoms : dirs.slice(-2)) for (const p of PLATFORM_DIR[d] ?? []) byDir.add(p);
  }
  names.push((start.replaceAll("\\", "/").replace(/\/+$/, "").split("/").pop() ?? "").toLowerCase());
  const haystack = names.join(" ");
  const emu = PLATFORM_EMU.find(([re]) => re.test(haystack));
  const byEmu = new Set<string>(emu ? emu[1] : []);
  let found = new Set<string>();
  for (const clue of [byExt, byDir, byEmu]) {
    if (!clue.size) continue;
    if (!found.size) found = new Set(clue);
    else if ([...found].some((p) => clue.has(p))) found = new Set([...found].filter((p) => clue.has(p)));
  }
  return inOrder(found);
}

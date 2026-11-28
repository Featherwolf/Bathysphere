// SPDX-License-Identifier: MIT
/**
 * The host's icon set (SPEC §6.7): stroke icons on a 24x24 grid, drawn in the node's text colour
 * (`stroke: currentColor`). Plugins cannot supply SVG; an `asset:` icon is a raster image the host
 * serves re-encoded (§6.4). Icons are built with createElementNS and path data only.
 */

const c = (cx: number, cy: number, r: number): string => `M${cx - r} ${cy}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0`;
const Q = "M9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.6.3-1 .9-1 1.6V14M12 17v.5";

export const ICON_PATHS: Readonly<Record<string, string>> = Object.freeze({
  add: "M12 5v14M5 12h14",
  remove: "M5 12h14",
  check: "M5 13l4 4L19 7",
  close: "M6 6l12 12M18 6L6 18",
  "chevron-left": "M15 5l-7 7 7 7",
  "chevron-right": "M9 5l7 7-7 7",
  "chevron-up": "M5 15l7-7 7 7",
  "chevron-down": "M5 9l7 7 7-7",
  "external-link": "M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5",
  copy: "M9 9h11v11H9zM15 9V4H4v11h5",
  refresh: "M20 11a8 8 0 1 0-2.3 5.7M20 4v7h-7",
  settings: `${c(12, 12, 3)}${c(12, 12, 7)}M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1`,
  info: `${c(12, 12, 9)}M12 11v6M12 7.5v.5`,
  warning: "M12 3L2 20h20zM12 9v5M12 17v.5",
  error: `${c(12, 12, 9)}M9 9l6 6M15 9l-6 6`,
  help: `${c(12, 12, 9)}${Q}`,
  search: `${c(11, 11, 6)}M15.5 15.5L20 20`,
  filter: "M4 5h16l-6 8v6l-4-2v-4z",
  edit: "M4 20h4L19 9l-4-4L4 16zM14 6l4 4",
  trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6",
  download: "M12 4v12M7 11l5 5 5-5M5 20h14",
  upload: "M12 20V8M7 13l5-5 5 5M5 4h14",
  lock: "M6 11h12v9H6zM8 11V8a4 4 0 0 1 8 0v3",
  unlock: "M6 11h12v9H6zM8 11V8a4 4 0 0 1 7.5-2",
  eye: `M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z${c(12, 12, 3)}`,
  "eye-off":
    "M3 3l18 18M10.6 5.1A10 10 0 0 1 12 5c6 0 10 7 10 7a17 17 0 0 1-3 3.6M6.6 6.6C3.8 8.4 2 12 2 12s4 7 10 7a9.6 9.6 0 0 0 5.4-1.6M9.9 9.9a3 3 0 0 0 4.2 4.2",
  link: "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
  terminal: "M4 6l6 6-6 6M12 18h8",
  folder: "M3 6h6l2 2h10v11H3z",
  file: "M6 3h8l5 5v13H6zM14 3v5h5",
  image: `M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4${c(15.5, 9, 1.5)}`,
  video: "M3 6h13v12H3zM16 10l5-3v10l-5-3",
  play: "M7 4l13 8-13 8z",
  pause: "M7 5h3v14H7zM14 5h3v14h-3z",
  stop: "M6 6h12v12H6z",
  volume: "M4 9h4l5-4v14l-5-4H4zM16 9a4 4 0 0 1 0 6M18.5 6.5a8 8 0 0 1 0 11",
  mute: "M4 9h4l5-4v14l-5-4H4zM16 9l5 6M21 9l-5 6",
  fullscreen: "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5",
  "thumbs-up": "M7 10v10H4V10zM7 10l4-7a2 2 0 0 1 2 2v4h6a2 2 0 0 1 2 2l-2 7a2 2 0 0 1-2 2H7",
  "thumbs-down": "M7 14V4H4v10zM7 14l4 7a2 2 0 0 0 2-2v-4h6a2 2 0 0 0 2-2l-2-7a2 2 0 0 0-2-2H7",
  star: "M12 3l2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.3 6.4 20.2l1.1-6.2L3 9.6l6.2-.9z",
  clock: `${c(12, 12, 9)}M12 7v5l3 3`,
  calendar: "M4 6h16v14H4zM4 10h16M8 3v5M16 3v5",
  news: "M4 5h13v14H6a2 2 0 0 1-2-2zM17 9h3v8a2 2 0 0 1-2 2M7 9h7M7 13h7M7 16h4",
  globe: `${c(12, 12, 9)}M3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18`,
  home: "M3 11l9-7 9 7M5 10v10h5v-6h4v6h5V10",
  gamepad: "M7 8h10a4 4 0 0 1 4 4v1a3 3 0 0 1-5.4 1.8L14.5 14h-5l-1.1.8A3 3 0 0 1 3 13v-1a4 4 0 0 1 4-4zM8 10v4M6 12h4M15.5 11v.5M17.5 13v.5",
  battery: "M3 8h15v8H3zM20 11h1v2h-1M6 10.5v3M9 10.5v3",
  bolt: "M13 3L5 14h6l-1 7 8-11h-6z",
  cpu: "M7 7h10v10H7zM10 10h4v4h-4zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4",
  gpu: `M3 7h15v10H3zM18 10h3M18 14h3M6 17v3M10 17v3${c(10.5, 12, 2.5)}`,
  fan: `${c(12, 12, 1.5)}M12 10.5C12 6 13 3 15.5 3S18 6 13.5 10.5M13.5 12c4.5 0 7.5 1 7.5 3.5S18 18 13.5 13.5M12 13.5c0 4.5-1 7.5-3.5 7.5S6 18 10.5 13.5M10.5 12C6 12 3 11 3 8.5S6 6 10.5 10.5`,
  thermometer: "M10 4a2 2 0 0 1 4 0v10a4 4 0 1 1-4 0zM12 9v7",
  "deck-verified": `${c(12, 12, 9)}M8 12l3 3 5-6`,
  "deck-playable": `${c(12, 12, 9)}M12 8v5M12 16v.5`,
  "deck-unsupported": `${c(12, 12, 9)}M6 18L18 6`,
  "deck-unknown": `${c(12, 12, 9)}${Q}`,
});

const SVG_NS = "http://www.w3.org/2000/svg";

/** An `<svg>` for a §6.7 icon name, or `null` for a name outside the set. */
export function iconSvg(doc: Document, name: string): SVGSVGElement | null {
  const d = Object.prototype.hasOwnProperty.call(ICON_PATHS, name) ? ICON_PATHS[name] : undefined;
  if (d === undefined) return null;
  const svg = doc.createElementNS(SVG_NS, "svg") as SVGSVGElement;
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", "bs-icon");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  svg.setAttribute("data-icon", name);
  const path = doc.createElementNS(SVG_NS, "path");
  path.setAttribute("d", d);
  svg.appendChild(path);
  return svg;
}

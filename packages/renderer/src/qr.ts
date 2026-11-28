// SPDX-License-Identifier: MIT
/**
 * QR codes for the URLs the host shows (§5.3 openUrl sheet, §8.3 Run-this-yourself steps), so the
 * user can open them on a phone. Drawn as one SVG path of dark modules on a light square with the
 * standard 4-module quiet zone, dark on light in both themes (scanners need it). Encoder:
 * vendor/qrcodegen.ts (Project Nayuki, MIT), error correction level M or higher.
 */
import { Ecc, QrCode } from "./vendor/qrcodegen.js";

const SVG_NS = "http://www.w3.org/2000/svg";
const QUIET = 4;

/** The dark modules of `text` (row-major, `size` × `size`), or `null` when it does not fit a QR code. */
export function qrModules(text: string): { size: number; dark: boolean[] } | null {
  let code: QrCode;
  try {
    code = QrCode.encodeText(text, Ecc.MEDIUM);
  } catch {
    return null;
  }
  const dark: boolean[] = [];
  for (let y = 0; y < code.size; y++) for (let x = 0; x < code.size; x++) dark.push(code.getModule(x, y));
  return { size: code.size, dark };
}

/** An `<svg>` QR code of `text` labelled `label`, or `null` when it does not fit one. */
export function qrSvg(doc: Document, text: string, label: string): SVGSVGElement | null {
  const m = qrModules(text);
  if (!m) return null;
  const n = m.size + QUIET * 2;
  let d = "";
  for (let y = 0; y < m.size; y++) {
    for (let x = 0; x < m.size; x++) {
      // One run of dark modules per path segment keeps the path short.
      if (!m.dark[y * m.size + x] || (x > 0 && m.dark[y * m.size + x - 1])) continue;
      let w = 1;
      while (x + w < m.size && m.dark[y * m.size + x + w]) w++;
      d += `M${x + QUIET} ${y + QUIET}h${w}v1h${-w}z`;
    }
  }
  const svg = doc.createElementNS(SVG_NS, "svg") as SVGSVGElement;
  svg.setAttribute("class", "bs-qr");
  svg.setAttribute("viewBox", `0 0 ${n} ${n}`);
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", label);
  svg.setAttribute("shape-rendering", "crispEdges");
  const bg = doc.createElementNS(SVG_NS, "rect");
  bg.setAttribute("width", String(n));
  bg.setAttribute("height", String(n));
  bg.setAttribute("fill", "#fff");
  const path = doc.createElementNS(SVG_NS, "path");
  path.setAttribute("d", d);
  path.setAttribute("fill", "#000");
  svg.append(bg, path);
  return svg;
}

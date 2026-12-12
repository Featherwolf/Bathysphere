// SPDX-License-Identifier: GPL-2.0-or-later
// shim-l3's own pieces, exposed on window.__probe for tests that run them in a page: the resolver's,
// run over data in a blank page (the real steamui stylesheets, loaded as constructed stylesheets
// with every network request refused), the game-page slot's hit test, run on the fake page's
// slot, and the paint budget, run on mounts a test draws.
import { slotHitTest } from "../../src/points/gamepage";
import { budget } from "../../src/render/budget";
import { selectorClasses } from "../../src/resolver";
import { scan, wantOf, markerSet } from "../../src/tokens";

(window as unknown as Record<string, unknown>)["__probe"] = {
  selectorClasses: (): string[] => [...selectorClasses([document])],
  scan: (src: string, markers: { strings?: string[]; props?: string[]; contains?: string[] }): string[] => [...scan(src, wantOf([markerSet(markers)]))],
  slotHitTest,
  budget,
};

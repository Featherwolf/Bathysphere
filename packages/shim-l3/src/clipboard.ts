// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The host Copy buttons drawn in Steam (a "Run this yourself" step's command, and a `code` node's
// once enabled; §6.2, D-COPY-PATH). The surface reports the copy to hostd first
// (`copy.done {plugin}`, surfaces.ts), so plugins' `clipboard.write` is refused for the next 60 s
// before the text lands (§5.3), and then writes the text here, in the document the surface is
// drawn in: the async Clipboard API, else a selected transient textarea and `execCommand("copy")`
// (the Clipboard API needs a focused document, which a Steam window drawn over by gamescope may
// not be). Whether either works in Steam's windows waits for the device run; until it shows they
// do, `code` nodes keep Copy off (render/preprocess.ts).

/** Write `text` to the clipboard from `doc`'s window. Resolves whether it was written. */
export async function writeClipboard(doc: Document, text: string): Promise<boolean> {
  let clip: { writeText?: unknown } | null = null;
  try {
    clip = (doc.defaultView?.navigator?.clipboard as { writeText?: unknown } | undefined) ?? null;
  } catch {
    clip = null;
  }
  if (clip && typeof clip.writeText === "function") {
    try {
      await (clip.writeText as (t: string) => Promise<void>).call(clip, text);
      return true;
    } catch {
      // not focused, or refused: try the selection
    }
  }
  return copyBySelection(doc, text);
}

function copyBySelection(doc: Document, text: string): boolean {
  let ta: HTMLTextAreaElement | null = null;
  const before = doc.activeElement as (Element & { focus?: (o?: FocusOptions) => void }) | null;
  try {
    const parent = doc.body ?? doc.documentElement;
    if (!parent || typeof doc.execCommand !== "function") return false;
    ta = doc.createElement("textarea");
    ta.value = text;
    ta.setAttribute("readonly", "");
    ta.setAttribute("aria-hidden", "true");
    ta.style.position = "fixed";
    ta.style.top = "0";
    ta.style.left = "0";
    ta.style.width = "1px";
    ta.style.height = "1px";
    ta.style.opacity = "0";
    parent.appendChild(ta);
    ta.select();
    return doc.execCommand("copy") === true;
  } catch {
    return false;
  } finally {
    ta?.remove();
    try {
      if (before && before !== doc.activeElement && typeof before.focus === "function") before.focus({ preventScroll: true });
    } catch {
      // the element is gone
    }
  }
}

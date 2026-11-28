// SPDX-License-Identifier: MIT
/** `ui.*` (§5.3): refresh, host dialogs, modals and the open-URL sheet, through the host. */
import { parseWebUrl } from "../rules.js";
import type { MethodImpl } from "./broker.js";

export const uiMethods: Record<string, MethodImpl> = {
  "ui.refresh": async (p, ctx) => {
    if (!ctx.host.instanceOpen(p.surface as string, p.id as string, p.inst as number)) {
      ctx.fail("EINVAL", `${String(p.surface)} "${String(p.id)}" instance ${String(p.inst)} is not open`);
    }
    await ctx.host.refreshInstance(p.surface as string, p.id as string, p.inst as number);
    return {};
  },
  "ui.confirm": async (p, ctx) => {
    const answer = await ctx.host.openDialog({
      kind: "confirm",
      title: p.title as string,
      body: p.body as string,
      ...(p.lines !== undefined ? { lines: p.lines as string[] } : {}),
      ok: p.ok as string,
      ...(p.cancel !== undefined ? { cancel: p.cancel as string } : {}),
      ...(p.destructive !== undefined ? { destructive: p.destructive as boolean } : {}),
    });
    return answer === true;
  },
  "ui.details": async (p, ctx) => {
    await ctx.host.openDialog({ kind: "details", title: p.title as string, body: p.body as string, ...(p.lines !== undefined ? { lines: p.lines as string[] } : {}) });
    return {};
  },
  "ui.modal.open": (p, ctx) => ({ modalId: ctx.host.openModal(p.surface as string, p.id as string, p.inst as number, p.tree) }),
  "ui.modal.close": (p, ctx) => {
    ctx.host.closeModal(p.modalId as string);
    return {};
  },
  "ui.openUrl": async (p, ctx) => {
    const url = p.url as string;
    const u = parseWebUrl(url, 2048);
    if (typeof u === "string") return ctx.fail("EINVAL", `\`url\`: ${u}`);
    if (!ctx.host.anySurfaceOpen()) ctx.fail("EINVAL", "ui.openUrl needs an open surface of the plugin");
    if (!ctx.host.consumeActivation("ui.openUrl", 2000)) ctx.fail("EPERM", "ui.openUrl needs a fresh user action (within 2 s)");
    const firstTime = !ctx.state.openUrlApproved.has(u.host);
    const confirm = firstTime || /[?#]/.test(u.tail) || Buffer.byteLength(url) > 200;
    const opened = (await ctx.host.openDialog({ kind: "openUrl", url, confirm })) === true;
    if (opened) {
      if (confirm) ctx.state.openUrlApproved.add(u.host);
      ctx.state.openedUrls.push(url);
    }
    return { opened };
  },
};

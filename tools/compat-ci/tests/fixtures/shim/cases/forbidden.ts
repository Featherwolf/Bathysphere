// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Forbidden even in L3 files.
export const a = (s: string) => eval(s);
export const b = new Function("return 1");
export function leak(token: string) {
  (window as any).bathysToken = token;
  window.hostdToken = token;
  sessionStorage.setItem("bathys-token", token);
}
export const c = () => setTimeout("alert(1)", 1);

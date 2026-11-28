// SPDX-License-Identifier: MIT
// The SDK's conformance plugin (packages/sdk/scripts/fixtures/sdk-sample.tsx), registered as a
// real plugin, plus one test-only invoke, `test.exerciseHost {parent}`, that runs its
// `exerciseHost(parent)` (every host.* broker wrapper, in order) and answers with each call's
// outcome as the plugin saw it.
import { exerciseHost, register } from "../../../sdk/scripts/fixtures/sdk-sample.js";

declare const __bathys: { onInvoke(h: (m: string, p: any) => unknown): void };

const handle = register();
__bathys.onInvoke((method: string, params: any) => {
  if (method === "test.exerciseHost") {
    return exerciseHost(params.parent).then(
      () => ({ done: true }),
      (e: any) => ({ done: false, code: e?.code ?? null, message: String(e?.message ?? e) }),
    );
  }
  return handle.dispatch(method, params);
});

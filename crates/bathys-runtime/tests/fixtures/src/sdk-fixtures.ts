// SPDX-License-Identifier: MIT
// Entry for the `sdk-fixtures` bundle: the SDK's own fixture plugin
// (packages/sdk/scripts/fixtures/sdk-sample.tsx), registered as a real plugin. Two extra invoke
// methods let the runtime test replay packages/sdk/scripts/gen-fixtures.mjs exactly:
// `test.renders` returns the sample's RENDERS table, and `test.exerciseHost {surface, id, inst}`
// runs its `exerciseHost(parent)` (every host.* broker wrapper), so the calls on the wire can be
// compared with schemas/fixtures/broker/sdk-calls.json.
import { RENDERS, exerciseHost, register } from "../../../../../packages/sdk/scripts/fixtures/sdk-sample.js";

const handle = register();
__bathys.onInvoke((method: string, params: any) => {
  if (method === "test.renders") return RENDERS;
  if (method === "test.exerciseHost") return exerciseHost(params).then(() => ({}));
  return handle.dispatch(method, params);
});

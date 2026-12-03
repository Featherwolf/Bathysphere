// SPDX-License-Identifier: MIT
/**
 * `scheduler` for react-reconciler in a `--decky` bundle (SPEC §5.6: every update renders in a
 * microtask of the turn that caused it, never through Scheduler's timers, which in the sandbox would
 * each be a `timer.set` round trip to the host). A task runs to completion in a microtask.
 */
type Task = { run: ((didTimeout: boolean) => unknown) | null };

export const unstable_ImmediatePriority = 1;
export const unstable_UserBlockingPriority = 2;
export const unstable_NormalPriority = 3;
export const unstable_IdlePriority = 5;
export const unstable_now = () => Date.now();
export const unstable_shouldYield = () => false;
export const unstable_requestPaint = () => {};

export function unstable_scheduleCallback(_priority: number, run: Task["run"]): Task {
  const task: Task = { run };
  queueMicrotask(() => {
    while (task.run) {
      const next = task.run(false);
      task.run = typeof next === "function" ? (next as Task["run"]) : null;
    }
  });
  return task;
}

export const unstable_cancelCallback = (task: Task) => {
  task.run = null;
};

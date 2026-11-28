;; SPDX-License-Identifier: GPL-2.0-or-later
;; Selftest `alloc=<n>`: grow linear memory and touch every new page, so the store limit (and,
;; under a scope, the cgroup) is exercised with real resident memory.
(module
  (memory (export "memory") 0)
  ;; Grow by $pages 64 KiB pages; return the old size in pages, or -1 if the grow was refused.
  (func (export "grow") (param $pages i32) (result i32)
    (local $old i32)
    (local.set $old (memory.grow (local.get $pages)))
    (if (i32.ne (local.get $old) (i32.const -1))
      (then
        (memory.fill
          (i32.mul (local.get $old) (i32.const 65536))
          (i32.const 0xa5)
          (i32.mul (local.get $pages) (i32.const 65536)))))
    (local.get $old)))

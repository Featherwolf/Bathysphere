;; SPDX-License-Identifier: GPL-2.0-or-later
;; Selftest `spin=<s>`: busy-loop in wasm for $ms milliseconds without touching stdin, so the
;; runaway watchdog must stop it once it has run longer than its limit.
(module
  (import "bathys" "now_ms" (func $now (result i64)))
  (func (export "spin") (param $ms i64)
    (local $end i64)
    (local.set $end (i64.add (call $now) (local.get $ms)))
    (loop $again
      (br_if $again (i64.lt_u (call $now) (local.get $end))))))

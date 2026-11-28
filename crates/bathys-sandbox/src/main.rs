// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-sandbox`: the wasmtime host that runs inside one plugin sandbox (SPEC §5.1).

fn main() {
    bathys_sandbox::exec::main()
}

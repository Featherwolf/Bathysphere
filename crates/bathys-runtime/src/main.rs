// SPDX-License-Identifier: MIT
//! `bathys-runtime`: the plugin runtime binary (SPEC §5.2). See the library docs.

use std::io::{self, BufReader};

/// The system allocator, ending the runtime with its out-of-memory exit when code that allocates
/// infallibly (the `url` crate) runs out of linear memory (see `alloc::fatal_on_failure`).
#[global_allocator]
static ALLOCATOR: bathys_runtime::alloc::ProcessAllocator = bathys_runtime::alloc::ProcessAllocator;

fn main() {
    let opts = match bathys_runtime::parse_args(std::env::args().skip(1)) {
        Ok(o) => o,
        Err((text, code)) => {
            if code == 0 {
                println!("{text}");
            } else {
                eprintln!("{text}");
            }
            std::process::exit(code);
        }
    };
    let stdin = BufReader::with_capacity(64 * 1024, io::stdin().lock());
    let code = bathys_runtime::run(&opts, stdin, Box::new(io::stdout().lock()), &mut io::stderr());
    std::process::exit(code);
}

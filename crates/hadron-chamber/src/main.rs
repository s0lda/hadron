//! The chamber: Hadron's viewer binary entrypoint.
//!
//! All crate modules live in the `hadron` library target (`src/lib.rs`) so `--lib`
//! and `--bin hadron` share a single compilation unit and can never drift.

fn main() {
    hadron::launcher::run_cli();
}

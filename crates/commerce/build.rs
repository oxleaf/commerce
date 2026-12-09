//! Recompiles the crate when a migration is added, changed or renamed: `migrations!` reads the
//! directory at compile time, and Cargo does not watch it on its own.

fn main() {
    println!("cargo::rerun-if-changed=database/migrations");
}

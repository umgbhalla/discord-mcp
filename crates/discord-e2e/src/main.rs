//! Pantheon end-to-end harness (`docs/target/E2E.md`).
//!
//! The command entry point (`setup`, `run`, `report`) is not wired yet; lane d9 owns it.
//! The modules in this directory are not compiled until that entry point declares them.

fn main() {
    eprintln!(
        "discord-e2e: the setup/run/report entry point is not implemented yet (see docs/target/E2E.md)"
    );
    std::process::exit(2);
}

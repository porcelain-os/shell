//! porcelain-password: starts with the session, waits for polkit's questions, and opens the
//! window for each. It never has a password, and nothing wakes it while nobody asks.

use porcelain_password::{agent::Agent, seal};

fn main() -> anyhow::Result<()> {
    seal::seal();
    if !seal::is_the_service() {
        anyhow::bail!("this starts with the session, not by hand");
    }
    seal::read_as_the_person();
    Agent::new()?.run()
}

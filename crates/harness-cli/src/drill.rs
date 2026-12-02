//! `harness drill`: pulls each of the harness's brakes on purpose and prints
//! whether it worked (see `harness_agents::drill`).

use anyhow::{bail, Context, Result};
use harness_agents::drill;

/// Runs every drill and prints one line per drill. Fails when a brake failed,
/// so a script can tell.
pub(crate) async fn drill() -> Result<()> {
    // The process drills start this very program as their pretend agent.
    let program = std::env::current_exe().context("cannot find the harness program itself")?;
    println!("Fire drill: a pretend agent misbehaves, the harness must stop it.");
    let results = drill::run_all(&program).await;
    for result in &results {
        println!("{result}");
    }
    let failed = results.iter().filter(|result| !result.passed()).count();
    if failed > 0 {
        bail!(
            "{failed} of {} brakes did not work; please report it",
            results.len()
        );
    }
    println!("All {} brakes work.", results.len());
    Ok(())
}

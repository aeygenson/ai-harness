//! Starting the blind judge on one run's materials (see
//! `harness_core::eval::judge` for what it sees and writes).

use std::fs;

use harness_core::config::Config;
use harness_core::eval::judge::{self, Materials};
use harness_core::eval::session::{Session, NO_JUDGE};
use harness_core::git::{Repo, HARNESS_DIR};
use harness_core::retro::suggest::RULES_OF;
use harness_core::task::agent::{AgentRunner, RoleJob, RunEnd};
use harness_core::task::stop_request::StopRequest;

use super::Agents;
use crate::build::{build_agent, AgentChoice};
use crate::{AnyAgent, MockAgent};

/// The judge's points and reason for one run, from 0 to what the probes
/// leave (`10 - probe_weight`). Check runs without a judge give 0 points
/// and [`NO_JUDGE`].
///
/// # Errors
///
/// The judge could not be built or started, or wrote no valid score; the
/// run then does not count.
pub(super) async fn score(
    agents: &Agents,
    session: &Session,
    config: &Config,
    materials: &Materials<'_>,
    label: &str,
) -> Result<(f64, String), String> {
    let agent = match agents {
        Agents::Mock { judge: None } => return Ok((0.0, NO_JUDGE.to_string())),
        Agents::Mock { judge: Some(step) } => {
            AnyAgent::Mock(MockAgent::new().then(RULES_OF, step.clone()))
        }
        Agents::Live => build_agent(
            config,
            &AgentChoice {
                who: "the eval's judge",
                agent: session.plan.judge,
                model: None,
                effort: None,
                // The rules of the security role: it only reads.
                role: RULES_OF,
                extra_commands: &[],
            },
            Vec::new(),
            Vec::new(),
        )
        .map_err(|e| e.to_string())?,
    };
    // Its own folder with only the materials: nothing tells it the condition.
    let folder = tempfile::tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
    let repo = Repo::init(folder.path()).map_err(|e| e.to_string())?;
    judge::write_materials(folder.path(), materials).map_err(|e| e.to_string())?;
    repo.commit_all("materials for the judge")
        .map_err(|e| e.to_string())?;
    let inbox = folder.path().join(HARNESS_DIR).join("inbox");
    fs::create_dir_all(&inbox).map_err(|e| e.to_string())?;
    let max = 10 - session.plan.rule.probe_weight;
    let job = RoleJob {
        task_id: format!("{}-{label}", session.id),
        round: 1,
        role: RULES_OF,
        project_dir: folder.path().to_path_buf(),
        prompt: judge::prompt(session.frozen.role, max, &inbox),
        output_dir: inbox.clone(),
        stop: StopRequest::new(),
        start_after: std::time::Duration::ZERO,
    };
    let outcome = agent.run(&job).await;
    if outcome.end != RunEnd::Succeeded {
        return Err(format!("the judge did not finish: {:?}", outcome.end));
    }
    judge::read_score(&inbox, max)
}

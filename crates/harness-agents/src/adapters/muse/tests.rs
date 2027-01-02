//! Tests of the Muse Code adapter: the command, its settings folder and a whole run.

use super::*;
use harness_core::task::agent::RunEnd;

fn job(role: Role) -> RoleJob {
    RoleJob {
        task_id: "task-001".into(),
        round: 1,
        role,
        project_dir: PathBuf::from("/work/app"),
        prompt: "do it".into(),
        output_dir: PathBuf::from("/work/app/.harness/runs/task-001/inbox"),
        stop: harness_core::task::stop_request::StopRequest::new(),
        start_after: std::time::Duration::ZERO,
    }
}

fn args(command: &Command) -> Vec<String> {
    command
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// The argument right after `flag`.
fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

fn env(command: &Command, name: &str) -> Option<String> {
    command
        .get_envs()
        .find(|(k, _)| *k == name)
        .and_then(|(_, v)| v)
        .map(|v| v.to_string_lossy().into_owned())
}

#[test]
fn muse_runs_headless_in_the_project_with_its_own_config() {
    let settings = RoleSettings::default()
        .with_model(Role::Tester, "muse-wonder-1.0")
        .with_effort(Role::Tester, "medium");
    let muse = Muse::new(settings);
    let command = muse.command(&job(Role::Tester), Path::new("/tmp/cfg"));
    let args = args(&command);
    assert_eq!(&args[..2], ["exec", "--json"]);
    assert_eq!(after(&args, "--workspace"), Some("/work/app"));
    assert_eq!(after(&args, "--approval-mode"), Some("never"));
    assert_eq!(after(&args, "--model"), Some("muse-wonder-1.0"));
    assert_eq!(after(&args, "--reasoning-effort"), Some("medium"));
    let prompt = PathBuf::from(after(&args, "--prompt-file").unwrap());
    assert_eq!(prompt, Path::new("/tmp/cfg").join(PROMPT_FILE));
    assert!(!args.contains(&"do it".to_string()), "{args:?}");
    for flag in [
        "--disable-request-user-input",
        "--no-foreign-personal-context",
    ] {
        assert!(args.contains(&flag.to_string()), "{args:?}");
    }
    assert_eq!(
        env(&command, "XDG_CONFIG_HOME").as_deref(),
        Some("/tmp/cfg")
    );
}

#[test]
fn meta_never_trains_on_the_code_and_guardrails_stay_on() {
    let muse = Muse::new(RoleSettings::default());
    for role in [
        Role::Architect,
        Role::Developer,
        Role::Tester,
        Role::Security,
    ] {
        let args = args(&muse.command(&job(role), Path::new("/c")));
        assert_eq!(after(&args, "--contributor-mode"), Some("off"), "{role:?}");
        for flag in ["--yolo", "--disable-sandbox", "--trust-workspace"] {
            assert!(!args.contains(&flag.to_string()), "{role:?}: {args:?}");
        }
    }
}

#[test]
fn only_roles_with_network_reach_it() {
    let muse = Muse::new(RoleSettings::default());
    let network = |role| {
        after(
            &args(&muse.command(&job(role), Path::new("/c"))),
            "--sandbox-network",
        )
        .map(str::to_string)
    };
    assert_eq!(network(Role::Architect).as_deref(), Some("restricted"));
    assert_eq!(network(Role::Developer).as_deref(), Some("unrestricted"));
    assert_eq!(network(Role::Tester).as_deref(), Some("unrestricted"));
    assert_eq!(network(Role::Security).as_deref(), Some("unrestricted"));
}

#[test]
fn without_a_choice_muse_picks_its_own_model_and_effort() {
    let args =
        args(&Muse::new(RoleSettings::default()).command(&job(Role::Tester), Path::new("/c")));
    assert!(after(&args, "--model").is_none(), "{args:?}");
    assert!(after(&args, "--reasoning-effort").is_none(), "{args:?}");
}

#[test]
fn the_config_folder_holds_only_our_settings_and_the_prompt_and_is_deleted() {
    let parent = tempfile::tempdir().unwrap();
    let muse = Muse::new(RoleSettings::default()).with_config_parent(parent.path());
    let dir = muse.prepare_config(Role::Security, "check it").unwrap();
    assert!(dir.path().starts_with(parent.path()));
    let path = dir.path().to_path_buf();
    let mut names: Vec<String> = fs::read_dir(&path)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["muse", PROMPT_FILE]);
    assert_eq!(
        fs::read_to_string(path.join(PROMPT_FILE)).unwrap(),
        "check it"
    );
    let settings = fs::read_to_string(path.join("muse/settings.json")).unwrap();
    assert!(settings.contains("\"schema_version\": 1"), "{settings}");
    drop(dir);
    assert!(!path.exists());
}

#[tokio::test]
async fn a_run_succeeds_on_a_completed_event_and_fails_with_muses_message() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    // A fake Muse: needs its settings file and the prompt file.
    let program = harness_fake::install(
        &bin,
        "muse",
        "need-file ${XDG_CONFIG_HOME}/muse/settings.json else 2\n\
         need-text ${after:--prompt-file} do it else 3\n\
         print {\"payload_type\":\"run.model.configured\",\"payload\":{\"model_id\":\"muse-spark-1.2\"}}\n\
         print {\"payload_type\":\"run.terminal.completed\",\"payload\":{\"terminal\":\"completed\",\"text\":\"all done\"}}\n",
    );
    let mut job = job(Role::Tester);
    job.project_dir = dir.path().to_path_buf();
    let muse = Muse::new(RoleSettings::default())
        .with_program(&program)
        .with_config_parent(dir.path().join("tmp"));
    let outcome = muse.run(&job).await;
    assert_eq!(outcome.end, RunEnd::Succeeded, "{}", outcome.log);
    assert!(outcome.log.contains("all done"), "{}", outcome.log);
    assert!(outcome.log.starts_with("agent: muse"), "{}", outcome.log);

    harness_fake::install(&bin, "muse", "eprint Error: not signed in\nexit 1\n");
    let outcome = muse.run(&job).await;
    let RunEnd::Failed(message) = outcome.end else {
        panic!("expected a failed run: {:?}", outcome.end);
    };
    assert!(message.contains("not signed in"), "{message}");

    // A used-up subscription pauses the task, whatever words Muse prints.
    harness_fake::install(
        &bin,
        "muse",
        "print {\"payload_type\":\"run.usage\",\"payload\":{\"allowance\":{\"weekly\":{\"used_percent\":100}}}}\n\
         exit 1\n",
    );
    assert_eq!(muse.run(&job).await.end, RunEnd::UsageLimit);
}

#[test]
fn git_refuses_a_push_from_a_role_but_still_fetches() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str], cwd: &Path| {
        Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap()
    };
    let remote = dir.path().join("remote.git");
    let work = dir.path().join("work");
    fs::create_dir(&work).unwrap();
    assert!(git(&["init", "-q", "--bare", "remote.git"], dir.path())
        .status
        .success());
    assert!(git(&["init", "-q"], &work).status.success());
    // `file:///home/...` on Linux and macOS, `file:///C:/...` on Windows.
    let path = harness_platform::path::slashed(&remote);
    let url = format!("file:///{}", path.trim_start_matches('/'));
    assert!(git(&["remote", "add", "origin", &url], &work)
        .status
        .success());
    let commit = git(
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
        &work,
    );
    assert!(commit.status.success());

    let mut push = Command::new("git");
    config::refuse_push(&mut push);
    let pushed = push
        .args(["push", "origin", "HEAD:main"])
        .current_dir(&work)
        .output()
        .unwrap();
    assert!(!pushed.status.success());
    // Without the refusal the same push goes through, so the test means something.
    assert!(git(&["push", "-q", "origin", "HEAD:main"], &work)
        .status
        .success());
    let mut fetch = Command::new("git");
    config::refuse_push(&mut fetch);
    let fetched = fetch
        .args(["fetch", "origin"])
        .current_dir(&work)
        .output()
        .unwrap();
    assert!(
        fetched.status.success(),
        "{}",
        String::from_utf8_lossy(&fetched.stderr)
    );
}

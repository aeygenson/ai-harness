//! A whole ACP conversation with a fake agent that answers like Gemini CLI
//! does: the fake prints the protocol's lines and saves what the harness sent.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use harness_core::config::{AcpConfig, AcpRoleConfig};
use harness_core::mcp::McpServer;
use harness_core::secret::Secret;
use harness_core::task::agent::{AgentRunner, RoleJob, RunEnd};
use harness_core::task::handoff::Role;
use harness_core::task::stop_request::StopRequest;
use serde_json::Value;

use super::Acp;
use crate::adapters::gemini::{Gemini, LOGIN_FILE, SETTINGS_DIR};
use crate::role_settings::RoleSettings;

const HELLO: &str = r#"{"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1,"authMethods":[]}}"#;
const SESSION: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"sessionId":"s1"}}"#;
const UPDATE: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Working on it"}}}}"#;
const ASK_PUSH: &str = r#"{"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1","title":"git push https://key-12345678@host","kind":"execute","rawInput":{"command":"git push https://key-12345678@host"}},"options":[{"optionId":"yes","name":"Allow","kind":"allow_once"},{"optionId":"no","name":"Reject","kind":"reject_once"}]}}"#;
const ASK_LS: &str = r#"{"jsonrpc":"2.0","id":"p2","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t2","title":"ls -la","kind":"execute","rawInput":{"command":"ls -la"}},"options":[{"optionId":"once","name":"Allow once","kind":"allow_once"},{"optionId":"reject","name":"Reject","kind":"reject_once"}]}}"#;
const ASK_FILE: &str = r#"{"jsonrpc":"2.0","id":9,"method":"fs/read_text_file","params":{"sessionId":"s1","path":"/etc/passwd"}}"#;

/// The folder of one test: the project, the saved lines and the fake agent.
struct Setup {
    dir: tempfile::TempDir,
    project: PathBuf,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir_all(project.join("out")).unwrap();
        Self { dir, project }
    }

    /// A file next to the project where the fake saves what it got.
    fn saved(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn read_json(&self, name: &str) -> Value {
        let text = fs::read_to_string(self.saved(name)).unwrap();
        serde_json::from_str(text.trim()).unwrap()
    }

    /// The fake agent: `script`, with `{saved}` standing for the saved-files folder.
    fn agent(&self, script: &str) -> PathBuf {
        let saved = self.dir.path().to_string_lossy().replace('\\', "/");
        let script = script.replace("{saved}", &saved);
        harness_fake::install(&self.dir.path().join("bin"), "agent", &script)
    }

    fn job(&self, role: Role) -> RoleJob {
        RoleJob {
            task_id: "task-001".into(),
            round: 1,
            role,
            project_dir: self.project.clone(),
            prompt: "Design a parser".into(),
            output_dir: self.project.join("out"),
            stop: StopRequest::new(),
            start_after: std::time::Duration::ZERO,
        }
    }
}

fn settings(role: Role) -> RoleSettings {
    settings_with_timeout(role, Duration::from_secs(20))
}

fn settings_with_timeout(role: Role, timeout: Duration) -> RoleSettings {
    let server = McpServer {
        name: "context7".into(),
        command: "npx".into(),
        args: vec!["ctx".into()],
        env: BTreeMap::from([("KEY".to_string(), Secret::new("key-12345678"))]),
    };
    RoleSettings::default()
        .with_timeout(timeout)
        .with_mcp_servers(role, vec![server])
}

fn acp(program: &Path, role: Role) -> Acp {
    acp_with(program, settings(role))
}

fn acp_with(program: &Path, settings: RoleSettings) -> Acp {
    let config = AcpConfig {
        command: "never-used".into(),
        args: vec!["acp".into()],
        roles: BTreeMap::new(),
    };
    Acp::new(&config, settings).with_program(program)
}

#[tokio::test]
async fn a_whole_turn_opens_a_session_sends_the_prompt_and_refuses_what_the_role_may_not() {
    let s = Setup::new();
    let script = format!(
        "save-args {{saved}}/args.txt\nread-line\nprint {HELLO}\n\
         save-line {{saved}}/new.json\nprint {SESSION}\n\
         save-line {{saved}}/prompt.json\nprint {UPDATE}\nprint {ASK_PUSH}\n\
         save-line {{saved}}/permission.json\nprint {ASK_FILE}\n\
         save-line {{saved}}/file.json\nprint MCP tool echoed key-12345678\n\
         print {{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"stopReason\":\"end_turn\"}}}}\n"
    );
    let program = s.agent(&script);

    let outcome = acp(&program, Role::Developer)
        .run(&s.job(Role::Developer))
        .await;

    assert_eq!(outcome.end, RunEnd::Succeeded, "{}", outcome.log);
    assert_eq!(fs::read_to_string(s.saved("args.txt")).unwrap(), "acp\n");
    let new = s.read_json("new.json");
    assert_eq!(new["method"], "session/new");
    assert_eq!(
        Path::new(new["params"]["cwd"].as_str().unwrap()),
        s.project.as_path()
    );
    assert_eq!(new["params"]["mcpServers"][0]["name"], "context7");
    let prompt = s.read_json("prompt.json");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "Design a parser");
    assert_eq!(prompt["params"]["sessionId"], "s1");
    // `git push` is for the harness alone.
    let permission = s.read_json("permission.json");
    assert_eq!(permission["id"], "p1");
    assert_eq!(permission["result"]["outcome"]["optionId"], "no");
    // The harness reads no files for the agent.
    assert_eq!(s.read_json("file.json")["error"]["code"], -32601);
    assert!(
        outcome.log.contains("harness refused git push"),
        "{}",
        outcome.log
    );
    assert!(outcome.log.contains("Working on it"), "{}", outcome.log);
    assert!(!outcome.log.contains("key-12345678"), "{}", outcome.log);
}

#[tokio::test]
async fn an_agent_that_is_not_signed_in_says_how_to_sign_in() {
    let s = Setup::new();
    let script = format!(
        "read-line\nprint {HELLO}\nread-line\n\
         print {{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{{\"code\":-32000,\"message\":\"Gemini API key is missing\"}}}}\n"
    );
    let program = s.agent(&script);

    let outcome = acp(&program, Role::Architect)
        .run(&s.job(Role::Architect))
        .await;

    let RunEnd::Failed(message) = &outcome.end else {
        panic!("{:?}", outcome.end);
    };
    assert!(message.contains("Gemini API key is missing"), "{message}");
    assert!(message.contains("sign in"), "{message}");
}

#[tokio::test]
async fn a_turn_that_ends_early_or_an_agent_that_quits_fails_the_role() {
    let s = Setup::new();
    let refused = s.agent(&format!(
        "read-line\nprint {HELLO}\nread-line\nprint {SESSION}\nread-line\n\
         print {{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"stopReason\":\"refusal\"}}}}\n"
    ));
    let outcome = acp(&refused, Role::Tester).run(&s.job(Role::Tester)).await;
    assert!(
        matches!(&outcome.end, RunEnd::Failed(m) if m.contains("refusal")),
        "{:?}",
        outcome.end
    );

    let quits = s.agent(&format!("read-line\nprint {HELLO}\nread-line\nexit 3\n"));
    let outcome = acp(&quits, Role::Tester).run(&s.job(Role::Tester)).await;
    assert!(
        matches!(&outcome.end, RunEnd::Failed(m) if m.contains("ended before it answered")),
        "{:?}",
        outcome.end
    );

    let other_version = s.agent(
        "read-line\nprint {\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"protocolVersion\":2}}\n",
    );
    let outcome = acp(&other_version, Role::Tester)
        .run(&s.job(Role::Tester))
        .await;
    assert!(
        matches!(&outcome.end, RunEnd::Failed(m) if m.contains("version 2")),
        "{:?}",
        outcome.end
    );
}

#[tokio::test]
async fn a_used_up_subscription_pauses_the_task() {
    let s = Setup::new();
    let program = s.agent(&format!(
        "read-line\nprint {HELLO}\nread-line\nprint {SESSION}\nread-line\n\
         print {{\"jsonrpc\":\"2.0\",\"id\":2,\"error\":{{\"code\":429,\"message\":\"You have exhausted your daily quota\"}}}}\n"
    ));

    let outcome = acp(&program, Role::Developer)
        .run(&s.job(Role::Developer))
        .await;

    assert_eq!(outcome.end, RunEnd::UsageLimit, "{}", outcome.log);
}

#[tokio::test]
async fn gemini_runs_in_a_home_of_its_own_with_the_saved_login() {
    let s = Setup::new();
    let auth = s.dir.path().join("auth");
    fs::create_dir_all(auth.join(SETTINGS_DIR)).unwrap();
    fs::write(auth.join(SETTINGS_DIR).join(LOGIN_FILE), "{}").unwrap();
    let program = s.agent(&format!(
        "save-env {{saved}}/env.txt\nsave-args {{saved}}/args.txt\n\
         need-file ${{HOME}}/.gemini/{LOGIN_FILE} else 7\n\
         read-line\nprint {HELLO}\nread-line\nprint {SESSION}\nread-line\n\
         print {{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"stopReason\":\"end_turn\"}}}}\n"
    ));
    let gemini = Gemini::new(&auth, settings(Role::Developer)).with_program(&program);

    let outcome = gemini.run(&s.job(Role::Developer)).await;

    assert_eq!(outcome.end, RunEnd::Succeeded, "{}", outcome.log);
    let args = fs::read_to_string(s.saved("args.txt")).unwrap();
    assert!(args.starts_with("--acp\n"), "{args}");
    let env = fs::read_to_string(s.saved("env.txt")).unwrap();
    let home = env
        .lines()
        .find_map(|line| line.strip_prefix("HOME="))
        .unwrap_or_default();
    assert!(home.contains("harness-gemini-"), "{env}");
    // The temporary home is gone after the role.
    assert!(!Path::new(home).exists());
    assert!(!env.contains("key-12345678"), "{env}");
}

#[tokio::test]
async fn a_role_profile_gives_the_agent_its_own_arguments_and_variables() {
    let s = Setup::new();
    let program = s.agent(&format!(
        "save-env {{saved}}/env.txt\nsave-args {{saved}}/args.txt\n\
         read-line\nprint {HELLO}\nread-line\nprint {SESSION}\nread-line\n\
         print {{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"stopReason\":\"end_turn\"}}}}\n"
    ));
    // The role's own program is the fake; the common one does not exist.
    let profile = AcpRoleConfig {
        command: Some(program.to_string_lossy().into_owned()),
        args: vec!["acp".into(), "--profile".into(), "read".into()],
        env: BTreeMap::from([("OPENCODE_CONFIG".to_string(), "/c/read.json".to_string())]),
    };
    let config = AcpConfig {
        command: "no-such-agent".into(),
        args: vec!["acp".into()],
        roles: BTreeMap::from([(Role::Architect, profile)]),
    };
    let agent = Acp::new(&config, settings(Role::Architect));

    let outcome = agent.run(&s.job(Role::Architect)).await;

    assert_eq!(outcome.end, RunEnd::Succeeded, "{}", outcome.log);
    let args = fs::read_to_string(s.saved("args.txt")).unwrap();
    assert_eq!(args, "acp\n--profile\nread\n");
    let env = fs::read_to_string(s.saved("env.txt")).unwrap();
    assert!(env.contains("OPENCODE_CONFIG=/c/read.json"), "{env}");
}

/// The stop reason `reason` as the answer to the harness's prompt `id`.
fn ended(id: u64, reason: &str) -> String {
    format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"stopReason\":\"{reason}\"}}}}")
}

#[tokio::test]
async fn an_agent_that_calls_its_turn_off_after_a_refusal_is_told_to_go_on_without_it() {
    // OpenCode ends the whole turn with `cancelled` when a tool is refused.
    let s = Setup::new();
    let program = s.agent(&format!(
        "read-line\nprint {HELLO}\nread-line\nprint {SESSION}\nread-line\n\
         print {ASK_LS}\nsave-line {{saved}}/permission.json\nprint {}\n\
         save-line {{saved}}/go-on.json\nprint {}\n",
        ended(2, "cancelled"),
        ended(3, "end_turn"),
    ));

    let outcome = acp(&program, Role::Architect)
        .run(&s.job(Role::Architect))
        .await;

    assert_eq!(outcome.end, RunEnd::Succeeded, "{}", outcome.log);
    // The refusal stands: the harness chose the agent's "reject".
    assert_eq!(
        s.read_json("permission.json")["result"]["outcome"]["optionId"],
        "reject"
    );
    let go_on = s.read_json("go-on.json");
    assert_eq!(go_on["id"], 3);
    assert_eq!(go_on["method"], "session/prompt");
    assert_eq!(go_on["params"]["sessionId"], "s1");
    let text = go_on["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("- `ls -la`: this role runs no commands"),
        "{text}"
    );
    assert!(text.contains("Do not ask for it again"), "{text}");
    assert!(
        outcome.log.contains("harness refused ls -la"),
        "{}",
        outcome.log
    );
    assert!(
        outcome
            .log
            .contains("go on without the refused tool (1 of 2)"),
        "{}",
        outcome.log
    );
}

#[tokio::test]
async fn an_agent_that_keeps_calling_its_turn_off_after_refusals_fails_the_role() {
    let s = Setup::new();
    let program = s.agent(&format!(
        "read-line\nprint {HELLO}\nread-line\nprint {SESSION}\n\
         read-line\nprint {ASK_LS}\nread-line\nprint {}\n\
         read-line\nprint {ASK_LS}\nread-line\nprint {}\n\
         save-line {{saved}}/last.json\nprint {ASK_LS}\nread-line\nprint {}\n",
        ended(2, "cancelled"),
        ended(3, "cancelled"),
        ended(4, "cancelled"),
    ));

    let outcome = acp(&program, Role::Architect)
        .run(&s.job(Role::Architect))
        .await;

    let RunEnd::Failed(message) = &outcome.end else {
        panic!("{:?}\n{}", outcome.end, outcome.log);
    };
    assert!(message.contains("asked it 2 times"), "{message}");
    assert!(message.contains("last: `ls -la`"), "{message}");
    assert!(!outcome.log.contains("(3 of 2)"), "{}", outcome.log);
    // Both follow-ups were sent: the last prompt is number 4.
    assert_eq!(s.read_json("last.json")["id"], 4);
    assert!(outcome.log.contains("(2 of 2)"), "{}", outcome.log);
}

#[tokio::test]
async fn a_turn_called_off_without_a_refusal_fails_the_role() {
    let s = Setup::new();
    let program = s.agent(&format!(
        "read-line\nprint {HELLO}\nread-line\nprint {SESSION}\nread-line\nprint {}\n",
        ended(2, "cancelled"),
    ));

    let outcome = acp(&program, Role::Developer)
        .run(&s.job(Role::Developer))
        .await;

    assert!(
        matches!(&outcome.end, RunEnd::Failed(m) if m.contains("stopped before the end: cancelled")),
        "{:?}",
        outcome.end
    );
    assert!(!outcome.log.contains("go on without"), "{}", outcome.log);
}

#[tokio::test]
async fn a_later_turn_called_off_without_a_new_refusal_fails_the_role() {
    // The refusal of the first turn does not count for the follow-up turn.
    let s = Setup::new();
    let program = s.agent(&format!(
        "read-line\nprint {HELLO}\nread-line\nprint {SESSION}\n\
         read-line\nprint {ASK_LS}\nread-line\nprint {}\n\
         read-line\nprint {}\n",
        ended(2, "cancelled"),
        ended(3, "cancelled"),
    ));

    let outcome = acp(&program, Role::Architect)
        .run(&s.job(Role::Architect))
        .await;

    assert!(
        matches!(&outcome.end, RunEnd::Failed(m) if m.contains("stopped before the end: cancelled")),
        "{:?}",
        outcome.end
    );
    assert!(!outcome.log.contains("(2 of 2)"), "{}", outcome.log);
}

/// The error `OpenCode` 2.6.6 answered prompt `id` with in the live runs, as
/// it printed it, after its model gave three empty replies.
fn empty_reply(id: u64) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"error\":{{\"code\":-32603,\"message\":\"Internal error: Response remained empty after two continuations\",\"data\":{{\"service\":\"session\",\"errorName\":\"empty-response\"}}}}}}"
    )
}

/// The answer to `session/new` number `id`, with the session `s2`.
fn second_session(id: u64) -> String {
    format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"sessionId\":\"s2\"}}}}")
}

/// The lines before the first prompt's answer: hello, session `s1`, the prompt read.
fn up_to_the_prompt() -> String {
    format!("read-line\nprint {HELLO}\nread-line\nprint {SESSION}\nread-line\n")
}

/// A request of the old session `s1` that comes after the fresh session opened.
const LATE_ASK: &str = r#"{"jsonrpc":"2.0","id":"p9","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t9","title":"edit src/lib.rs","kind":"edit","locations":[{"path":"src/lib.rs"}]},"options":[{"optionId":"once","name":"Allow once","kind":"allow_once"},{"optionId":"reject","name":"Reject","kind":"reject_once"}]}}"#;

/// What the live Developer did before the error: a write tool that worked.
const WROTE_A_FILE: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call_update","toolCallId":"w1","status":"completed","kind":"edit","title":"write"}}}"#;

#[tokio::test]
async fn an_empty_reply_before_any_tool_gets_one_fresh_session() {
    let s = Setup::new();
    let program = s.agent(&format!(
        "{}print {}\nread-line\n\
         save-line {{saved}}/new2.json\nprint {}\n\
         save-line {{saved}}/fresh.json\nprint {}\n",
        up_to_the_prompt(),
        empty_reply(2),
        second_session(3),
        ended(4, "end_turn"),
    ));

    let outcome = acp(&program, Role::Developer)
        .run(&s.job(Role::Developer))
        .await;

    assert_eq!(outcome.end, RunEnd::Succeeded, "{}", outcome.log);
    let new = s.read_json("new2.json");
    assert_eq!(new["method"], "session/new");
    assert_eq!(new["id"], 3);
    // The fresh session gets the role's whole prompt again, then the note.
    let fresh = s.read_json("fresh.json");
    assert_eq!(fresh["id"], 4);
    assert_eq!(fresh["params"]["sessionId"], "s2");
    let text = fresh["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Design a parser\n\n"), "{text}");
    assert!(text.contains("do not do finished work again"), "{text}");
    assert!(
        outcome
            .log
            .contains("fresh session after the agent's empty reply (1 of 1)"),
        "{}",
        outcome.log
    );
}

#[tokio::test]
async fn after_work_and_an_empty_reply_the_old_session_is_called_off_and_left_alone() {
    // As the live Tester: a file written, then the empty reply.
    let s = Setup::new();
    let program = s.agent(&format!(
        "{}print {WROTE_A_FILE}\nwrite {{saved}}/project/src/lib.rs\npub fn f() {{}}\nend\n\
         print {}\nsave-line {{saved}}/cancel.json\nread-line\nprint {}\n\
         save-line {{saved}}/fresh.json\nprint {LATE_ASK}\nsave-line {{saved}}/late.json\n\
         print {}\n",
        up_to_the_prompt(),
        empty_reply(2),
        second_session(3),
        ended(4, "end_turn"),
    ));

    let outcome = acp(&program, Role::Developer)
        .run(&s.job(Role::Developer))
        .await;

    assert_eq!(outcome.end, RunEnd::Succeeded, "{}", outcome.log);
    // The work of the first session is where the agent left it.
    let written = fs::read_to_string(s.project.join("src/lib.rs")).unwrap();
    assert_eq!(written, "pub fn f() {}\n");
    // The old session is called off before the fresh one opens.
    let cancel = s.read_json("cancel.json");
    assert_eq!(cancel["method"], "session/cancel");
    assert_eq!(cancel["params"]["sessionId"], "s1");
    assert!(cancel.get("id").is_none(), "{cancel}");
    // The fresh prompt is number 4, right after the new session (3): no
    // request was sent twice.
    assert_eq!(s.read_json("fresh.json")["id"], 4);
    // A late request of the old session runs nothing, though the Developer
    // could edit that file in its own session.
    let late = s.read_json("late.json");
    assert_eq!(late["result"]["outcome"]["outcome"], "cancelled");
    assert!(
        outcome.log.contains("session it had already ended"),
        "{}",
        outcome.log
    );
    assert!(!outcome.log.contains("(2 of 1)"), "{}", outcome.log);
}

#[tokio::test]
async fn an_empty_reply_in_the_fresh_session_too_fails_the_role_even_with_files_written() {
    // Code and even a handoff exist: still no success without `end_turn`.
    let s = Setup::new();
    let program = s.agent(&format!(
        "{}print {WROTE_A_FILE}\nwrite {{saved}}/project/src/lib.rs\npub fn f() {{}}\nend\n\
         write {{saved}}/project/out/handoff.json\n{{}}\nend\n\
         print {}\nread-line\nread-line\nprint {}\n\
         read-line\nprint {}\n",
        up_to_the_prompt(),
        empty_reply(2),
        second_session(3),
        empty_reply(4),
    ));

    let outcome = acp(&program, Role::Developer)
        .run(&s.job(Role::Developer))
        .await;

    let RunEnd::Failed(message) = &outcome.end else {
        panic!("{:?}\n{}", outcome.end, outcome.log);
    };
    // The fake ended after the second error: had the harness tried a third
    // session, it would have failed with "ended before it answered" instead.
    assert!(message.contains("also in the fresh session"), "{message}");
    assert!(message.contains("Response remained empty"), "{message}");
    assert!(message.contains("give the role another agent"), "{message}");
    assert!(outcome.log.contains("(1 of 1)"), "{}", outcome.log);
    assert!(s.project.join("out/handoff.json").exists());
}

#[tokio::test]
async fn an_agent_gone_after_the_empty_reply_still_names_the_empty_reply() {
    // Whether the harness's cancel or its new session meets the closed
    // agent, the user reads the real reason.
    let s = Setup::new();
    let program = s.agent(&format!("{}print {}\n", up_to_the_prompt(), empty_reply(2)));

    let outcome = acp(&program, Role::Developer)
        .run(&s.job(Role::Developer))
        .await;

    assert!(
        matches!(&outcome.end, RunEnd::Failed(m) if m.contains("Response remained empty")),
        "{:?}",
        outcome.end
    );
}

#[tokio::test]
async fn a_fresh_session_that_does_not_open_is_no_sign_in_problem() {
    let s = Setup::new();
    let program = s.agent(&format!(
        "{}print {}\nread-line\nread-line\n\
         print {{\"jsonrpc\":\"2.0\",\"id\":3,\"error\":{{\"code\":-32000,\"message\":\"too many sessions\"}}}}\n",
        up_to_the_prompt(),
        empty_reply(2),
    ));

    let outcome = acp(&program, Role::Developer)
        .run(&s.job(Role::Developer))
        .await;

    let RunEnd::Failed(message) = &outcome.end else {
        panic!("{:?}\n{}", outcome.end, outcome.log);
    };
    assert!(message.contains("Response remained empty"), "{message}");
    assert!(message.contains("too many sessions"), "{message}");
    assert!(!message.contains("sign"), "{message}");
}

#[tokio::test]
async fn a_refusal_before_the_empty_reply_is_repeated_in_the_fresh_session() {
    // The empty reply answers the go-on prompt after a refused `ls`.
    let s = Setup::new();
    let program = s.agent(&format!(
        "{}print {ASK_LS}\nread-line\nprint {}\n\
         read-line\nprint {ASK_LS}\nread-line\nprint {}\n\
         read-line\nread-line\nprint {}\nsave-line {{saved}}/fresh.json\nprint {}\n",
        up_to_the_prompt(),
        ended(2, "cancelled"),
        empty_reply(3),
        second_session(4),
        ended(5, "end_turn"),
    ));

    let outcome = acp(&program, Role::Architect)
        .run(&s.job(Role::Architect))
        .await;

    assert_eq!(outcome.end, RunEnd::Succeeded, "{}", outcome.log);
    let fresh = s.read_json("fresh.json");
    assert_eq!(fresh["id"], 5);
    let text = fresh["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Design a parser"), "{text}");
    assert!(
        text.contains("- `ls -la`: this role runs no commands"),
        "{text}"
    );
}

#[tokio::test]
async fn another_internal_error_fails_the_role_at_once() {
    let s = Setup::new();
    let program = s.agent(&format!(
        "{}print {{\"jsonrpc\":\"2.0\",\"id\":2,\"error\":{{\"code\":-32603,\"message\":\"Internal error: database is locked\"}}}}\n",
        up_to_the_prompt(),
    ));

    let outcome = acp(&program, Role::Developer)
        .run(&s.job(Role::Developer))
        .await;

    assert!(
        matches!(&outcome.end, RunEnd::Failed(m) if m.contains("database is locked")),
        "{:?}",
        outcome.end
    );
    assert!(!outcome.log.contains("fresh session"), "{}", outcome.log);
}

/// A fake that answers the first prompt with the empty reply, opens the
/// fresh session and then works on far longer than any test waits.
fn stalls_in_the_fresh_session(s: &Setup) -> std::path::PathBuf {
    s.agent(&format!(
        "{}print {}\nread-line\nread-line\nprint {}\n\
         save-line {{saved}}/fresh.json\nsleep 60\n",
        up_to_the_prompt(),
        empty_reply(2),
        second_session(3),
    ))
}

#[tokio::test]
async fn stop_now_during_the_fresh_session_stops_the_agent() {
    let s = Setup::new();
    let program = stalls_in_the_fresh_session(&s);
    let job = s.job(Role::Developer);
    let stop = job.stop.clone();
    let fresh = s.saved("fresh.json");
    // «Stop now» once the fresh prompt has arrived, however slow the machine.
    tokio::spawn(async move {
        while !fresh.exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        stop.stop_now();
    });

    let started = std::time::Instant::now();
    let outcome = acp(&program, Role::Developer).run(&job).await;

    assert_eq!(outcome.end, RunEnd::StoppedByUser, "{}", outcome.log);
    assert_eq!(s.read_json("fresh.json")["id"], 4);
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
async fn the_time_limit_holds_during_the_fresh_session() {
    let s = Setup::new();
    let program = stalls_in_the_fresh_session(&s);
    // Long enough for the fake to reach the fresh session on a slow machine.
    let settings = settings_with_timeout(Role::Developer, Duration::from_secs(8));

    let started = std::time::Instant::now();
    let outcome = acp_with(&program, settings)
        .run(&s.job(Role::Developer))
        .await;

    assert!(
        matches!(outcome.end, RunEnd::TimedOut(_)),
        "{:?}",
        outcome.end
    );
    assert_eq!(s.read_json("fresh.json")["id"], 4);
    assert!(started.elapsed() < Duration::from_secs(20));
}

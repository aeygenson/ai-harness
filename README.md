<p align="center">
  <b>English</b> · <a href="README.ru.md">Русский</a>
</p>

<p align="center">
  <img src="assets/icons/ai-harness-128.png" alt="AI Harness icon" width="128" height="128">
</p>

<h1 align="center">AI Harness</h1>

<p align="center">
  <b>A conductor for a team of AI coding agents.</b><br>
  It leads a task through Architect, Developer, Tester and Security roles,<br>
  with the Architect checking the result against its own design,<br>
  each played by a real console agent: Claude Code, Codex CLI, Antigravity CLI, DeepSeek Harness, Cursor CLI, Muse Code or any ACP agent<br>
  (with DeepSeek's models or NVIDIA's free ones).
</p>

<p align="center">
  <a href="https://github.com/aeygenson/ai-harness/actions/workflows/ci.yml"><img src="https://github.com/aeygenson/ai-harness/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/aeygenson/ai-harness/actions/workflows/security.yml"><img src="https://github.com/aeygenson/ai-harness/actions/workflows/security.yml/badge.svg" alt="Security"></a>
  <a href="https://github.com/aeygenson/ai-harness/releases/latest"><img src="https://img.shields.io/github/v/release/aeygenson/ai-harness" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/Rust-2021-orange?logo=rust" alt="Rust 2021">
  <img src="https://img.shields.io/badge/Linux%20%7C%20macOS%20%7C%20Windows-supported-blue" alt="Linux, macOS, Windows">
</p>

---

## Why it exists

One AI agent working alone on a project tends to grade its own homework: it writes the code,
decides the code is fine, and moves on. Real teams do better because different people check
each other's work.

AI Harness gives AI agents the same structure. Instead of one long chat, a task goes through
a small team with clear jobs, written handoffs between them, and a human who approves the
plan. The Architect who wrote the plan also checks that the code really follows it, before
testing and once more at the very end. You can put a different agent (and a different subscription) in each role, so Claude
can design, Codex can build and DeepSeek can review, or any other mix.

The harness itself has **no agent loop and calls no model API**. It is the conductor, not
a musician: the agents do the work, and the harness decides who works next, starts each
agent with the right permissions, checks what it did, and keeps the history.

## How a task flows

```mermaid
flowchart LR
    T([Task]) --> A[Architect<br><sub>writes the design</sub>]
    A --> H{You<br>approve?}
    H -- "rework" --> A
    H -- "yes" --> D[Developer<br><sub>writes the code</sub>]
    D --> R[Architect<br><sub>review: code<br>follows the design?</sub>]
    R -- "yes" --> Te[Tester<br><sub>writes and runs tests</sub>]
    Te --> S[Security<br><sub>read-only review</sub>]
    S --> F[Architect<br><sub>final review,<br>security of the design</sub>]
    F -- "yes" --> Done([Done])
    F -- "task asks you<br>to check it" --> Acc{You<br>accept?}
    Acc -- "yes" --> Done
    R -. "gap" .-> D
    Te -. "bug" .-> D
    S -. "fix" .-> D
    F -. "gap" .-> D
    D -. "design unclear" .-> A
    Te -. "design problem" .-> A
    S -. "design problem" .-> A
```

The Architect works three times in a task, always as the same role:

1. **Design.** It reads the project and writes the design to `docs/`. The design always goes
   to you; nothing is built until you approve it.
2. **Review.** When the Developer is done, the Architect compares the code with the approved
   design: every step built, interfaces as designed, nothing out of scope. A gap sends the
   work back to the Developer; a design that turned out wrong comes to you.
3. **Final review.** After the Tester and Security, the Architect looks at the whole result
   once more, including their fixes and the security of the design (input checked where it
   enters, secrets out of code and logs, no wider permissions than the task needs). Only
   this step can finish a task. When the task or the design asks for a step only you can
   do (an acceptance, a live check, a demo), the final review hands the result to you
   instead, with notes on what to check, and the task is done when you accept it.

Every fix the Developer makes goes through the same review and the checks after it again.

Each role finishes by writing short `notes.md` and a structured `handoff.json`: a verdict,
the files it touched, the issues it found with their severity, and who it thinks should work
next. The harness then **trusts, but verifies**:

- **Routes are checked.** A role only suggests the next step; the harness accepts it only if
  that move is in the allowed table (for example, the Tester may send work back to the
  Developer, an Architect's design always goes to you first, and only the Architect's final
  review can finish a task). The harness remembers which of its three jobs the Architect is
  doing, so a design can never skip your approval.
- **File scope is checked.** The Architect may change only `docs/`, the Tester only test
  files, Security nothing at all. Files that steer agents (`.claude/`, `AGENTS.md`,
  `CLAUDE.md`, `.git/` and others) are off limits to every role, at any depth and in any
  letter case.
- **Tampering is caught.** If an agent commits by itself, the run stops. If it edits
  `.git/config` (a classic way to make git run a command later), the harness restores the
  old settings and stops. Git hooks of the project never run on the harness's commits.
- **Every role is one git commit**, with its code, its handoff and its notes, so the whole
  history of a task is readable in git.
- **Loops are bounded.** After five rounds of rework, or whenever a role says
  `needs_human`, the task stops and waits for you.

## Features

| | |
|---|---|
| **Seven agents, one interface** | Claude Code, OpenAI Codex CLI, Google Antigravity CLI, DeepSeek Harness (with DeepSeek's API or NVIDIA's free models), Cursor CLI, Meta's Muse Code and any agent that speaks ACP (Agent Client Protocol, for example OpenCode: choose `acp` on the Roles tab and type its command, such as `opencode acp`), behind one Rust trait (plus a mock agent for tests). Choose an agent, model and effort level per role, per project. |
| **Full-screen terminal UI** | `harness tui` (Ratatui) with tabs for Tasks, Roles, Skills, MCP, Plugins, Retro, Agents and Projects. Works with mouse and keyboard, in English and Russian, with five colour themes. One main window per computer, plus `harness tui --pin` windows pinned to one project each. |
| **Skills** | Each role gets built-in instructions that work with any language or framework. Projects keep their own copies and add their own skills, shared by all agents. |
| **MCP servers and plugins** | Give a role extra tools: MCP servers (local or on the web, with OAuth sign-in) and agent plugins from plugin catalogs. |
| **Retrospective** | `harness retro` counts what happened across tasks (rounds, rejections, repeated issues, unused skills) without AI, then can ask an agent to propose skill changes that you approve one by one. It also lists the actions each role was refused; you can let the security role run one more check yourself. |
| **Drive it from your own AI** | `harness mcp-serve` is an MCP server: connect Claude Code, Codex, Gemini or any agent that speaks MCP, ask what your tasks are doing and why, and let it create, start and stop tasks. Approvals stay yours. |
| **Agent manager** | Install, update, remove and sign in to agents from the Agents tab. `harness doctor` checks that Git, Node.js and at least one agent are ready. |
| **Fire drill for the brakes** | `harness drill`, «Fire drill (d)» on the Agents tab or the MCP tool `drill` makes a pretend agent misbehave in a temporary folder (forbidden and protected files, its own git commit, git settings and hooks, the round limit, the time limit, «Stop now») and checks that each brake stops it on this computer. A few seconds; no project or subscription is touched. Run it after an update and on a new computer. |
| **Triage** | The Tasks tab's «Triage (t)» button or `harness triage <task>` starts your own Claude Code, Codex or Cursor with a ready playbook: it reads the task's logs and handoffs, names the cause and the next command, and drafts a GitHub issue for a harness bug. It changes nothing until you agree. |
| **A folder per task** | In a project on GitHub every task gets its own branch and its own git worktree next to the project (`app.tasks/task-003`), so your folder never changes branch while the roles work. |
| **Restore code to a step** | When a task waits for you, «↶ Restore code here (b)» on an earlier step, or `harness reject <task> --to <role> --restore round-01/01-architect`, brings the code back to how it was after that step as a new commit (history kept), then sends the task to the role with your note. |
| **Fact board (experimental)** | With `fact_board = true` in `harness.toml`, roles keep a short list of decisions and constraints that every later role sees, and correct it when something changes. Off by default. |
| **A note for a working role** | When a task is still with a role (it failed twice, or a limit stopped it), it does not wait for a decision. In the TUI, write the note in the message box with «To: Continue: <role>» and press «Send»; `harness note <task> "..."` or the MCP tool `note_for_role` does the same. The note goes to that role, for example to correct an earlier one; its next run reads it, until its step is accepted. |
| **Loops are caught** | When one role sends the work back 3 times in a row, the task is going round in circles: the harness hands it to the architect, who reads the whole history of rejections and proposes a different approach (`docs/design/<task>-rethink.md`). You accept it (the architect rewrites the design for you to approve) or go on as before. Ask for it yourself with «To» → «architect: rethink the approach», `harness rethink <task>` or the MCP tool `rethink`. |
| **CI changes need your approval** | CI settings (`.github/workflows/`, `.gitlab-ci.yml`, `Jenkinsfile` and the like) are commands that run on a server, often with secrets. When a role changes them, the task waits for you before any other role takes it over and before it is done: approve it (`harness approve <task>`, «To» in the TUI or the MCP tool `decide`), or have the developer take it back. |
| **Isolated agents** | Every project configures its agents itself: no personal plugins, MCP servers or saved keys leak in from your own setup. |
| **Secrets handled carefully** | Logins and keys live in `~/.harness/credentials/` (readable only by you), never in the project, git, logs or an agent's environment, and are shown as `***` in every log. |
| **Runs everywhere** | Linux, macOS (Apple silicon and Intel) and Windows, with one-command installers and ready-made binaries. |

## Quick start

**macOS or Linux**

```bash
curl -fsSL https://raw.githubusercontent.com/aeygenson/ai-harness/main/install/install.sh | bash
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/aeygenson/ai-harness/main/install/install.ps1 | iex
```

The installer adds what is missing (Git, Node.js, the Zed editor) and leaves what is already
there as it is, so a second run takes seconds; the `harness` program is always the newest
release. It also adds **AI Harness** to your applications. After that the
harness updates itself: the TUI shows its version and offers a newer release in its top bar
(«Update Harness» on the Agents tab), and `harness update` does the same from the command
line. Agents are installed and signed in on the **Agents** tab, using the subscriptions you
already have.

To remove the harness, run `install/uninstall.sh` (macOS, Linux) or `install/uninstall.ps1`
(Windows) the same way as the installer. Your projects and `~/.harness` (logins, settings)
stay, so installing again finds everything; add `--purge` (Windows:
`$env:HARNESS_PURGE = "1"` first) to remove `~/.harness` too.

Then open the interface:

```bash
harness tui
```

This is the main window: one per computer, it sees every project. To work on several
projects at once, for example one per Claude Code or Codex window, open a window pinned to
the project in that window's built-in terminal:

```bash
harness tui --pin                    # in the project folder, or: harness tui --pin -C ~/code/A
```

A pinned window stays on its project (it has no Projects tab), and only one can be pinned
to a project at a time. The main window and windows pinned to other projects stay open
next to it, and their tasks run in parallel. The main window's Projects tab shows which
task runs in each project and how many wait for you; a task running in another window
cannot be started twice, but can be stopped from the main window.

Everything can be done from the TUI. The same steps from the command line:

```bash
cd ~/code/my-project                 # any git repository
harness init                         # create .harness/harness.toml
harness github vgs-prototype         # put the project on GitHub (private repository)
harness task new task-001 "Add a CSV export to the report page"
harness run task-001                 # Architect writes the design, then waits for you
harness approve task-001             # Developer, Tester and Security take over,
                                     # with the Architect checking the code twice
harness note task-001 "It is round 2"  # a note for the role a task is with (after it failed)
harness stop task-001                # stop a run in the TUI or another terminal (--now: at once)
harness status task-001              # where the task is and its history
harness retro task-001               # what went well and what to improve
harness allow-command security trivy fs  # let Security run one more check
```

Building from source needs Rust: `cargo build --release -p harness-cli`, or run the
installer with `bash -s -- --dev`. A harness built from source updates itself from its git
folder: «Update Harness» (or `harness update`) runs `git pull --ff-only` and builds it again
whenever the branch on GitHub has new commits.

## Architecture

A Rust workspace of six crates. The engine is synchronous and has no UI, so it is easy to
test and does not care whether the CLI or the TUI drives it, or which agent runs.

```
 harness-cli ──┐                 ┌── harness-tui
 (clap)        │                 │   (ratatui)
               ▼                 ▼
            ┌─────────────────────────┐
            │       harness-core      │  tasks, routes, handoffs, checks,
            │                         │  config, skills, MCP, retro, git
            └────────────┬────────────┘
                         ▼
            ┌─────────────────────────┐
            │     harness-agents      │  adapters: Claude Code, Codex,
            │      (tokio)            │  Antigravity, DeepSeek, mock
            └────────────┬────────────┘
                         ▼
            ┌─────────────────────────┐
            │    harness-platform     │  everything that differs between
            │                         │  Linux, macOS and Windows
            └─────────────────────────┘
```

`harness-fake` is a tiny test-only program that stands in for an agent, `curl` or an MCP
server identically on all three systems.

More detail: [design](docs/design.md) and [handoff format](docs/handoff-format.md)
(both in Russian).

## Built with AI, on purpose

This project is also an experiment in **how to build real software together with AI
agents**, and a record of what that looks like when it is done carefully.

- **Designed before coded.** Every part started as a written design, discussed and approved
  before any code was written ([docs/design.md](docs/design.md) keeps the decisions).
- **AI writes, a human decides.** The code was written with Claude Code in small pull
  requests, more than 240 of them. Each one was merged with a person's approval, and each one
  had to pass CI on Linux, macOS and Windows.
- **Rules for agents live in the repo.** [AGENTS.md](AGENTS.md) tells every coding agent how
  to work here: readable code for a Rust learner, no `unwrap()` in production paths, no
  secrets anywhere, a test for every behaviour, files of about 300 lines at most. It also
  adopts Microsoft's [Pragmatic Rust Guidelines](docs/rust-guidelines.md).
- **The machine checks the rules.** Clippy runs with the `pedantic` group and selected
  `restriction` lints as errors, `missing_docs` fails the build, and `cargo deny` checks
  every dependency for known vulnerabilities every day.
- **Tested without the network.** More than 1,200 tests use a mock agent, a fake program and
  temporary git repositories, so they run the same on every system.
- **Used for real.** The harness has driven its own agents to build other projects, such as
  a Solana escrow program written entirely by the roles.

The harness applies the same idea to every project it runs: AI does the work, structure
and checks keep it honest, and a person stays in charge of the decisions that matter.

## Status

Version 0.12.0. The core flow, seven agents (Muse Code is new and not yet tried on real work,
and the ACP agent has been tried live only with OpenCode; Gemini CLI is hidden because Google
no longer serves it with a personal login), the TUI, MCP, plugins, retrospectives and the
installers all work and are used on Linux. macOS and Windows pass CI; live testing on
those systems is in progress.

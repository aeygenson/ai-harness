---
description: Working notes for Meta's Muse Code.
---
# Working in Muse Code

- Read the files you will change in full before you change them; do not edit
  from memory of a file.
- Make one change at a time and run the build or tests after each step.
- Commands run in a sandbox: some folders are read-only and some roles have no
  network. When a command or a write is refused, do not look for another way
  to run it: note it in notes.md.
- Do not commit, push or open pull requests; the harness does that.
- Do not start servers or long-running processes; every command must finish.

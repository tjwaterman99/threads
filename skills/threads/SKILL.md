---
name: threads
description: Track parallel streams of work in the threads ledger with the `threads` CLI. Use when starting or switching to a piece of work in a session that carries several, when the user asks what's open or waiting on them, before ending a turn in which a thread changed, when briefing a subagent on a thread, or when creating, updating, closing, archiving or linting a thread file.
---

# Threads

A **thread** is one stream of work with one goal: a ticket, a question, a setup task, an investigation.
The ledger keeps several apart in one session and survives compaction, restarts and handoffs. The
conversation is never the record; the thread file is.

## The ledger

One file per thread: `$THREADS_DIR/<slug>.md` (default `~/.local/state/threads`). The slug is short
kebab-case, prefixed with the ticket key when there is one (`abc-123-migrate-events`).

```
---
title: <one line>
status: working | waiting: me | waiting: <person, CI, deploy> | parked | done
ticket: ABC-123             # or none
updated: 2026-12-05
links:                      # worktrees, PRs, docs, chat threads, scratch files
  - ...
---
## Goal
One or two lines.
## State
What is true now, with evidence links. Rewrite freely.
## Next
The single next action, and who owns it. If waiting on the user, the exact question.
## Log
- 2026-12-05: <decision or event> (who decided)
```

- `## Log` is append-only: decisions, approvals, changes of direction. Everything else may be rewritten.
- A thread for a ticket links the ticket and its documents and does not copy them. It holds only what
  they don't: status for the user, the next action, context from chat.
- Thread files hold links and status. Never credentials, and not durable facts or preferences, which
  belong in the user's instructions or memory.

## The CLI

```
threads                          # open threads: waiting on me, working, waiting on others, parked
threads ls --all                 # include done
threads show <slug>              # any unique substring of the slug works
threads path <slug>
threads new <slug> --title "..." [--ticket KEY] [--goal "..."]
threads status <slug> "waiting: me"   # validates, bumps `updated`, warns if Next is empty
threads log <slug> "decided X"        # appends to ## Log, bumps `updated`
threads done <slug> "outcome"         # status: done, outcome in the log; the file stays
threads archive [--dry-run]           # done for 30+ days -> archive/
threads lint                          # format checks; exit 1 on errors
threads context                       # compact summary, for a SessionStart hook
```

`status`, `log` and `done` bump `updated`. `## State` and `## Next` are edited by hand, in the file
`threads path <slug>` prints. Run `threads lint` after editing a thread file.

## Rules

1. **Match every ask to a thread.** At the start of a request, decide which thread it belongs to. If
   none, create one. A request touching two threads updates both.
2. **Name the thread in replies.** Start each reply, or each section of a reply covering several
   threads, with the thread's title in bold.
3. **Write before you stop.** Before ending a turn in which a thread changed, update its `State`,
   `Next`, `status` and `updated`. A result the user hasn't seen yet still goes in the file first.
4. **Subagents write to the thread.** Every subagent brief names its thread file. The subagent appends
   its findings there (or to a linked scratch file) and returns a short summary; relay one to three
   lines plus the file path, not the full report.
5. **Questions to the user are explicit.** `status: waiting: me` requires `## Next` to hold the exact
   question or decision, answerable on its own.
6. **"What's open?"** Answer from `threads ls`, not from memory: waiting on the user first, then
   working, then waiting on others, then parked. One line each: title, status, next action.
7. **After compaction or a restart**, `threads show` the active thread before continuing, and trust it
   over any summary of the conversation.

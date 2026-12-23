# threads

A small CLI for a "threads" ledger: one Markdown file per stream of work, so a single
long-running Claude Code session can juggle several things without losing track of them.

Each thread is `<slug>.md` in `$THREADS_DIR` (default `~/.local/state/threads`):

```
---
title: <one line>
status: working | waiting: me | waiting: <person, CI, deploy> | parked | done
ticket: DDM-1234            # or none
updated: 2026-12-05
links:
  - ...
---
## Goal
## State
## Next
## Log
- 2026-12-05: <decision or event>
```

## Install

```
cargo install --git https://github.com/tjwaterman99/threads --root ~/.local
```

## Use

```
threads                          # open threads: waiting on me, working, waiting on others, parked
threads ls --all                 # include done
threads show <slug>              # any unique substring of the slug works
threads path <slug>
threads new <slug> --title "..." [--ticket KEY] [--goal "..."]
threads status <slug> "waiting: me"   # validates, bumps `updated`, warns if Next is empty
threads log <slug> "decided X"        # appends to ## Log, bumps `updated`
threads done <slug> "outcome"
threads archive [--dry-run]           # done for 30+ days -> archive/ (with a same-named folder)
threads lint                          # format checks; exit 1 on errors
threads context                       # short summary (under 2 KB) for an agent hook
```

## Claude Code skill

The repo is also a Claude Code plugin with one skill, `threads`: the file format, the commands and
the rules an agent follows (match every ask to a thread, write before stopping, answer "what's
open?" from the ledger).

```
/plugin marketplace add tjwaterman99/threads
/plugin install threads@threads
```

## Claude Code hook

Load the open threads into every session (startup, resume, `/clear`, after compaction):

```json
"hooks": {
  "SessionStart": [
    { "hooks": [ { "type": "command",
                   "command": "$HOME/.local/bin/threads context 2>/dev/null || true",
                   "timeout": 10 } ] }
  ]
}
```

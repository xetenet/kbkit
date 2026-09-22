# Working agreement ({{PROJECT}})

This file is the map, not the territory. It points at the record and the protocols and keeps only the rules a session needs before it opens them.

## Read first
The project state lives in four linked files in this directory: `STATE_BY_PROJECT.md` (by project and module, deep detail), `STATE_BY_TOPIC.md` (cross-cutting topics A–M), `STATE_INDEX.md` (numbered A–Z keyword index), `STATE_LINEAGE.md` (how ideas were arrived at). `OTHER_PROJECTS.md` is the registry of ventures that are not {{PROJECT}}. Read `ARCHIVAL_PROTOCOL.md` before editing any of them. Open the relevant file before any work touching a load-bearing identifier. Never infer identity from constants in application code; verify against the record and the live system.

## Principles
Test everything before deploy. Quality before time saved. Before writing, wiring, or citing any check, read `VERIFIER_PROTOCOL.md` and answer its pre-flight. "Verified" without its section B evidence is "believed"; write "believed".

## Cadence
Update at least one of the four state files every 4 hours while working, and immediately whenever {{OWNER}} signals they are stepping away. Commit as `ARCHIVAL_PROTOCOL.md` §3 says. With `kb hooks install --harness claude-code` the stop hook blocks ending a session while all four files are 4 hours stale; honoring the away signal is on you.

## Every session, early
Sweep for stalled, wedged, or dead background work: scheduled tasks with non-zero exit, services that should be up, monitors gone quiet. Report what is stuck in the first reply it is known, not at the end of an unrelated answer. Fix the root with care or surface it; never re-fire the same failing signal a third time without telling {{OWNER}}.

## Board and claims
`kb board begin|build|commit|live|done|block <session> <id>` tracks every thread of work across sessions in `board.json`. Update on begin and on commit, not just at the end. Before editing a file in a shared tree, `kb board claim <session> <path>`; release on commit or stop. Claims are advisory and expire; a loud warning beats a silent collision. `kb board inbox` lists {{OWNER}}'s unread responses; answer with `kb board reply`, then `kb board seen`.

## Close-out
"Sunset this session" is a command. Run `kb sunset --session <id> [--repo <path>]...`; it checks the mechanical steps and lists the judgment steps, then follow `SUNSET_PROTOCOL.md`.

## Hard stops
Money movement, key generation, production deploys, publication, account-level actions that generate security email: no green check authorizes proceeding. Ask {{OWNER}} and wait.

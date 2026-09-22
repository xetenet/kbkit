# Working agreement ({{PROJECT}})

This file is the map, not the territory. It points at the record and the protocols; it does not restate them.

## Read first
The project state lives in four linked files in this directory: `STATE_BY_PROJECT.md` (by project and module, deep detail), `STATE_BY_TOPIC.md` (cross-cutting topics A–M), `STATE_INDEX.md` (numbered A–Z keyword index), `STATE_LINEAGE.md` (how ideas were arrived at). `OTHER_PROJECTS.md` is the registry of ventures that are not {{PROJECT}}. Read `ARCHIVAL_PROTOCOL.md` before editing any of them. Open the relevant file before any work touching a load-bearing identifier. Never infer identity from constants in application code; verify against the record and the live system.

## Principles
Test everything before deploy. Quality before time saved. Before writing, wiring, or citing any check, read `VERIFIER_PROTOCOL.md` and answer its pre-flight. "Verified" without its section B evidence is "believed"; write "believed".

## Cadence
Update at least one of the four state files every 4 hours while working, and immediately whenever {{OWNER}} signals they are stepping away. Commit after every edit (`ARCHIVAL_PROTOCOL.md` §3). No hook enforces the clock yet; both are on you.

## Every session, early
Sweep for stalled, wedged, or dead background work: scheduled tasks with non-zero exit, services that should be up, monitors gone quiet. Report what is stuck in the first reply it is known, not at the end of an unrelated answer. Fix the root with care or surface it; never re-fire the same failing signal a third time without telling {{OWNER}}.

## Board and claims
No board tool ships yet. Until one does, record every thread of work you begin, commit, finish, or block in `STATE_BY_PROJECT.md` under the project's open items, dated, so another session can pick it up cold.

## Close-out
"Sunset this session" is a command. Follow `SUNSET_PROTOCOL.md` step by step; no tool walks it yet.

## Hard stops
Money movement, key generation, production deploys, publication, account-level actions that generate security email: no green check authorizes proceeding. Ask {{OWNER}} and wait.

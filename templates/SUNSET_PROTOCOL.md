# {{PROJECT}} Sunset Protocol

**Trigger:** {{OWNER}} says "sunset this session" (or sunset, wind down, close this out). It is a command, not a farewell. It means: make this session's work permanent, findable by other sessions, and safe to walk away from.

A sunset is not done when the summary is written. It is done when another session, or {{OWNER}} next week, can find the work without asking anyone.

`kb sunset --session <id>` checks the mechanical steps (lint, filed within 4 hours, record committed and verified, board threads not left at building, claims released, each `--repo` clean and pushed) and refuses to pass while one fails; the judgment steps it prints are yours.

## 1. Record

Per `ARCHIVAL_PROTOCOL.md`: file each fact into the section it belongs to in file 1, add cross-cutting entries to file 2, index genuinely new concepts, add lineage entries that meet the bar.

Include the unfinished and the ugly: what is half-built, what is uncommitted and where, what is blocked and on whom, what was tried and failed.

Retract what turned out wrong. If something filed earlier this session proved false, correct it in place with a dated note.

## 2. Commit, locally, everywhere touched

- The record: `git add` the files you edited, commit, and tag the day if this is the last session (`kb git tag`). Never `git add -A`.
- Every code repository touched this session: commit, or record in file 1 exactly why not, with the path. "Left uncommitted" is acceptable only when written down.
- Respect each repository's gates. A sunset does not authorize skipping one. If a gate blocks, that is the recorded state.

## 3. Apprise the knowledge base

- Confirm `kb lint` passes and the record commit landed.
- If a retrieval index exists, rebuild it so the day's work is searchable, not just present.
- Update memory for anything durable about how {{OWNER}} works or a standing decision.

## 4. Make it visible to other sessions

- Set the real status of every board thread this session touched: built, committed, live, done, or blocked. A thread left at "building" when it is blocked is a lie the next session will act on.
- Add a note, a decision sentence, and a recommendation so another session can pick it up cold.
- Release every file claim this session holds.

## 5. Push work of note

"Of note" means anything another machine or person may need. Local-only work is one disk failure from gone.

- Push the branch and **verify the push landed**: the first number of `git rev-list --left-right --count HEAD...@{u}` reads `0`. A push that printed an error and scrolled away is not a push.
- Record **which branch and where**, by name, in file 1.
- **The record directory never goes to a remote.** Do not push anything containing key material or credential-shaped files. When unsure, do not push and record why.

## 6. Leave the machine safe

- Stop what should not outlive the session: local test servers, emulators, one-off background jobs.
- Leave running what {{OWNER}} depends on. Sunset is not shutdown.
- Note anything deliberately left running, and why.

## 7. Report, short

- What landed, with commit hashes and branch names.
- What did not land, and what blocks it.
- What is running that will outlive the session.
- The single next thing whoever picks this up should do.

## Failure modes this exists to prevent

- Committed but invisible: work in git that no board thread or state file points at.
- Recorded but stale-located: "it's committed" without the branch, so the next session reads a dead one.
- Claims left held: a closed session blocking files it no longer needs.
- Local-only: a fix that exists on exactly one disk.
- Success-only records: the blockers are the part the next session needs most.

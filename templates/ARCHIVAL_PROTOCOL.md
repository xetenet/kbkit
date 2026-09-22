# {{PROJECT}} Archival Protocol

Read this before editing any file in the record. Installed {{DATE}} by kbkit for {{OWNER}}.

## 1. The canonical files

| File | Organized by | Purpose |
|---|---|---|
| `STATE_BY_PROJECT.md` (file 1) | project → module, numbered `§` | Deep detail. Everything about one codebase stays connected regardless of which session or date touched it. Start here for the full story on a specific system. |
| `STATE_BY_TOPIC.md` (file 2) | cross-cutting topic, lettered A–M | The same facts regrouped by theme, so a thread that touched several projects reads as one narrative. Short entries that cite the `§` in file 1 where the detail lives. |
| `STATE_INDEX.md` (file 3) | numbered A–Z keyword index | One numbered entry per concept, named entity, incident, or tool, cross-referencing `§` sections in file 1 and topic letters in file 2. Use it like a book index. |
| `STATE_LINEAGE.md` (file 4) | numbered `L<n>` entries | How {{OWNER}} arrived at each settled belief: the dated chain from prompt to landing. The genealogy, not the fact. |
| `OTHER_PROJECTS.md` | registry | One pointer entry per venture that is not {{PROJECT}}: what it is, repo, where its own detailed store lives, standing rules, last-known status with a date. Rules a side project teaches go into file 2. Its detail does not. |

`§0` at the top of file 1 is the quick-reference: the standing DO-NOT-SHIP checklist, the table of load-bearing identifiers that must never be confused, and a dated overall-status block. With the claude-code hooks installed, the session-start hook injects it, together with `ATTENTION.md` when that file is non-empty.

## 2. Filing rules

Every session that produces a fact worth remembering (a decision, a finding, a deploy, a blocker, an incident, a design idea deliberately deferred) files it:

1. **File 1 first.** Find the `§` section the fact belongs to. Use the index if unsure. Add a dated bullet in the right subsection at the same level of detail as its neighbors. Never append a dated block to the bottom of the file. If no section fits, create one and index it in the same edit.
2. **File 2 only if cross-cutting**: a security finding, an {{OWNER}}-attributed decision, a launch-readiness change, or anything touching a theme that spans projects. Cite the `§` you just wrote.
3. **Index only for a genuinely new concept.** Most updates fold into an existing entry. Any content change to file 1 or file 2 must be reflected in the index in the same edit if it introduced a new concept, section, or incident.
4. **Lineage when the bar is met**: the fact changed behavior on a critical path (money, safety, or the integrity of data), set architecture or protocol direction, reversed a prior belief, created standing infrastructure or a standing rule, or {{OWNER}} called it a turning point. Append-mostly. Supersede with a dated addendum, never rewrite a chain.
5. **Commit** (see §3). This is what makes the day rewindable.

Rules that apply to every entry:

- **Identifiers are copied byte for byte**, never retyped: addresses, hashes, keys by fingerprint, versions, branch names.
- **Status words are never paraphrased**: fixed, held, deferred, cannot-fix, undeployed, unverified. Any deferred item (a held fix, a paused deploy, an unshipped change) keeps its exact status word every time it is touched. Never let a later edit imply it shipped.
- **Wrong facts are corrected in place** with a dated note saying what was wrong. A wrong fact in the record is worse than none.
- **Record the ugly**: the unfinished, the uncommitted with its path, the blocked and on whom, the tried-and-failed. A success-only record is how the next session repeats the failure.
- **Every entry carries an absolute date.** Convert "yesterday", "next week", "last session" to a date when filing.
- **Never drop a "noted for later" idea.** File it under the project's open items. These are often the highest-value entries.

If unsure where something belongs, file it under the most specific file 1 section that exists. File 2 and the index can be reconciled later; a fact that never reaches file 1 is the one way to lose it.

**Cadence.** While actively working, at least one of the four files is updated at least every 4 hours. When {{OWNER}} signals they are stepping away, write the current state first, regardless of the clock. The stop hook enforces the 4-hour clock; a time-boxed skip marker (`.kb-skip-until`, first line an RFC 3339 time) opts a session out until that time.

## 3. Rewind: git, allowlist-only, no remote

The record directory is a git repository that tracks **only** the files named in `.gitignore`'s allowlist. Everything else (boards, logs, caches, indexes) is ignored by default. To track a new file, add an explicit `!name` line with a dated comment saying why, then `kb manifest accept` and record the hash and reason in topic C, since `.gitignore` is a hashed rule file.

- Commit at the end of every session that edited the record, and after any edit that touched an identifier: `git add <files>` then `git commit -m "YYYY-MM-DD: what changed"`. Never `git add -A`.
- Tag the last commit of each day: `kb git tag` (creates `state-YYYY-MM-DD` on HEAD).
- Rewind one file to a day: `kb git rewind state-YYYY-MM-DD STATE_BY_PROJECT.md`. This is a checkout of the path followed by a commit, never a reset. History is kept, so a botched rewind is itself rewindable.
- Inspect without touching: `git show state-YYYY-MM-DD:STATE_BY_PROJECT.md`.
- **This repository has no remote.** The pre-push hook refuses every push. It exists for rewind, not for sharing. A copy elsewhere is a separate repository, made only after a secrets scan.

The pre-commit hook runs `kb lint --staged`: unresolved `§` and `L` references and key-shaped strings block the commit. Missing dates and relative-date words are warnings; run `kb lint --strict` to see them fail.

## 4. Verify

`kb verify` recomputes the hash of every rule document and hook against `MANIFEST.json`, reports any that changed or went missing since install or since the last `kb manifest accept`, refuses a repository with a remote, and reports a hook that is not executable in the git index. A rule that changed without a matching dated note in file 2 topic C is drift, not an update. After a deliberate rule edit, run `kb manifest accept` and record the new manifest hash in file 2 topic C with the date and reason.

## 5. Migration of an existing log

If notes already exist in chronological form, the reorganization is the first job and it is judgment work. The tooling around it is not:

1. `kb migrate freeze <file>` copies the original into `archive/` and records its SHA-256 in `archive/FROZEN.json`; record the printed line in topic C. The original is never edited again and cannot be re-frozen with different content.
2. File each fact into the four files, tagging migrated entries with a provenance pointer to the original line range, e.g. `[L120-134]`.
3. `kb migrate sample <name> --n 40 --seed <s>` draws a deterministic sample of passages. A second session or agent, never the one that migrated, checks each one and records the result with `kb migrate verdict <name> --seed <s> --miss <numbers> --checker <who>`; the miss count is written by the tool.
4. Fix every miss. Swap only when a fresh sample returns zero misses.

## 6. Views are never sources

Any generated view (HTML navigator, dashboard, calendar, search index, JSON export) is rebuilt from these files on every load and is never edited by hand. A note-taking app pointed at this directory is a window on the record, not the record.

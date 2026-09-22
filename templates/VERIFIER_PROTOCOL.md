# {{PROJECT}} Verifier Protocol

Read this before writing, wiring, or citing any check: a test, a gate, a monitor, a tripwire, a benchmark, a hook, a hash comparison, a "verified" line in a report. Installed {{DATE}}.

The single question behind every row: **if the thing I actually care about went wrong, is there a state of the world where this check still passes?** If you can name one, the check is not finished.

## A. Pre-flight

Answer every line before calling anything verified. The incident column is yours to fill as your own history accumulates; a row without an incident has not yet cost you anything, which is the cheapest time to honor it.

| # | Question | Incident that made it a rule |
|---|---|---|
| 1 | **Have I seen it red?** A check never observed failing has proven nothing. Break the input deliberately once and watch it fail before trusting a green. | |
| 2 | **Is the input fresh?** Rebuild, re-sync, or re-fetch the thing under test as part of the run, not as a prior step someone remembers. | |
| 3 | **Is the reference independent?** If the reference comes from the same code path, the same assumptions, or the same author's understanding, agreement measures consistency, not correctness. | |
| 4 | **Does the predicate equal the condition?** Name the condition you care about, then ask whether the check tests that or something adjacent to it. | |
| 5 | **Does it cover every path to the same state?** Enumerate each instruction, route, or entry point that can produce the guarded outcome. A control on one path and absent on another is decorative. | |
| 6 | **Does it detect non-start and intervals**, not just completion? Completion signals cannot see work that never began. Add an "expected but absent" oracle with an owner and a schedule. | |
| 7 | **Does the artifact survive relocation?** Verify on a machine, path, or user that did not build it. | |
| 8 | **Do benchmark inputs match the real distribution** on the dimension cost scales with? Synthetic data is fine for correctness and useless for performance. | |
| 9 | **Is the control mechanical, or prose aimed at a model?** Ask whether the model or the operator can comply falsely. If yes, move the control into a script, a hook, a file the tool cannot read, a permission the runtime enforces. | |
| 10 | **Did the config take effect?** Read it back from where the runtime reads it, not from where you wrote it. | |
| 11 | **Does it fail closed?** Security-relevant config is explicit or absent, never quietly defaulted. A non-parse never parses into a permissive value. | |
| 12 | **Is "verified" sourced from evidence produced this run**, or from a backlog line or a conversation summary? A claim's confidence is not evidence. | |
| 13 | **Can the human reviewer actually see what they are approving?** Re-derive the sensitive value independently and compare, so a redirected outcome fails a check rather than a judgment call. | |
| 14 | **Do labels and status lines rot?** A label is a claim about the corpus. Put a re-check on a schedule, or record that nothing re-checks it. | |
| 15 | **Does the check self-verify** before trusting its own output? Refuse loudly on mismatch instead of shipping a bad result silently. | |
| 16 | **Is this a hard stop, not a verification?** Money movement, key generation, production deploy, publication: no green authorizes proceeding. Park, ask {{OWNER}}, wait. | |

If any line is "no" or "don't know", the honest status is **UNVERIFIED** and the report says so in that word.

## B. What a "verified" line must contain when filed

1. The command or procedure that produced the evidence, runnable by another session.
2. Input provenance: commit hash, file hash, build id, or identifier plus version, and that it was fresh.
3. The red run: when and how the check was observed failing, or the explicit note that it never has been.
4. The reference and why it is independent.
5. Scope: the paths and entry points covered, and the ones explicitly not covered.
6. Date and session id.

"Verified" without these is "believed". Write "believed".

## C. Language rules for reports

- Never "should work", "looks right", "I'm confident". Either **VERIFIED** (with B above), **UNVERIFIED**, or **ASSUMED**.
- A control that reported green through an incident is reported as **hollow**, named, and filed under file 2 topic B.
- When correcting a prior claim, say so unprompted and name the original claim. The correction is worth more than the finding.

## D. Maintenance

New instances of any row are appended to that row's incident column with a date and an index number. A genuinely new shape gets a new row. This file is hashed in `MANIFEST.json`; after editing it, run `kb manifest accept` and record the reason in file 2 topic C.

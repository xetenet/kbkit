# Roadmap

Design notes for later versions. The sections marked BUILT IN 0.1.6 describe what shipped, and the README is the authority on how it behaves; everything else here is not built.

## Requirements as stated

- Privileged documents live in a separate sealed store: their chunks, lexical index, vectors, and log entries, encrypted as one unit. Encrypting chunk text alone leaks through term statistics and embeddings.
- Per-user identity, not a single passphrase. Employees exist and the record is editable, so every privileged action must name who did it, and revoking one person must not rotate everyone's secret.
- A disclosure log: every privileged passage returned by search or get, the user id, the client that asked, and the time, as Merkle log entries. Readable by an admin role only.
- Export of a corpus is a per-user sealed copy: the copy opens only with that user's passphrase, and the export is itself a logged disclosure.
- Screenshot, clipboard, and print events belong in the same log. The binary cannot observe them; only an OS-level companion agent can. Out of scope for `kb` itself, in scope for the design.

## Shape

- One store key per privileged store, wrapped once per user under a key derived from that user's passphrase (Argon2id). A user slot is added by an admin and removed on departure. This is the LUKS keyslot shape.
- ChaCha20-Poly1305 for the sealed blob. No hand-rolled cryptography; audited crates only, and `cargo audit` runs over the lockfile before every release.
- Unlock at a prompt, never on the command line. The key lives in the serving process for its lifetime; `kb lock` or exit forgets it.
- Roles: `admin` (manage slots, read the disclosure log), `user` (unlock, search, ingest into the privileged store). Both are entries in the same log.
- Search merges the open privileged store with the ordinary one; a locked store is invisible, not an error.

## Stated limits

- Once unlocked, passages go to the model and to the embedding endpoint like any other. Clearance protects the store at rest and from other processes, not from the model the user opened it for.
- The plaintext of a privileged document still exists wherever it originally lived.
- A logged disclosure is a record, not a prevention.

## Added 2026-09-22, later the same day

### Marks are checked three ways (BUILT IN 0.1.6)

- The path mark in `.kbignore` stays the declaration. The ingest report counts every file skipped for it and names each only by a hash of its path.
- Content as a second opinion: privilege-shaped headers and identifiers put an unmarked file on a review list; `--quarantine-suspects` holds those out of the index until a person decides.
- A separate small classifier model, pinned by name and hash, asked one fixed question per document at temperature zero. It may only escalate a document to the review list; it can never clear a human mark, because the text it reads is the attacker's text. Agreements and escalations go in the Merkle log with the model id.
- Sampled human verdicts over the index, reusing `migrate sample` and `verdict`, give a dated miss count per checker.

### Every guard has a switch, and off is never silent (BUILT IN 0.1.6)

- `kbkit.toml` at the root, `[guards]` table, every guard on by default, one line to turn one off. Per-run flags remain for one-offs.
- Every ingest report and every `kb serve` start prints the guard set; the Merkle log records its hash per ingest; the file is manifest-tracked so a change is drift until accepted and dated.
- Two are not switches: the secrets scan on record commits, and `registrar apply`'s refusal to write `§0` or `ATTENTION.md`.
- The settings table states what each switch frees. Only the privilege audit model frees anything measurable, so kb launches that server itself for the duration of the pass and terminates it after, confirming the process is gone; off means never launched. `kb doctor` lists any model process kb started that is still resident; `kb models stop` ends them. The same launcher can start and stop the embedder around an ingest.

### Delegation: the user's model as the user's hands (0.2)

- `kb serve --operator` exposes an operator tool set over MCP: set a guard, set the root, ingest, run the audit, start or stop a model, read the report. Same code paths as the CLI. Plain `kb serve` stays read-only.
- Authority is inherited from the user who started the serve; a model never has a role of its own.
- Every operator action is logged with the user id, the client name the model announced, the action, and the settings hash before and after.
- Human-only, answered with "ask the owner": forcing `init` over a foreign repository, discarding uncommitted work, notarizing or publishing, deleting a key slot, and the two non-switch guards.

### The lock in the other direction (0.2)

- A per-user delegation policy names which operator tools that user's agents may call, from everything down to read-only. An admin sets it for anyone; a user can tighten their own.
- The policy changes only at the keyboard, by a command a person runs with the passphrase prompt. It is not in the operator tool set, so an agent can tighten but never loosen its own leash.
- Policy changes are logged under the person who made them; `kb doctor` shows the effective policy per user; a forbidden call gets a refusal that names the policy.
- Defaults: operator mode off unless asked for; guard changes locked even in operator mode until the owner loosens that in one logged line.

### First run is a setup, not a default (BUILT IN 0.1.6)

- The installers launch nothing: the macOS package ships without scripts and the archives have no installer. The binary detects a first run itself: any command against a root with no `kbkit.toml`.
- At a terminal the command stops and opens `kb setup`: one question per setting with its default and a one-line explanation, `?` for the longer explainer, "keep everything" in one keystroke. It writes the settings file, prints the guard set, and logs that setup ran under the user who ran it.
- Not at a terminal, the command refuses with an offer: "first run: settings have not been chosen; run `kb settings --for-user` to open them for the person you work for, then retry." A delegate does not choose the owner's settings by omission, but it can put them in front of the owner.
- `kb settings --for-user` serves the page on the loopback and opens it in the user's desktop browser; with no desktop it prints one line with the address for the human. It waits until the person saves or a timeout passes and exits zero on save, so the agent's next call works. The save is logged as "opened by an agent, saved by the user."
- Limit in 0.1.6: the agent that launched the page can post to it, since the one-time token exists on the same machine. A post that lowers protection is written but not in effect until a person approves it at a terminal; one that keeps or raises protection takes effect at once. Saving with the user's passphrase and the delegation lock come in 0.2.
- `kb settings` serves one page on the loopback with every setting, its value, and its tooltip, opens it in the browser, runs only while the command runs, and authenticates the page with a one-time token in its URL. Same schema and same file as the wizard.
- No nagging after the first run; the file is the record and a change shows as drift in `kb verify`.

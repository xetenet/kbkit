# Privileged store: design notes for 0.2

Captured 2026-09-22 from the owner's requirements while 0.1.4 was being cut. Not built. Nothing here is a claim about the shipped binary.

## Requirements as stated

- Privileged documents live in a separate sealed store: their chunks, lexical index, vectors, and log entries, encrypted as one unit. Encrypting chunk text alone leaks through term statistics and embeddings.
- Per-user identity, not a single passphrase. Employees exist and the record is editable, so every privileged action must name who did it, and revoking one person must not rotate everyone's secret.
- A disclosure log: every privileged passage returned by search or get, the user id, the client that asked, and the time, as Merkle log entries. Readable by an admin role only.
- Export of a corpus is a per-user sealed copy: the copy opens only with that user's passphrase, and the export is itself a logged disclosure.
- Screenshot, clipboard, and print events belong in the same log. The binary cannot observe them; only an OS-level companion agent can. Out of scope for `kb` itself, in scope for the design.

## Shape

- One store key per privileged store, wrapped once per user under a key derived from that user's passphrase (Argon2id). A user slot is added by an admin and removed on departure. This is the LUKS keyslot shape.
- ChaCha20-Poly1305 for the sealed blob. No hand-rolled cryptography; audited crates only, and the supply-chain check covers them.
- Unlock at a prompt, never on the command line. The key lives in the serving process for its lifetime; `kb lock` or exit forgets it.
- Roles: `admin` (manage slots, read the disclosure log), `user` (unlock, search, ingest into the privileged store). Both are entries in the same log.
- Search merges the open privileged store with the ordinary one; a locked store is invisible, not an error.

## Stated limits

- Once unlocked, passages go to the model and to the embedding endpoint like any other. Clearance protects the store at rest and from other processes, not from the model the user opened it for.
- The plaintext of a privileged document still exists wherever it originally lived.
- A logged disclosure is a record, not a prevention.

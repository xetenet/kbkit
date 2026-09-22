# kbkit

A knowledge base for a solo operator working with many AI coding sessions, built so that a fact is filed once in the place it belongs, another session can find it cold, nothing drifts stale without something noticing, and every "verified" claim carries the evidence that produced it.

kbkit is one binary, `kb`. It lays down the record, the rules, and the controls, and then proves each control by driving it red and green before it reports success. The rules are documents; the controls are code. The code contains no comments by design. This file is where the what and the why live, module by module, in the order they were built.

## Handing this to a model

Give a coding model exactly this and nothing else:

```
Install kb from the release for this platform and confirm its SHA-256 matches the downloads list.
Run: kb init --owner "<name>" --project "<project>" --root <directory>
Do not proceed if selftest prints anything other than PASS.
Read WORKING_AGREEMENT.md, ARCHIVAL_PROTOCOL.md, and VERIFIER_PROTOCOL.md in the record directory.
File facts as those documents direct. Never edit a file named in MANIFEST.json without running kb manifest accept and recording the reason.
```

There is nothing for the model to design. Every decision that could be made wrong by a model in a hurry is already made by the binary, and the ones that cannot be made by code are written in the three documents it reads.

## Install

Prebuilt binaries, with SHA-256 for each, are listed on the downloads page (see Releases). Build from source with the pinned toolchain:

```
cargo build --release --locked
```

`rust-toolchain.toml` pins the exact compiler. On a Windows machine that has both a GNU and an MSVC toolchain of that version installed, rustup may pick the GNU one and fail on `dlltool`; set a directory override to the MSVC toolchain. That override is local to the machine and does not change the pin.

Requirements: git on PATH. Nothing else. There is no network access in any command.

## Verify what you were given

`MANIFEST.json` in the record lists the SHA-256 of every rule document and hook as installed. `kb verify` recomputes them and reports any file that changed. The manifest's own hash is printed at install and written into `STATE_BY_TOPIC.md` topic C, so the record carries a dated statement of what its rules were.

For the source tree, `kb manifest source --dir <checkout>` prints a manifest over `src/`, `templates/`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `LICENSE`, and this README, and prints that manifest's hash to stderr. A release lists that hash. A checkout whose source-manifest hash matches is the code described here, complete.

## Quick start

```
kb init --owner "Ada" --project "orrery" --root ~/orrery-record
cd ~/orrery-record
git add STATE_BY_PROJECT.md STATE_BY_TOPIC.md STATE_INDEX.md STATE_LINEAGE.md OTHER_PROJECTS.md \
        MANIFEST.json ARCHIVAL_PROTOCOL.md VERIFIER_PROTOCOL.md SUNSET_PROTOCOL.md \
        WORKING_AGREEMENT.md roles/registrar.md .gitignore .githooks/pre-commit .githooks/pre-push
git commit -m "2026-09-21: record created"
kb git tag
kb verify
```

Then read `WORKING_AGREEMENT.md`. It is short and it points at everything else.

## Commands

| Command | What it does |
|---|---|
| `kb init --owner .. --project .. [--force] [--no-selftest]` | Writes the record and rule documents, initializes the git repository with hooks and no remote, writes `MANIFEST.json`, runs the selftest. Exits non-zero if the selftest fails. |
| `kb lint [--strict] [--staged]` | Resolves every `§` and `L` reference, checks dates, checks index freshness, scans for key-shaped strings. `--staged` also scans staged blobs; the pre-commit hook runs this. Errors fail; `--strict` makes warnings fail too. |
| `kb verify` | Recomputes rule-file hashes against the manifest and refuses a repository that has a remote. |
| `kb manifest accept` | Re-baselines the manifest after a deliberate rule edit and prints the new hash to record in topic C. |
| `kb manifest show` | Prints the manifest. |
| `kb manifest source --dir <checkout>` | Prints a source-tree manifest and its hash. |
| `kb selftest [--keep]` | Builds a throwaway record in a temp directory and drives every control red and green. |
| `kb git tag` | Tags HEAD `state-YYYY-MM-DD`. |
| `kb git rewind <tag> <file>..` | Restores files from a day tag and commits the restore. Never resets. |

`--root <dir>` or `KB_ROOT` selects the record; the default is the current directory.

## The modules, in the order they were built

### `paths`

What: the file names of the record and the list of tracked files.
Why: every other module names files by these constants, so a rename is one edit and the allowlist in `.gitignore`, the manifest, and the lint agree on what "the record" is.

### `templates`

What: the rule documents and state-file skeletons, compiled into the binary and rendered with the owner, project, date, and the absolute path of the `kb` executable.
Why: a record that depends on a templates directory being present is a record that can be installed incomplete. Compiling them in means the binary's hash covers the rules. The rendered documents are:

- `STATE_BY_PROJECT.md`, file 1, by project and module with numbered `§` sections. `§0` holds the DO-NOT-SHIP checklist, the load-bearing identifier table, and the dated overall status.
- `STATE_BY_TOPIC.md`, file 2, cross-cutting topics A–M with short entries citing file 1.
- `STATE_INDEX.md`, file 3, a numbered A–Z index citing `§` sections and topic letters.
- `STATE_LINEAGE.md`, file 4, numbered `L` entries for how ideas were arrived at.
- `OTHER_PROJECTS.md`, the pointer registry for ventures that are not the project.
- `ARCHIVAL_PROTOCOL.md`, the filing rules, the git rewind rules, the migration scaffold, and the rule that views are never sources.
- `VERIFIER_PROTOCOL.md`, the sixteen pre-flight questions, what a verified line must contain, and the language rules for reports.
- `SUNSET_PROTOCOL.md`, the close-out command and its seven steps.
- `WORKING_AGREEMENT.md`, the short map that points at the rest.
- `roles/registrar.md`, standing orders for the daily role that keeps the record true.
- `.gitignore`, allowlist-only.
- `.githooks/pre-commit`, which runs `kb lint --staged`; `.githooks/pre-push`, which always refuses.

The four state files and the registry are written once and then belong to the operator. The rule documents are hashed.

### `manifest`

What: SHA-256 over the rule documents and hooks, saved as `MANIFEST.json`; `verify` recomputes and diffs; `source_tree` does the same over a source checkout.
Why: a rule that was quietly softened is the failure mode of a record maintained by models. The hash makes an edit to a rule a visible event that has to be accepted on purpose and recorded with a reason. The manifest's own hash is recorded in the state files at install so the record carries a statement of its rules that the manifest cannot rewrite about itself. `verify` also refuses a repository with a remote, because the record must never be pushed; the pre-push hook refuses the act and `verify` refuses the configuration.

### `secrets`

What: line-level detection of key-shaped strings: PEM private keys, base58 secret keys, 64-byte JSON arrays, `0x` hex private keys, common API token prefixes, JWTs, and 12- or 24-word lowercase lines that look like seed phrases.
Why: once secret material is in git history it cannot be recalled. The scan reports the pattern name and line number and never prints the matched text. It runs over every tracked file on every lint and over staged blobs in the pre-commit hook. It is deliberately narrow: public identifiers such as addresses and hashes belong in the record and are not flagged.

### `lint`

What: five checks over the record. Every `§` reference in any state file resolves to a heading in file 1. Every `L` reference in the index resolves to a heading in file 4. Every entry carries an absolute date and no relative-date word. File 1 or file 2 modified more recently than the index is reported. Key-shaped strings are errors.
Why: the record's structure is its retrieval. A `§` that points at nothing is a fact the next session cannot find. A missing date is a fact that cannot be judged for rot. The index check is the Registrar's daily coherence question made mechanical. Reference and secret failures are errors and block a commit; date and freshness findings are warnings so an existing record can adopt the tool and pay down the list.

### `gitrepo`

What: thin wrappers over the git command: init with `core.hooksPath=.githooks` and `core.autocrlf=false`, remote listing, staged-file listing and staged-blob reading, add, commit, day tags, and rewind as checkout-then-commit.
Why: hooks live inside the record directory so the manifest covers them; a hook in `.git/hooks` is invisible to the hash. `autocrlf=false` keeps the hook scripts runnable by `sh` on Windows. Rewind is never a reset: history is kept, so a botched rewind is itself rewindable.

### `init`

What: creates the directories, renders the templates without overwriting existing files unless forced, creates an empty `ATTENTION.md`, initializes git, writes the manifest, inserts the manifest hash into topic C, runs the selftest, and prints the next three steps.
Why: the install has to be a single command with a single exit code, because the model running it must not be given room to decide what "installed" means. A failing selftest makes `init` exit non-zero.

### `selftest`

What: builds a throwaway record in a temp directory and, for each control, applies the mutation that must make it fail and then the restore that must make it pass. Prints a table with a red column and a green column and exits non-zero unless every row has both.
Why: a control that has never been seen failing has proven nothing. The controls covered: lint on a clean record, an unresolved `§`, an unresolved `L`, a key-shaped string, a clean commit passing through the hook, a commit carrying a key-shaped line refused by the hook, a push refused by the hook and the remote flagged by `verify`, and a modified rule document detected by `verify`. The fake key used in the test is assembled at runtime so the source tree itself never contains one.

### `cli` and `main`

What: argument parsing and dispatch; every command returns an exit code and errors go to stderr with a `kb:` prefix.
Why: the exit code is the contract. Hooks, schedulers, and models read nothing else reliably.

## Not built yet

These are on the plan and are not in the binary. Nothing in the record claims otherwise.

- **Harness hooks as the binary.** `kb hook start|stop|compact` for session-start injection of `§0` and `ATTENTION.md`, stop-blocking when all four state files are stale past 4 hours with a time-boxed skip marker, and compaction guards that demand an UNFILED STATE section. Installed per harness with `kb hooks install --harness claude-code`; other harnesses get the git-hook substitute and an UNVERIFIED line for what it cannot cover.
- **Board.** `kb board` threads, statuses, advisory file claims with expiry, inbox and reply, rendered as one local HTML page.
- **Sunset.** `kb sunset` walking the seven steps and refusing the closing report until each is answered.
- **Registrar.** `kb registrar run [--deep]` producing the harvest bundle, calling a local model, validating every proposal with lint before applying, writing rejects to a directory the apply step cannot read, ending every report with NOT checked this run.
- **Migrate.** `kb migrate freeze` and `kb migrate sample` for reorganizing an existing chronological log with a frozen original and a tool-written miss count.
- **Doctor.** `kb doctor` checking git, the model runtime, model files by hash, disk, RAM, and the harness before install.
- **Retrieval, as a bolt-on.** kbkit does not embed or search. Retrieval is supplied by a separate local tool (kbforge: verbatim passages with file and section, weak matches labeled, tamper-evident ingest log, rejects written where the ingest step cannot read them) pointed at the record directory as a collection. `kb search` will be a thin call into it and `kb doctor` will report whether it is installed and which version. It ships as its own artifact with its own hash on the same downloads list; the kbkit binary stays small and model-free.
- **Models and minimum spec.** An embedding model and a small instruct model, pinned by file hash after a bench on real corpus. Until that bench runs the spec line is UNVERIFIED and the manifest carries no model entries.
- **Packaging and the downloads list.** A notarized macOS dmg, a Windows zip, a Linux tarball, each hashed, plus this README and the source-manifest hash, all reachable from one downloads page.

## License

MIT.

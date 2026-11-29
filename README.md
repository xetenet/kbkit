# kbkit

[![ci](https://github.com/xetenet/kbkit/actions/workflows/ci.yml/badge.svg)](https://github.com/xetenet/kbkit/actions/workflows/ci.yml)

- `kb` is one Rust binary that keeps a project's record as four state files in a git repository and checks them: references and dates, key-shaped strings, and a manifest of SHA-256 hashes for the rule documents.
- It indexes a folder of text into `.kb/` (BM25, literal match, and optional embeddings, fused by reciprocal rank), logs every ingest in an append-only hash chain with a Merkle root, and prints verbatim passages with their source.
- It serves six read-only tools over MCP on stdio and plain HTTP on loopback; `kb selftest` drives the controls to fail and to pass in a throwaway record.

Quick start, with [uv](https://docs.astral.sh/uv/) on Windows, macOS or Linux:

```
uvx xete-kbkit setup
```

Other ways to install are under [Install](#install).

```
 RECORD  (git repository)                       FOLDER TO INDEX  (--root)
 STATE_BY_PROJECT.md  STATE_BY_TOPIC.md          any text or Markdown files,
 STATE_INDEX.md       STATE_LINEAGE.md           filtered by .kbignore rules
 ATTENTION.md  MANIFEST.json  *_PROTOCOL.md
        |                                                |
        | kb lint, kb verify,                            | kb ingest
        | git hooks, harness hooks                       | ignore -> reader -> chunk
        v                                                v
 +-------------------------+     +------------------------------------------+
 | secrets scan            |     | .kb/                                     |
 | reference + date lint   |     |   chunks.json  docs.json  config.json    |
 | manifest hash check     |     |   bm25.json    vindex/    floor.json     |
 +-------------------------+     |   ingest-report.json                     |
                                 |   log.jsonl   append-only, Merkle root   |
                                 +--------------------+---------------------+
                                                      |
                              BM25 + literal + dense (optional) -> RRF -> floor
                                                      |
              +---------------------------+-----------+---------------+
              | kb search                 | kb serve --stdio          | kb serve --http
              | verbatim passages         | MCP, JSON-RPC             | loopback by default
              +---------------------------+---------------------------+
          six read-only tools: kb_search kb_sources kb_coverage kb_fields kb_get kb_timeline
```

| Measured 2026-11-28 | Result |
|---|---|
| Release binary (`cargo build --release --locked`) | 5,784,928 bytes |
| Process start, `kb --version`, median of 20 | 3.9 to 5.6 ms |
| `kb search`, median of 20, lexical and literal arms | 23.2 to 23.7 ms |
| `kb search`, median of 20, hybrid with a fake embedding endpoint | 36.0 to 37.0 ms |

Corpus `kbkit-self-corpus`: this repository's source and docs at commit `efcd1c6`, 84 files, 828,478 bytes, 288 chunks. Machine: Apple M5 Ultra, 256 GB RAM, macOS 27.2, kbkit 0.1.6, other processes running (load average 8 to 9). The fake endpoint returns 8-dimension test vectors, so the hybrid row measures kb's own work, not retrieval quality. Commands, spread, and the full table: [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

A knowledge base for a solo operator working with many AI coding sessions, built so that a fact is filed once in the place it belongs, another session can find it cold, nothing drifts stale without something noticing, and every "verified" claim carries the evidence that produced it.

kbkit is one binary, `kb`. It lays down the record, the rules, and the controls, and then proves each control by driving it to fail and to pass before it reports success; the few rows that are baselines with nothing to fail say `n/a` in the red column. The rules are documents; the controls are code. The code contains no comments by design. This file is where the what and the why live, module by module, in the order they were built.

## Handing this to a model

Give a coding model exactly this and nothing else:

```
Install kb: uv tool install xete-kbkit (or download the release archive for this platform and confirm its SHA-256 matches SHA256SUMS before opening it).
Run: kb init --owner "<name>" --project "<project>" --root <directory>
If it answers "first run", run: kb settings --for-user --root <directory>, tell the person the page is open, and wait for it to exit 0; then run kb init again.
Do not proceed unless kb init exits 0 and printed `selftest: PASS`.
Read WORKING_AGREEMENT.md, ARCHIVAL_PROTOCOL.md, and VERIFIER_PROTOCOL.md in the record directory.
File facts as those documents direct. Never edit a file named in MANIFEST.json without running kb manifest accept and recording the reason.
```

There is nothing for the model to design. Every decision that could be made wrong by a model in a hurry is already made by the binary, and the ones that cannot be made by code are written in the three documents it reads.

## Install

With uv, one line runs the setup on any of the three platforms:

```
uvx xete-kbkit setup
```

`uv tool install xete-kbkit` installs `kb` for good. The wheels cover Windows x86-64, macOS 11 or later on Apple silicon, and Linux x86-64 with glibc 2.39 or later (Ubuntu 24.04, Debian 13, Fedora 40, and newer); on an older Linux, build from source. The PyPI package is named `xete-kbkit` because `kbkit` there is an unrelated project; it carries the same binaries as the release, the macOS one signed with the XETENET LLC Developer ID. `uvx xete-mcp --kbkit` hands off to the same setup for people who already use the xete MCP server.

Without uv, the binaries, with SHA-256 for each, are attached to each release at https://github.com/xetenet/kbkit/releases, with `SHA256SUMS` beside them; the macOS dmg opens to a signed, notarized installer. Build from source with the pinned toolchain:

```
cargo build --release --locked
```

`rust-toolchain.toml` pins the exact compiler. On a Windows machine that has both a GNU and an MSVC toolchain of that version installed, rustup may pick the GNU one and fail on `dlltool`; set a directory override to the MSVC toolchain. That override is local to the machine and does not change the pin.

Requirements: git on PATH. Nothing else. The only network use is the endpoints you name: an embedding endpoint (`--embed-url`, `KB_EMBED_URL`), a rerank endpoint (`--rerank-url`, `KB_RERANK_URL`), a chat endpoint for the registrar (`--model-url`, `KB_MODEL_URL`), the HTTP port you bind with `kb serve --http`, and the embedding and rerank URLs recorded in `.kb/config.json` at ingest, which `search` always uses and `serve` and `doctor` use unless overridden (`serve` can also disable the dense arm with `--no-embed`). Query text is sent to the embedding endpoint and, when one is configured, to the reranker; at ingest every chunk goes to the embedding endpoint; the registrar sends the state files and the harvested transcripts to the chat endpoint. An endpoint whose host is not `localhost` or a loopback address is refused unless `--allow-remote-endpoints` is given, and `doctor` does not contact a refused one, `kb serve` prints where queries go when it starts, redirects are never followed, and a response is capped at 64 MiB. `kb selftest` opens ports on the loopback interface only, and writes its throwaway record and a throwaway machine key under the system temp directory. Ingest keeps one random machine key outside the record, under `%APPDATA%\kbkit` on Windows and `$XDG_CONFIG_HOME/kbkit` (by default `~/.config/kbkit`) elsewhere, or wherever `KB_MACHINE_KEY` names; see `machinekey`.

## Verify what you were given

`MANIFEST.json` in the record lists the SHA-256 of every rule document and hook as installed. `kb verify` recomputes them and reports any file that changed. The manifest's own hash is printed at install and written into `STATE_BY_TOPIC.md` topic C, so the record carries a dated statement of what its rules were.

For the source tree, `kb manifest source --dir <checkout>` prints a manifest over every non-hidden file under `src/`, `templates/`, `tests/`, `packaging/`, and `docs/`, except `__pycache__` and a `dist/` directly under any of them (the release output), plus `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `LICENSE`, `SECURITY.md`, `.gitignore`, `.gitattributes`, and this README, and prints that manifest's hash to stderr. A release lists that hash. A checkout whose source-manifest hash matches the release's has the same content in every one of those files as the checkout that built it.

## Quick start

```
kb init --owner "Ada" --project "orrery" --root ~/orrery-record
cd ~/orrery-record
git add STATE_BY_PROJECT.md STATE_BY_TOPIC.md STATE_INDEX.md STATE_LINEAGE.md OTHER_PROJECTS.md \
        MANIFEST.json ARCHIVAL_PROTOCOL.md VERIFIER_PROTOCOL.md SUNSET_PROTOCOL.md \
        WORKING_AGREEMENT.md roles/registrar.md ATTENTION.md .gitignore .githooks/pre-commit .githooks/pre-push
git commit -m "2026-09-21: record created"
kb git tag
kb verify
```

Then read `WORKING_AGREEMENT.md`. It is short and it points at everything else.

## Commands

| Command | What it does |
|---|---|
| `kb init --owner .. --project .. [--force] [--no-selftest]` | Writes the record and rule documents, initializes the git repository with the hooks executable on disk and in the index and no remote, writes `MANIFEST.json` and records its hash in topic C, runs the selftest. Exits non-zero if the selftest fails. A plain re-run over a complete record never re-baselines the manifest: it verifies instead and exits non-zero on drift. If a rule file is missing, the re-run restores it and then re-baselines, which also accepts any edit to the other rule files, so run `kb verify` first. `--force` rewrites the rule documents and hooks only, keeping a dated `.before-force-` copy of each one it changes, re-baselines the manifest, and records the new hash in topic C; the state files always belong to the operator. This is also the upgrade path when the `kb` binary moves, since the pre-commit hook bakes in its absolute path. |
| `kb lint [--strict] [--staged]` | Resolves every `§` and `L` reference, checks dates, checks index freshness, scans for key-shaped strings. `--staged` also scans staged blobs; the pre-commit hook runs this. Errors fail; `--strict` makes warnings fail too. |
| `kb verify` | Recomputes every rule file's hash against the manifest, reports modified and missing files, refuses a repository that has a remote or a hook that is not executable in the index, and reports UNVERIFIED outside a git repository. |
| `kb manifest accept` | Re-baselines the manifest after a deliberate rule edit and prints the new hash to record in topic C. |
| `kb manifest show` | Prints the manifest. |
| `kb manifest source --dir <checkout>` | Prints a source-tree manifest and its hash. |
| `kb selftest [--keep]` | Builds a throwaway record in a temp directory and drives every control to fail and to pass. |
| `kb git tag` | Tags HEAD `state-YYYY-MM-DD`. |
| `kb git rewind <tag> <file>.. [--discard-uncommitted]` | Restores files from a day tag and commits the restore. Never resets history, and refuses to overwrite uncommitted changes to those files unless told to. |
| `kb ingest [--embed-url URL] [--embed-model M] [--query-instruct S] [--rerank-url URL] [--include-privileged]` | Indexes the root directory into `.kb/`: ignore rules, reader, chunker, lexical index, the dense index when an endpoint is given, and the append-only ingest log. Environment equivalents: `KB_EMBED_URL`, `KB_EMBED_MODEL`, `KB_QUERY_INSTRUCT`, `KB_RERANK_URL`. Every store file except the append-only log is written through a temp file and rename after all reading is done; after an embedding failure the lexical store is still rewritten and the vectors that did embed are kept for reuse, and the exit code is non-zero. Also non-zero if any file was unreadable or too large. |
| `kb search "<query>" [-k N] [--json] [--full]` | Literal, lexical, and dense arms fused, re-scored by the reranker when one is recorded at ingest; relevance labeled per passage; verbatim passages with document, section, tier, and per-arm ranks. |
| `kb serve [--stdio] [--http HOST:PORT] [--http-allow-remote] [--embed-url URL] [--rerank-url URL] [--no-embed]` | The six read-only tools over MCP on stdio (default) and/or plain HTTP on a local port, from one shared in-memory index. The embedding endpoint defaults to the one recorded at ingest (also `KB_EMBED_URL`). |
| `kb setup` | At a terminal: every setting with its default and an explanation, then a record laid down or a folder prepared to index. The install line above runs it. |
| `kb settings [--for-user] [--approve] [--no-open] [--timeout-min N]` | Opens the settings page on this machine. `--for-user` is for an agent: it opens the page for the person it works for and waits for Save. `--approve` shows a `kbkit.toml` that was not saved here, or that lowers protection, and asks a person at the terminal to approve it. |
| `kb privilege review` / `mark <id>` / `clear <id> [--all-future]` / `marked` / `cleared` / `unmark <id>` / `unclear <id>` / `audit` / `sample --seed S [--n N]` / `verdict --seed S --miss 2,7 --checker <who>` | The privilege review list and its rulings, the audit model, and sampled checks of the index. Clearing and removing a ruling need a person at a terminal. |
| `kb models list` / `kb models stop` | Model servers kb started, and stopping them with confirmation that each is gone. |
| `kb explain <path>` | The `git check-ignore -v` answer for a path under the root: which `.kbignore` rule, file, and line decided it, in a sentence. |
| `kb hook start\|stop\|compact --phase pre\|post` | The harness hooks as the binary: session-start injection of `§0` and `ATTENTION.md`, stop-blocking when all four state files are 4 hours stale (a `.kb-skip-until` marker opts out until its time), and the compaction guards. |
| `kb hooks install --harness claude-code [--settings PATH]` | Adds the four hook entries to the harness settings file, by default the user-wide `~/.claude/settings.json`, which applies them to every project; pass a project's `.claude/settings.json` to scope them, idempotently, and reads them back before reporting success. `--harness git` prints what the git hooks already cover and exits non-zero for what they cannot. |
| `kb board begin <s> <id> [--title] [--note]`, `build\|commit\|live\|done <s> <id> [--note]`, `block <s> <id> --note`, `set <s> <id> <status> [--title] [--note] [--decision] [--rec]`, `rm`, `show`, `render [--out FILE]`, `claim <s> <path>.. [--note] [--ttl-min 120]`, `release <s> [path..]`, `claims`, `inbox`, `reply <s> <id> --text`, `seen <s> <id>`, `idea-done <n>`, `session <s> --name` | The live task board in `board.json`: threads with a closed status set, advisory file claims with expiry, the owner's inbox with captures, the agent's reply, one HTML page from `render`. |
| `kb sunset --session <id> [--repo PATH]... [--json]` | The close-out checklist: lint, filed within 4 hours, record committed and verified, board threads not left at building, claims released, each repo clean and pushed. Exits non-zero while a mechanical step fails; prints the judgment steps it cannot check. |
| `kb doctor [--embed-url URL] [--rerank-url URL] [--settings PATH] [--json]` | Environment and store health: git, record verify and cadence, index consistency, Merkle log, floor, embedding and rerank endpoints, disk, RAM, harness hooks, no remote. |
| `kb migrate freeze <file>` / `sample <name> --n N --seed S` / `verdict <name> --seed S --miss 2,7 --checker <who>` | The migration scaffold: freeze an original under `archive/` with its hash, draw a deterministic sample for an independent checker, record the miss count. |
| `kb registrar run [--deep \| --window-hours H] --transcripts DIR... [--model-url URL] [--model M]` / `apply <proposals.json>` | The daily record-keeping role: coherence via lint, harvest of recent transcripts with key-shaped lines withheld, model proposals (`KB_MODEL_URL`, `KB_MODEL`) validated by lint before they land, rejects written where apply cannot read them, a timestamped report ending with NOT checked this run. |
| `kb log verify` / `kb log proof <seq>` / `kb log check <seq> <size> <entry_hash> <root> <proof>..` | Verify the append-only ingest log's hash chain and Merkle root, print an inclusion proof for one entry, or check a proof against a root without the log. |

`--root <dir>` or `KB_ROOT` selects the record; the default is the current directory. `kb ingest` and `kb init` need settings chosen by a person first; `search`, `serve`, `doctor`, and `registrar run` use the approved settings, or the defaults with every guard on, and say which. `--allow-remote-endpoints` or `KB_ALLOW_REMOTE_ENDPOINTS` lets any command contact an endpoint that is not on this machine.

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

What: SHA-256 over the rule documents and hooks, saved as `MANIFEST.json`; building it fails if any rule file is missing; `verify` recomputes over the union of the manifest and the rule list so a deleted file is reported missing rather than accepted; `source_tree` does the same over a source checkout, skipping hidden directories and `__pycache__`.
Why: a rule that was quietly softened is the failure mode of a record maintained by models. The hash makes an edit to a rule a visible event that has to be accepted on purpose and recorded with a reason. The manifest's own hash is recorded in the state files at install so the record carries a statement of its rules that the manifest cannot rewrite about itself. `verify` also refuses a repository with a remote, because the record must never be pushed; the pre-push hook refuses the act and `verify` refuses the configuration.

### `secrets`

What: line-level detection of key-shaped strings: PEM private keys, base58 secret keys, 64-byte JSON arrays, `0x` hex private keys, common API token prefixes, JWTs, and 12- or 24-word lowercase lines that look like seed phrases.
Why: once secret material is in git history it cannot be recalled. The scan reports the pattern name and line number and never prints the matched text. It runs on every lint over every file kb tracks by name and over `archive/`, and over staged blobs in the pre-commit hook; any other file added to the allowlist is scanned only when it is staged. It is deliberately narrow: public identifiers such as addresses and hashes belong in the record and are not flagged.

### `lint`

What: five checks over the record. Every `§` reference in any state file resolves to a heading in file 1. Every `L` reference in an index entry's citation tail, the part after the last em dash, resolves to a heading in file 4, so an "L1" in prose is not a citation. Every entry carries a calendar-valid date and no relative-date word. File 1 or file 2 committed more recently than the index, by git history when the record is a repository and by modification time otherwise, is reported. Key-shaped strings are errors, scanned in every file kb tracks by name and in `archive/`, read leniently so a non-UTF-8 byte cannot hide a key, and an unreadable tracked file is itself an error.
Why: the record's structure is its retrieval. A `§` that points at nothing is a fact the next session cannot find. A missing date is a fact that cannot be judged for rot. The index check is the Registrar's daily coherence question made mechanical. Reference and secret failures are errors and block a commit; date and freshness findings are warnings so an existing record can adopt the tool and pay down the list.

### `gitrepo`

What: thin wrappers over the git command: init with `core.hooksPath=.githooks` and `core.autocrlf=false`, staging the hooks with the executable bit set in the index so a record moved to macOS or Linux keeps working hooks, remote listing, index modes, last-commit time per file, staged-file listing and staged-blob reading, add, commit, day tags, and rewind as checkout-then-commit. `rewind` refuses to overwrite uncommitted changes to the named files unless `--discard-uncommitted` is passed.
Why: hooks live inside the record directory so the manifest covers them; a hook in `.git/hooks` is invisible to the hash. `autocrlf=false` keeps the hook scripts runnable by `sh` on Windows. Rewind is never a reset: history is kept, so a botched rewind is itself rewindable.

### `init`

What: creates the directories, renders the templates without overwriting existing files unless forced, creates an empty `ATTENTION.md`, initializes git, writes the manifest, inserts the manifest hash into topic C, runs the selftest, and prints the next three steps. It refuses a git repository that has a remote, and, unless `--force`, a directory that already has a `.gitignore` it did not write, a git `core.hooksPath` pointing elsewhere, or active hooks in `.git/hooks`; with `--force` it keeps a copy of the replaced `.gitignore`. It prints the git settings it changed.
Why: the install has to be a single command with a single exit code, because the model running it must not be given room to decide what "installed" means. A failing selftest makes `init` exit non-zero.

### `selftest`

What: builds a throwaway record in a temp directory and, for each control, applies the mutation that must make it fail and then the restore that must make it pass. Prints a table with a red column and a green column and exits non-zero unless every row has both; a row that only proves a green path prints `n/a` in the red column rather than a claimed red. The temp directory is removed on every exit path unless `--keep` is given.
Why: a control that has never been seen failing has proven nothing. The table `kb selftest` prints is the list of controls, one row each with what was driven to fail and what passed. The fake keys used in the test are assembled at runtime so the source tree itself never contains one.

### `cli`, `main`, and `lib`

What: argument parsing and dispatch, with one line of help for every command and subcommand; every command returns an exit code and errors go to stderr with a `kb:` prefix. Text taken from documents is printed with control characters replaced, so a document cannot drive the terminal.
Why: the exit code is the contract. Hooks, schedulers, and models read nothing else reliably.

## The engine: ingestion and vectoring, ported from kbforge

kbforge is a private, unreleased Python appliance of roughly 55,000 lines for verbatim retrieval over document corpora; it is not available to readers of this repository. Its ingestion and retrieval core was cherry-picked into kbkit as native Rust so the knowledge base can be searched without a second install. What was taken, what was left, and how the port was checked:

**Reference, not reimplementation.** kbforge's Python runs only on the author's build machine, where a private generator drove the original code over fixed inputs and recorded its outputs as the JSON fixtures in `tests/golden/`, with the kbforge commit and generation time in `tests/golden/PROVENANCE.json`. The committed fixtures are the reference a reader can check against; the generator stays private with kbforge. `tests/golden.rs` runs the Rust port over the same inputs and compares: tokens exactly, BM25 scores and reciprocal-rank fusion to a relative tolerance of one part in a billion, chunk boundaries and tiers exactly, block texts and section locators exactly, decoded bytes exactly, the constraint grammar's parse and match results exactly, extracted dates exactly and their spans after byte-to-character conversion, and every ignore decision with its causing rule and line. That is the independent reference the verifier protocol asks for. Eleven golden suites, all passing. A composed check, also private, sits above them: it builds the same corpus with kbforge's own pipeline, serves it with kbforge's own MCP service, and compares search order for five queries, coverage tiers, and the source list against `kb serve` over the same files. It compares the lexical and literal arms only: kbforge is built with a constant embedding stub and kbkit runs without an endpoint. It is not run by `cargo test`. Its last run is recorded at the end of this file. Its one finding during the port was the literal stage's two guards, a six-word minimum and no promotion when more than k chunks contain the phrase, which the port had left out and which are now shared by the CLI search and the service.

**Left out on purpose.** PDF, EPUB, and email readers; the sealed privileged store; the signal extractors other than dates. The record is Markdown and text, and each of those is a separate decision with its own weight. `[privilege]` rules take effect: a privileged file is skipped at ingest unless `--include-privileged` is given and is named only by a hash of its path, and a malformed privilege rule stops the run.

**Known divergences from kbforge.** A no-match ignore decision carries no kind, where kbforge's dataclass defaults it to "scope". HTML is stripped by a small tag remover, not kbforge's structure-preserving one. The floor's calibration tie-break is not golden-verified because no calibration fixture exists yet. The per-chunk heading path is not ported; chunks carry the block's running section instead, which is what kbforge's chunk metadata also carries. Three chunker fixes depart from kbforge: a packed chunk that follows an oversized block names its own first block, page, and section, where kbforge carries the earlier block's; the sentence tier never emits a chunk made only of the overlap sentence it kept; and keeping overlap never pushes a chunk past the hard maximum, the overlap is trimmed instead. The golden checks the first against the block the chunk's text starts in rather than kbforge's value, and `tests/chunk_rules.rs` checks all three.

### `kbtypes`

What: typography folding, whitespace collapse, and the content-derived identifiers. A chunk id is the first sixteen hex characters of the SHA-256 of its normalized text; a document id is the same over its bytes.
Why: identity derived from content means two runs over the same text agree without coordination, and a re-ingest is a set union rather than a merge.

### `ignore`

What: `.kbignore` files in gitignore syntax with three deliberate departures: every exclusion is recorded with the rule, file, and line that caused it; `explain` renders the `git check-ignore -v` answer in a sentence; scope and privilege are different kinds. Built-in scope rules exclude filesystem litter, archives, hidden files, dependency trees, and binaries, and a rule in the root `.kbignore` overrides a built-in because the last match wins. A negation in a `.kbignore` below the root cannot re-include anything a built-in rule or a `[privilege]` rule excluded, so a vendored folder cannot widen its own scope; a negation of a plain root rule still works, matching kbforge. A privileged file is skipped at ingest, counted, and named in the manifest and the log only by a hash of its path; `--include-privileged` indexes it.
Why: silent exclusion is the failure a knowledge base cannot afford. "Why is this document missing" must always have an answer in the record.

### `reader`

What: bytes to blocks. Strict UTF-8 with a Windows-1252 fallback; refusal of container magics and NUL bytes; an HTML sniff that does not trust the extension; paragraph splitting; page-number and index-row drops; a running section locator from level one to three headings; prose metrics that label, never reject; the rule that a document made only of short fragments is kept as one block rather than erased. A file with 10,000 or more form feeds is refused as not a document.
Why: every one of those rules cost kbforge a real defect, and each is the kind a later edit "simplifies" away. They are listed in kbforge's contracts and the goldens pin them.

### `chunk`

What: the fallback ladder. Pack parser blocks without splitting one; if a block is too big, split at sentence ends with one sentence of overlap; if there are no sentence ends, cut blind and say so through the tier. Target 2,800 characters, hard maximum 3,400, minimum 200, and a document shorter than the minimum becomes its own single chunk instead of vanishing. A short paragraph that cannot be packed with a neighbour, because an oversized block sits on each side, falls under the minimum and is not indexed, as in kbforge. A document's tier is the most degraded one any of its blocks needed, and every later chunk of that document carries it, as in kbforge. Document warnings from the reader carry a code word, optionally followed by a colon and detail. `whole_document_below_min_block`: every block was shorter than the minimum, so the whole text is one block. `no_text_extracted`: the document yielded nothing. `not_prose`: no sentence-ending punctuation at prose density, which is what navigation chrome and unrecovered OCR look like; it labels, it does not reject.
Why: the chunk is the deliverable a reader sees, sized for comprehension. The tier is recorded so a query can tell "nothing matched" from "this document was cut blind". Lengths are measured in characters, not bytes, to match the reference.

### `bm25`

What: Okapi BM25 over an incremental inverted index, kbforge's k1 of 1.5 and b of 0.75, the +1 IDF variant that never goes negative, and a tokeniser that keeps `1044-7`, `MSA-2019`, and `17.5` whole, folds NFKC, drops apostrophes, turns dashes into spaces, and does no stemming and no stopwords. The tokeniser version is written into the saved index and a mismatch refuses to load.
Why: the lexical arm exists to be exact. A tokeniser that splits an identifier destroys the one thing this arm does better than the dense arm, and an index built by a different tokeniser under-matches silently.

### `fusion`

What: reciprocal rank fusion with competition ranking and ties broken by id, so the fused order depends on the corpus and not on iteration order. A literal stage ahead of fusion: if the normalized query text sits inside a chunk, that chunk is the answer and no ranking model votes.
Why: cosine, BM25, and cross-encoder scores are not commensurable, and adding them hands the ranking to whichever arm has bigger numbers that day. The literal stage exists because fusion discards magnitude, which is right until a sixteen-word exact match ranks fourteenth.

### `floor`

What: the relevance floor. Three verdicts, strong, weak, and uncalibrated, never a boolean. It labels and never filters. Thresholds live in the store beside the index with the evidence they were measured from, and an absent floor reports uncalibrated in band. Calibration tooling is not ported; a `floor.json` written by kbforge's calibrator is read as is.
Why: the top row of a search over the wrong corpus is noise wearing the clothes of an answer. kbforge measured its best threshold rejecting about one real answer in eight, and a hidden answer is indistinguishable from an absent one, so results always come back, marked.

### `vindex`

What: one contiguous float32 matrix of unit vectors, cosine by dot product, top-k with stable ties. Each row carries an embed signature, an HMAC-SHA256, truncated to 128 bits, of the embedding configuration and the text under a random key that never leaves this machine, so a changed model or an edited chunk re-embeds, an unchanged one is reused, and vectors that arrived inside someone else's `.kb/` are never reused, because they were not signed under this machine's key. `search` and `serve` drop any row that does not verify under the key, and serve lexical and literal results only when none does. Save writes the raw matrix and a header with the matrix's SHA-256; load refuses a matrix whose hash or norms do not match. The header's row and dimension counts are multiplied with overflow checks and must agree with the id list, and a non-finite norm is refused.
Why: reuse saves the model round trip, and the keyed signature is what makes reuse safe: an unkeyed hash of public inputs could be forged by whoever shipped the store. The hash on load means an edited or truncated vector file is refused rather than served.

### `embed`

What: an HTTP client for any llama.cpp-compatible `/v1/embeddings` endpoint. Batches of 32, results re-sorted by the server's index field, retry with backoff on 5xx and transport failures, never on 4xx. Bisecting embed: a single rejected chunk is isolated by halving, at the cost of re-sending the chunks around it, about n/32 + 10 extra calls for n chunks; and at query time a server that is down fails in one attempt; at ingest the retries back off for about two minutes first. Responses are read with no redirects and a 64 MiB cap, the returned indices must be exactly the input positions, and a vector above 16,384 dimensions is refused.
Why: a long build has to ride out a server restart, and one oversized chunk must not kill the batch it sits in.

### `store`, `ingest`, `search`

What: the store lives in `.kb/` under the ingested directory: chunk texts, document records with hashes, the configuration (its hash is derived on demand), the lexical index, the vector index, the floor, the ignore manifest, the ingest report, and the append-only ingest log. `kb ingest` walks the directory under the ignore rules, reads and chunks, rebuilds the lexical index exactly, embeds what has no matching signature, and writes a report that ends with a NOT done section. `kb search` runs the arms that exist, fuses, labels with the floor, and prints verbatim passages with document, section, tier, and per-arm ranks. Symbolic links are never followed or read and are listed in the report, a `.kb` that is itself a link is refused, files over 50 MiB are skipped and listed, and every line the secrets scan flags is withheld from the index and counted per document, including every line of a key array that spans lines and a PEM or PGP private key block from BEGIN to END, or to the end of the file when END is missing; lines are dropped as bytes, so a Windows-1252 document keeps its other characters. Privileged files are named in the report, the manifest, and the log only by a hash of their path. On Unix the store directory is created mode 0700 and its files 0600. `doctor` re-hashes every source against the hash recorded at ingest and reports drift. A `.kb/` you did not build describes whatever its author chose: `kb ingest` rebuilds the text and lexical index from the files and re-embeds every vector, and a shipped `floor.json` is read only for its three known arms, but the simplest rule is to delete a `.kb/` you did not build before ingesting.
Why: the report's NOT done section is the honest form of a partial result. An index built lexical-only says so on every search.

Measured 2026-09-21 on the Windows build machine at commit fe05706 with `kb ingest` over a copy of five record documents: debug build, lexical only, 1.1 MB, 491 chunks, 4 seconds. Dense against Qwen3-Embedding-0.6B f16 in llama.cpp on the same machine: 491 chunks at dim 1024 in 5 minutes 47 seconds; the re-run reused all 491 in 0.4 seconds.

### `fakeembed`

What: a test double on a random local port that answers `/v1/embeddings` with deterministic vectors, returns them in reversed order, rejects any input containing a poison marker with 400, and can be told to fail its first N requests with 503. It also answers `/v1/rerank`, with a 500 when the poison marker is present, which the rerank control depends on. It stops when dropped.
Why: the dense path needs red runs that do not depend on a model being up. The selftest uses it to prove that batch order is restored, the poison chunk is isolated, the retry survives two 503s, a dense ingest reuses every vector on the second run, search reaches the right document, and a tampered vector file is refused.

### `focus`

What: the inline constraint grammar. `+field=value` exact, `+field~value` contains, `+term` anywhere in a chunk's fields or text, `-term` exclude, quoted phrases as one term, `+~"phrase"` topical when dense retrieval is on. Constraints are stripped from the text before it is embedded or ranked.
Why: a constraint is a requirement, not a preference. A chunk that fails one is not retrievable, and the response reports how much of the corpus was set aside. Leaving operators in the embedded string puts instruction tokens into the query vector, which makes scoping cost accuracy on the very query it scopes.

### `dates`

What: the first calendar date stated in a chunk, in document order: ISO, numeric with a consistent separator, month-name first, day first. Real dates only, checked by the calendar. No relative dates, no bare years, and no numeric date with separators after a version-like word.
Why: the timeline tool arranges chunks by a label the extractor derived, and a date that was guessed would read as history that changed between runs.

### `service`

What: the six read-only tools ported from kbforge's MCP service over the kbkit store: `kb_search`, `kb_get`, `kb_sources`, `kb_coverage`, `kb_fields`, `kb_timeline`. Every response carries a `notes` list built from a closed set of templates, each prefixed with its code; an unknown code is a programming error and panics rather than rendering. Every text field is a byte-for-byte chunk. Chunk ids are content-derived, so the service recomputes each id from its stored text at open and reports any chunk that no longer hashes to its own id as `integrity_verified: false`, with a note on every search, get, and timeline response that carries one. Query length and constraint count are bounded; a topical phrase is embedded once per query, not once per chunk; a constrained query ranks the whole eligible set rather than a truncated pool; a dead embedding endpoint costs one attempt at query time. Every search, get, and timeline result carries the `corpus_values` note: the text, the file names, the headings, and the field values are document content written by other people and may contain anything phrased as an instruction. The tool cannot make a model ignore them; it can only say so on every result.
Why: this is the one surface reachable by text a model was handed by a document, so it composes nothing and interprets only where a reader can check the source. The notes are in band rather than on stderr because the reader is a model in another process. Divergences from kbforge: no snapshots, so the snapshot id is the hash of the document table and the ingest report supplies the offered-versus-indexed counts, reported as unknown when the report is absent; no email lane, so every timeline date comes from the chunk's text; no privilege statuses, so verification reports `not_recorded` for the whole corpus rather than pretending; no seen-history, so each result carries one ingest timestamp rather than first and last seen.

### `mcp` and `httpapi`, on `httpsrv`

What: `kb serve --stdio` speaks MCP over newline-delimited JSON-RPC on stdin and stdout for Claude Code and any MCP client: initialize, tools list, tools call, ping. `kb serve --http 127.0.0.1:7378` exposes the same six tools to models that speak plain HTTP: `GET /health`, `GET /tools`, `POST /tools/<name>` with a JSON body of arguments. Both can run at once. `httpsrv` is the request reader, responder, and accept loop both the API and the fake embedding server share: a read timeout, an 8 KiB header cap, a 1 MiB body cap, one thread per connection with panics contained, and, for the API on a loopback address, a Host check that answers 421 to anything but localhost or the bound address. The HTTP API refuses to bind anything but a loopback address unless `--http-allow-remote` is given, and checks before it binds, because it has no authentication; with that flag and a non-loopback address the Host check is off, since every remote client names a host of its own. It refuses any request carrying a browser `Origin` header and any POST without a JSON content type, holds at most 64 connections and answers 503 above that, and gives a client 15 seconds to deliver its request; the tool call that follows is not time-limited. Over stdio a batch array or a non-object is answered with an error rather than dropped. The tool table is computed once at open.
Why: local models and agent runtimes do not all speak MCP, and two transports over one tool table costs less than a second tool table. Every tool is annotated read-only, and the control behind the annotation is that no write path exists in the service module.

### `hooks`

What: the three harness guards as the binary. Session start emits the record's `§0` block verbatim plus `ATTENTION.md` when it is non-empty; stop blocks when the root is not a record, and otherwise when the newest state file is 4 hours old, dated in the future, or unreadable, unless `.kb-skip-until` names a future time; compaction adds the UNFILED STATE demand before and the re-file instruction after, and ignores the skip marker. The session-start text is capped at 9,500 characters, under the harness limit, and says so when it truncates. `kb hooks install` writes the four entries with the canonical root path into the harness settings file, replaces an entry for the same root that points at a different binary, and reads the file back before it reports success. The stop hook reads the harness's `stop_hook_active` flag and blocks once per turn, then warns instead, so a moved or unreadable record cannot trap a session. `kb hooks install` writes through a symbolic link rather than replacing it, keeps the file's mode, keeps a first copy beside it as `settings.json.before-kb-hooks`, removes only kb's own entries from a hook group, and refuses a binary or record path containing a character a shell would interpret. The file is rewritten with its keys in sorted order; the first copy keeps the original layout.
Why: a rule aimed at a model is a request; a hook is a control. The install reads back because a settings key written to the wrong place is a change that did not happen.

### `board`

What: threads keyed by session and id with a closed status set, advisory file claims that expire, an inbox of the owner's unread responses and chat requests, the agent's reply, and a single HTML render. Housekeeping such as reply and seen never bumps a thread's date.
Why: work that other sessions cannot see is work they will redo or collide with. The board file is read and rewritten whole with no lock, as the tool it replaces was; two sessions saving in the same instant lose one write. Claims are advisory because a hard lock held by a crashed session is worse than a loud warning.

### `sunset`

What: the close-out checklist as code for the steps code can check, and as a printed list for the ones it cannot. A session id the board has never seen fails; a repository with no upstream fails the pushed step rather than warning; a branch behind its upstream passes it, since the check is that nothing local is unpushed.
Why: a sunset that records only successes is how the next session repeats the failure, and the steps most often skipped, releasing claims and naming the pushed branch, are exactly the mechanical ones.

### `doctor`

What: one table of checks with statuses OK, INFO, WARN, MISSING, DRIFT, FAIL, UNCALIBRATED, NOT CONFIGURED, and UNVERIFIED, over git, the record, the store's three indexes and log, the floor, both model endpoints, disk, RAM, the harness hooks, and the no-remote rule. Exits non-zero on a failing check.
Why: an install has to be gated on what is actually present. UNVERIFIED is printed where a measurement could not be taken rather than a guess.

### `migrate`

What: freeze an original under `archive/` with its hash recorded, refuse to re-freeze different content under the same name, draw a deterministic seeded sample of passages of at least the block minimum, and record a verdict with the miss numbers and the checker's name, once per sample: a judged sample is neither re-judged nor re-drawn, and a second opinion draws a new seed.
Why: reorganizing a chronological log is where a model veers most. The tool cannot do the filing, but it can make the original immutable, the sample reproducible, and the miss count something a second session writes rather than the migrating one.

### `registrar`

What: the daily role. Coherence is `kb lint`. Harvest reads text files newer than the window from the transcript directories, withholds any line the secrets scan flags, caps the bundle and says so, and asks an OpenAI-compatible chat endpoint for a JSON array of proposals, each an anchor line and one dated bullet. `apply` inserts a proposal only if the anchor matches exactly one line outside `§0`, the bullet is one dated line with no control characters and no key-shaped string, and lint reports no error that was not there before; otherwise it restores the file and writes the proposal to `registrar/rejected/`, a directory `apply` refuses to read from. Writes are atomic and keep the file's line endings. Lineage arrives as one-line candidates; only the owner writes an `## L` entry. Every report ends with NOT checked this run. Withholding covers a key block from its BEGIN line to its END line, or to the end of the text when there is no END, the window must be a positive number of hours, a proposals file is capped at 1 MiB when written and when read, and `apply` prints every applied bullet in full. The record outside `§0` is model-writable through this path by design; `§0` and `ATTENTION.md`, which the start hook injects into every session, are never written by any kb command after `kb init` creates them, and are exactly as trustworthy as every process with write access to the record directory.
Why: the failure mode of a knowledge base is stale truth. The model may only propose; the record accepts what lint accepts, and a rejected proposal cannot be re-fed through the same door.

### `mlog`

What: an append-only JSON-lines log with a hash chain and an RFC 6962 Merkle tree, a port of kbforge's log with the same entry-hash layout, payload canonicalization, leaf and node prefixes, and inclusion proofs. Ingest writes one `config` entry per run and one `ingest` entry per file that was excluded, unreadable, empty, or indexed; files skipped for size are listed in the report but not logged. `verify` stops at the first broken link rather than counting past it, refuses any digest that is not 64 lowercase hex characters, and surfaces an uncommitted partial line at the end of the file. Payloads with non-integer numbers are refused at append because their text form differs between implementations. The log is the one store file appended in place rather than written through a temp file, and an append refuses to run if the file changed size since it was opened.
Why: the corpus is what survived ingest, not what was offered, and a log that can be edited in place cannot say which. The golden generates a log with kbforge's Python under fixed clocks and compares every entry hash, the root, and two inclusion proofs.

### `rerank`

What: a client for the llama.cpp `/v1/rerank` endpoint, batched by count and by estimated tokens, with results re-indexed rather than read in order because the endpoint returns them sorted. In `kb_search` the fused pool of at least forty is re-scored, literal hits stay on top, the rerank score becomes the floor's preferred arm, and a failed call degrades loudly with the fused order kept.
Why: a cross-encoder reads the query and the passage together, which is the one arm that can tell "about Paris" from "answers this question about Paris". Zipping its sorted output against the input order attaches the best score to the first document, a ranking that is wrong in a way that looks entirely reasonable.

### `netclient`

What: the one HTTP agent every outbound client uses: a fixed timeout, no redirects, a 64 MiB response cap, and the loopback check behind `--allow-remote-endpoints`.
Why: four clients with four sets of limits is how one of them ends up with none.

### `machinekey`

What: one random 32-byte key per machine, created at the first dense ingest with the operating system's random source and stored in hex, mode 0600 in a 0700 directory on Unix. It signs every vector row. A key file that is not 64 hex characters stops the ingest rather than being replaced silently. `KB_MACHINE_KEY` names a different file.
Why: a vector index is the one store artifact that cannot be regenerated from the files without the model, so it is the one an attacker who ships a `.kb/` would want kept. A signature only this machine can make is what tells kb's own vectors from anyone else's.

### `settings`

What: `kbkit.toml` at the root holds eight guards, each on unless set to false, plus the endpoints and the model launch paths. `kb ingest` and `kb serve` print the guard set, every ingest writes its hash into the log, and in a record the file is in the manifest, so a change is drift until accepted. A file is acted on only when it carries a signature this machine made, under the same machine key that signs vectors; a `kbkit.toml` that arrived with a folder, or was edited by hand, is ignored in favour of the defaults until a person approves it with `kb settings --approve` at a terminal. Three protections are not switches: the secrets scan on record commits, the registrar never writing `§0` or `ATTENTION.md`, and vectors used only when signed here. Turning a guard off frees no measurable memory except `privilege_audit`, which stops the audit model from ever starting.
Why: every protection can be turned off one at a time, but never silently, and never by a file that came from somewhere else. A downloaded folder that could name a program for kb to start would be a back door.

### `setup` and `settingspage`

What: `kb setup` asks at a terminal, one question per setting, with `?` for the longer explanation and `k` to keep every default, then lays down a record or prepares a folder. The first command that needs settings asks the same questions when a person is at the terminal, and otherwise refuses and names `kb settings --for-user`. The settings page is served on the loopback address only while the command runs, reached through a one-time token in its URL, and accepts a save only from its own origin. A save that turns a guard off, adds a launch path, or points at a remote server is written but not in effect until a person approves it at a terminal; a save that keeps protection is in effect at once.
Why: first run is a person's choice. An agent can put the choice in front of its person, and can make settings safer, but cannot make them less safe on its own. What the code cannot tell apart is a person and an agent both typing into the same terminal; that remains the operator's to control.

### `privilege`

What: a pattern scan over every document for legal-privilege markings, sealed filings, health-record terms, personnel matters, national ID numbers, and payment card numbers with a real issuer prefix and a valid check digit. A match puts the document on the review list, grouped by identical match, and with the `quarantine_suspects` guard on it is held out of the index until a person rules. `mark` treats every document carrying that match as privileged, now and later. `clear` releases the documents listed; `--all-future` also releases every later document with the same match. Rulings are stored per machine, outside the folder, under hashes keyed with the machine key, so an ID number cannot be recovered from them and a folder cannot arrive with matches already cleared. `sample` draws a seeded set of indexed passages for a person to check, and `verdict` records which should have been privileged, once per sample.
Why: a path rule is a declaration; the scan, the audit model, and the sampled check are three independent ways of finding where the declarations are wrong. A person decides each case, and the tool makes one decision cover every identical case when that is what the person wants.

### `audit`

What: a small classifier model, separate from the embedder, asked one fixed question about each document at temperature zero, reading its first 12,000 characters with key-shaped lines withheld. It can only add a document to the review list. An answer it cannot give counts as privileged. A document already marked is never sent. The model is either a server at a local URL, checked before ingest starts, or a program and model file kb starts for the run and stops afterwards. Every answer goes into the log with the model's file name and SHA-256.
Why: the text the model reads is the attacker's text, so the model is allowed to raise an alarm and never to lower one.

### `models`

What: starts a model server from absolute paths for the length of a job, waits for it to answer, and stops it, confirming the process is gone and the port is quiet. A launched embedding model is started again by `search` and `serve` when they need it. The list of servers kb started lives per machine, outside any folder, and a process is matched by its exact name. `kb models list` and `kb models stop` show and end any left running; `doctor` warns about them.
Why: a model resident in memory that nobody remembers starting is memory the machine does not get back.

### `packaging`

What: the release scripts and runbook in `packaging/`, described in `packaging/RELEASE.md`. The source manifest covers them. The release builds map the build machine's paths out of the binaries, so no user name or home directory is embedded in them. The macOS artifact is a dmg whose window holds one signed, notarized installer package that puts `kb` in `/opt/kbkit/bin`, this README beside it under `share/doc`, and a `/etc/paths.d/kbkit` entry so new terminals find it; it touches no directory a user might own; the window's background is drawn by `packaging/dmg/make_background.swift` and committed as a picture.
Why: the source manifest is the identity; the artifacts are derived, and the page lists the dmg as not built until the Mac step runs rather than omitting it. A command-line tool has no Applications folder to be dragged into, and a script inside a disk image is refused by Gatekeeper; an installer package is the one form of install that is both a single gesture and signed end to end.

## Not built yet

- Floor calibration tooling: see `floor` above.
- PDF, EPUB, and email readers, the sealed privileged store with per-user identity, and the signal extractors other than dates: see the engine section and `docs/ROADMAP.md`.
- The registrar's reading half: see `registrar` above.

## Security review and its limits

What has been done, as of the release this README ships with. The author reviewed this code with automated code-review agents: four passes for correctness, dead code, and fail-open paths; one for public exposure; one adversarial pass with an attacker model covering destruction of the user's data, hostile documents, hostile endpoints, the local server, the model as attacker, and the supply chain; a ten-lens pass whose findings were each attacked by independent refuters; and, for the settings, privilege review, audit model, and model launcher added in 0.1.6, one security review and one correctness review of the new code, whose findings were fixed and re-tested. Fixed behaviours that can be exercised in a throwaway record are selftest controls driven to fail and to pass on every run; the chunker rules are tests under `tests/`. At that release `cargo audit` reported no advisories over the dependency tree, and the crate contains no `unsafe` code. No path was found for ingested content, a `.kbignore`, a model reply, an HTTP body, or a JSON-RPC line to reach a process spawn, a shell, or a write outside the store and the record. The only programs kb starts are git, the operating system's own tools for disk, memory, and process checks, and model servers named by absolute path in settings a person approved on this machine.

What has not been done. No independent third party has audited this code. There has been no penetration test, no bug bounty, and no formal verification. The reviewers were the author and automated agents reading the same source, with the blind spots that implies.

What that means. We do our best to make this tool safe by design, and this document states what the code does and does not do, as far as the author has checked. We make no claim beyond that. The software is provided as is, without warranty, under the MIT license in `LICENSE`. The security of an installation depends on decisions this tool cannot make for you: what you ingest, which endpoints you name, who can write to the record directory, and what the model you connect does with what it reads.

Report a vulnerability by email to security@xete.net or contact@xete.net. Please do not report it publicly.

## Last recorded runs

Each line names the commit and the source-manifest hash of the checkout it ran on.

- 2026-09-22, commit 7f88869, source manifest 74f4ef73, Windows build machine: `kb selftest` PASS, 37 controls; `cargo test` 15 passed (11 golden suites with fixtures generated from the private kbforge at its commit a074525, and 4 chunker rules); `cargo clippy --all-targets` 0 warnings; `cargo audit` no advisories over 140 crates.
- 2026-09-22, commit 7f88869, WSL Ubuntu, built from a clone of that commit: `kb selftest` PASS, 37 controls.
- 2026-09-22, commit 7f88869, source manifest 74f4ef73, Apple silicon Mac (macOS 26.5.2, pinned rustc pulled by rustup): `kb selftest` PASS, 37 controls.
- 2026-09-22, commit a68ab78 (before the chunker fixes): the private composed check (not in this repository) over the three protocol templates, lexical and literal arms only: MATCH on 5 search orders, coverage tiers, sources.

## License

MIT.

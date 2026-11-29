# Benchmarks

Numbers for the README's benchmark block, with the commands that produce them. Each figure below was printed by the command next to it.

## What was measured

| | |
|---|---|
| Date | 2026-11-28 |
| kbkit | 0.1.6, source at commit `efcd1c6` |
| Machine | Apple M5 Ultra, 256 GB RAM, macOS 27.2 (Darwin 27.2.0), aarch64-apple-darwin |
| Toolchain | Rust 1.97.1, from `rust-toolchain.toml` |
| Build | `cargo build --release --locked` (`lto = true`, `codegen-units = 1`, `strip = true`) |
| Machine state | Other processes were running; load average was 8.1 to 9.4 during the runs |

| Measure | Result | Command |
|---|---|---|
| Release binary size | 5,784,928 bytes | `stat -f %z target/release/kb` |
| Release binary SHA-256 | Not given. The release binary embeds build and registry paths, so a build at another path gives a different hash; the size above is the same at another path. | `shasum -a 256 target/release/kb` |
| Process start, `kb --version`, median of 20 | 3.9 ms (min 3.5, max 5.0); a second run on the same machine gave 5.6 ms | `bench.py` below |
| `kb search`, lexical and literal arms, median of 20 per query | 23.2 to 23.7 ms across five queries (min 22.2, max 31.6) | `bench.py` below |
| `kb search`, hybrid with a fake embedding endpoint, median of 20 per query | 36.0 to 37.0 ms across five queries (min 28.4, max 38.4) | `bench.py` below |

Process start is a fresh process each time with the binary already in the operating system's file cache; the page cache was not dropped. Each time is wall clock from spawn to exit, taken in a Python process, so it includes process creation and the output pipe.

## The corpus

`kbkit-self-corpus`: this repository's `src/`, `templates/`, `docs/`, `packaging/`, `tests/`, and `README.md` as of commit `efcd1c6`, exported with `git archive` so that nobody's working-tree edits change it.

- 84 files, 828,478 bytes.
- `kb ingest` read 80 documents and made 288 chunks (the report lists 12 duplicate chunks). 3 documents were held out for the privilege review list, and 1 file (`packaging/dmg/dmg-background.png`) was listed as unreadable.
- Source files are not prose; the reader labels them `not_prose` and indexes them anyway.

The dense variant uses `kb fake-model --embedding`, a deterministic test double that returns 8-dimension vectors. It measures kb's own work and one local HTTP round trip per query. It says nothing about retrieval quality or about the cost of a real embedding model. 2 of the 288 chunks contain the test double's rejection marker and were not embedded.

## Reproduce

Build, and read the size:

```
git clone https://github.com/xetenet/kbkit
cd kbkit
git checkout efcd1c6
cargo build --release --locked
stat -f %z target/release/kb
```

On Linux, use `stat -c %s` for the size. Sizes differ by target.

Make the corpus:

```
mkdir ../kbkit-self-corpus
git archive efcd1c6 src templates docs packaging tests README.md | tar -x -C ../kbkit-self-corpus
find ../kbkit-self-corpus -type f | wc -l
find ../kbkit-self-corpus -type f -exec cat {} + | wc -c
```

Index it, lexical only. The first ingest in a folder asks a person at a terminal to choose settings: type `k` and Enter to keep every default, then Enter to accept "Write these settings?". An agent cannot do this step, by design. The command exits 1 on this corpus because the PNG is listed as unreadable; the index is still written.

```
export KB_MACHINE_KEY=$PWD/../kbkit-machine.key
target/release/kb --root ../kbkit-self-corpus ingest
```

Time it. Save the script below as `bench.py`, outside the corpus and outside the repository:

```
python3 -I bench.py "$PWD/target/release/kb" "$PWD/../kbkit-self-corpus"
```

```python
import statistics
import subprocess
import sys
import time

def run_ms(argv):
    t = time.perf_counter()
    r = subprocess.run(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    ms = (time.perf_counter() - t) * 1000
    if r.returncode != 0:
        sys.exit("failed: " + " ".join(argv))
    return ms

def median_of(argv, n=20):
    samples = [run_ms(argv) for _ in range(n)]
    return statistics.median(samples), min(samples), max(samples)

kb = sys.argv[1]
root = sys.argv[2]
rows = [("kb --version", [kb, "--version"])]
for q in ["merkle ingest log", "relevance floor", "reciprocal rank fusion", "machine key signature", "stop hook four hours stale"]:
    rows.append(("kb search " + repr(q), [kb, "--root", root, "search", q]))
for name, argv in rows:
    med, lo, hi = median_of(argv)
    print(f"{name}: median {med:.1f} ms, min {lo:.1f}, max {hi:.1f}, n=20")
```

For the dense variant, index a second copy of the corpus against the test double and keep it running while you time:

```
cp -R ../kbkit-self-corpus ../kbkit-self-corpus-dense
rm -rf ../kbkit-self-corpus-dense/.kb
target/release/kb fake-model --embedding --port 8199 &
target/release/kb --root ../kbkit-self-corpus-dense ingest --embed-url http://127.0.0.1:8199
python3 -I bench.py "$PWD/target/release/kb" "$PWD/../kbkit-self-corpus-dense"
kill %1
```

Clean up: delete `../kbkit-self-corpus`, `../kbkit-self-corpus-dense`, and the machine key file named in `KB_MACHINE_KEY`.

## How the 2026-11-28 index was made

The run that took these numbers could not answer the terminal prompt, so it built the index by calling the library's `ingest::run` with `Settings::defaults()` (every guard on), which is the call `kb ingest` makes after settings are chosen. The search and start-up timings use the release `kb` binary in both cases. The ingest step was not timed through the terminal path and no ingest time is reported.

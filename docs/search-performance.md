# Filename search measurement

2026-11-03, Windows, AMD Ryzen 5 7500F (6 cores / 12 logical processors), Cargo release profile.

Run:

```powershell
cargo test -p spacetree-app --release --quiet benchmark_filename_search -- --ignored --nocapture
```

The ignored benchmark builds synthetic in-memory trees with 100,000 and 1,000,000 files, then compares the former parallel collect/full-sort algorithm with the bounded parallel search. It asserts identical results. Tree construction is outside the measured interval. Each value below is one run, not a statistical guarantee; neither disk scan time nor GUI frame latency is measured.

| Files | Query | Former search | Bounded search |
| ---: | --- | ---: | ---: |
| 100,000 | `file` (all match) | 1.45 ms | 1.45 ms |
| 100,000 | `999` | 0.37 ms | 0.51 ms |
| 100,000 | `missing` | 0.31 ms | 0.44 ms |
| 1,000,000 | `file` (all match) | 17.04 ms | 4.32 ms |
| 1,000,000 | `999` | 2.88 ms | 3.53 ms |
| 1,000,000 | `missing` | 2.15 ms | 2.82 ms |

Broad matching was about 3.9x faster on the million-file case. Sparse and absent matches were slightly slower: this is not a universal throughput improvement. The UI no longer waits for traversal and selection; only sorting the final, at-most-5,000 rows stays on the UI thread.

Candidate storage is bounded to 5,000 keys per partition (up to eight partitions), plus the final heap, instead of retaining every match. This is not a process-memory measurement. Cancellation is checked every 256 entries and before result delivery; jobs release their tree reference before notifying the UI. Query and tree generation must match before results are accepted.

Follow-up measurements: repeated warm/cold runs, Unicode-heavy names, GUI frame-time percentiles, peak process memory, HDD/SSD scan timings and live updates during search. Do not advertise the synthetic ratio as whole-application or disk-scan speedup.

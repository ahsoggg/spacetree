"""Warm-cache CLI walk comparison. Run with Python 3.10+ and two release binaries."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import shutil
import statistics
import subprocess
import tempfile
import time


def measure(binary, root, count):
    start = time.perf_counter_ns()
    result = subprocess.run(
        [binary, "scan", root, "--backend", "walk", "--top", "0"],
        check=True, stdout=subprocess.PIPE, timeout=300,
    )
    elapsed = (time.perf_counter_ns() - start) / 1e6
    output = result.stdout.decode("utf-8")
    for label, expected in [("Файлов", count), ("Ошибок доступа", 0)]:
        match = re.search(rf"^{label}:\s+(\d+)\s*$", output, re.MULTILINE)
        if not match or int(match[1]) != expected:
            raise RuntimeError(output[:1024])
    if not re.search(rf"^Размер:.*\({count * 64} Б\)\s*$", output, re.MULTILINE):
        raise RuntimeError(output[:1024])
    return elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--files", type=int, default=20000)
    parser.add_argument("--runs", type=int, default=8)
    parser.add_argument("--temp-dir", type=Path, default=Path(tempfile.gettempdir()))
    args = parser.parse_args()
    if args.files < 1 or args.runs < 2 or args.runs % 2:
        parser.error("Use a positive file count and a positive even number of runs")
    binaries = [p.resolve(strict=True) for p in (args.before, args.after)]
    with tempfile.TemporaryDirectory(dir=args.temp_dir) as tmp:
        root = Path(tmp).resolve()
        reserve = 1024**3
        if shutil.disk_usage(root).free < reserve + args.files * 8192:
            parser.error("Insufficient temporary space for fixture and 1 GiB reserve")
        for i in range(args.files):
            if i % 200 == 0:
                if shutil.disk_usage(root).free < reserve:
                    parser.error("Temporary space reserve reached")
                folder = root / f"данные-{i // 200}"
                folder.mkdir()
            (folder / f"{i}.bin").write_bytes(i.to_bytes(64, "little"))
        for binary in binaries:
            measure(binary, root, args.files)
        times = [[], []]
        for i in range(args.runs):
            for k in (i % 2, 1 - i % 2):
                times[k].append(measure(binaries[k], root, args.files))
        before, after = map(statistics.median, times)
        print(json.dumps({
            "platform": platform.platform(), "cpu_count": os.cpu_count(),
            "rayon_threads_env": os.getenv("RAYON_NUM_THREADS"),
            "files": args.files, "before_ms": times[0], "after_ms": times[1],
            "median_before_ms": before, "median_after_ms": after,
            "elapsed_reduction_percent": 100 * (1 - after / before),
            "throughput_gain_percent": 100 * (before / after - 1),
        }, indent=2))


if __name__ == "__main__":
    main()

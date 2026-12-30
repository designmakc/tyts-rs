"""Parakeet, as old Tyts runs it, on the recordings of asr-bench: samples/results/parakeet.tsv and parakeet.memory.

It downloads nothing. The model is read from a folder of our own that links to the one old Tyts has:

    mkdir -p ~/Library/Caches/tyts-rs-parakeet-home/models
    ln -s ~/Library/Local/Tyts/speech/models/parakeet-tdt-0.6b-v3 ~/Library/Caches/tyts-rs-parakeet-home/models/

    UV_PROJECT_ENVIRONMENT=$HOME/Library/Caches/tyts-rs-parakeet PYTHONDONTWRITEBYTECODE=1 \\
        uv run --project reference/engine --frozen --offline --no-dev python scripts/parakeet-baseline.py

Only ids and seconds are printed, never what was said.
"""

import os
import re
import statistics
import subprocess
import sys
import time
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SAMPLES = ROOT / "samples"
MODEL = "parakeet-tdt-0.6b-v3"
TIMES = 3

# Before the engine is imported: it reads them then.
os.environ["TYTS_SPEECH_DIR"] = str(Path.home() / "Library/Caches/tyts-rs-parakeet-home")
os.environ["HF_HUB_OFFLINE"] = "1"
sys.path.insert(0, str(ROOT / "reference" / "engine"))

import numpy as np  # noqa: E402

import asr  # noqa: E402


def recordings() -> list[tuple[str, str, Path]]:
    """id, group and file of every line. asr-bench checks the manifest itself; here a bad line is only named."""
    found = []
    for n, line in enumerate((SAMPLES / "manifest.tsv").read_text("utf-8").splitlines(), 1):
        if not line.strip():
            continue
        fields = line.split("\t")
        if len(fields) != 5:
            sys.exit(f"manifest.tsv, line {n}: {len(fields)} fields, not 5")
        found.append((fields[0], fields[1], SAMPLES / fields[3]))
    return found


def sound(file: Path) -> np.ndarray:
    try:
        with wave.open(str(file), "rb") as wav:
            if (wav.getnchannels(), wav.getframerate(), wav.getsampwidth()) != (1, asr.RATE, 2):
                sys.exit(f"{file}: not 16 kHz mono 16-bit")
            data = wav.readframes(wav.getnframes())
            if not data or len(data) != 2 * wav.getnframes():
                sys.exit(f"{file}: empty or cut short")
    except (OSError, EOFError, wave.Error) as e:
        sys.exit(f"{file}: {e}")
    return np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768


def hear(model, group: str, samples: np.ndarray) -> str:
    """Parakeet is not told the language: it finds it out itself."""
    if group == "call":
        segments, _ = model.transcribe(samples)
        return " ".join(s["text"] for s in segments)
    return model.dictate(samples)[0]


def peak_mb() -> float:
    """The most memory this process has held, measured as asr-bench does it."""
    out = subprocess.run(["/usr/bin/footprint", "-f", "bytes", str(os.getpid())], capture_output=True, text=True).stdout
    peak = re.search(r"phys_footprint_peak: (\d+) B", out)
    if not peak:
        sys.exit("/usr/bin/footprint did not tell the peak")
    return int(peak[1]) / 1024 / 1024


def main() -> None:
    if not asr.downloaded(MODEL):
        sys.exit(f"No model in {asr._cache_dir(MODEL)}. The start of this file tells how to link it; nothing is downloaded.")
    chosen = recordings()
    if not chosen:
        sys.exit("manifest.tsv has no recordings")
    for _, _, file in chosen:
        sound(file)  # a bad file is found before the long work

    model = asr.recognizer(MODEL)
    model.load(MODEL)
    model.warm()
    hear(model, chosen[0][1], sound(chosen[0][2]))  # the first one is slower

    lines = []
    for id_, group, file in chosen:
        samples = sound(file)
        times = []
        for _ in range(TIMES):
            start = time.perf_counter()
            heard = hear(model, group, samples)
            times.append(time.perf_counter() - start)
        seconds = statistics.median(times)
        print(f"{id_}: {seconds:.2f} s", file=sys.stderr)
        lines.append(f"{id_}\t{seconds:.4f}\t\t{' '.join(heard.split())}\n")

    memory = peak_mb()
    results = SAMPLES / "results"
    results.mkdir(exist_ok=True)
    (results / "parakeet.tsv").write_text("".join(lines), "utf-8")
    (results / "parakeet.memory").write_text(f"{memory:.1f}\n", "utf-8")


if __name__ == "__main__":
    main()

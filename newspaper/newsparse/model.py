"""The optional small models, asked through the Rust sidecar only where layout cannot decide."""
import json
import os
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
# fitted weights for [lm - max lm, nsp - max nsp, starts lowercase, completes a hyphenated word]
PAIR = (1.55, 0.61, 0.25, 2.55)
LM = (1.77, 0.17, 2.85)  # without nsp
MARGIN = 1.0  # join only when the best candidate is this far ahead


def binary():
    found = os.environ.get("NEWS_SCORER") or ROOT / "sidecar/target/release/news-scorer"
    return str(found) if os.path.isfile(found) else shutil.which("news-scorer")


def models():
    return pathlib.Path(os.environ.get("NEWS_SCORER_MODELS", pathlib.Path.home() / ".cache/news-scorer"))


def combine(reply, query, candidates):
    """One score per candidate."""
    lm, nsp = reply["lm"], reply.get("nsp")
    hyphen = query.rstrip().endswith("-")
    out = []
    for i, c in enumerate(candidates):
        lower = c[:1].islower()
        tail = [float(lower), float(hyphen and lower)]
        features = [lm[i] - max(lm)] + ([nsp[i] - max(nsp)] if nsp else []) + tail
        out.append(sum(w * f for w, f in zip(PAIR if nsp else LM, features)))
    return out


class Scorer:
    """One sidecar process for the whole run, started at the first question."""

    def __init__(self, tier):
        self.tier, self.calls, self.proc = tier, 0, None
        if tier != "none":
            need = [models() / "lm"] + ([models() / "nsp"] if tier == "pair" else [])
            if not binary() or not all(d.is_dir() for d in need):
                print(f"news-scorer or its models not found: --model {tier} falls back to none", file=sys.stderr)
                self.tier = "none"

    def ask(self, query, candidates):
        """Scores for the candidates as continuations of query, or None without a model."""
        if self.tier == "none" or not candidates:
            return None
        try:
            if self.proc is None:
                args = [binary(), str(models())] + (["--lm-only"] if self.tier == "lm" else [])
                self.proc = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                             stderr=subprocess.DEVNULL, text=True, encoding="utf-8")
            self.proc.stdin.write(json.dumps({"query": query, "candidates": candidates}) + "\n")
            self.proc.stdin.flush()
            reply = json.loads(self.proc.stdout.readline())
            if "error" in reply:
                return None
        except (OSError, ValueError):
            print("news-scorer failed: continuing without a model", file=sys.stderr)
            self.close()
            self.tier = "none"
            return None
        self.calls += 1
        return combine(reply, query, candidates)

    def close(self):
        if self.proc:
            self.proc.stdin.close()
            try:
                self.proc.wait(timeout=30)
            except subprocess.TimeoutExpired:
                self.proc.kill()
            self.proc = None

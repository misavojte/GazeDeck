"""Reference outputs of I2MC_Python for `core/src/validation/i2mc_reference_tests.rs`.

Runs the reference (Hessels, Niehorster, Kemner & Hooge 2017; `pip install I2MC==2.2.8`)
stage by stage on synthetic traces and writes each stage's output for the Rust port to match:

- `find_interp_wins` + `windowed_interpolate` -> positions and missing mask
- `two_cluster_weighting`                      -> per-sample weights
- `get_fixations`                              -> fixations
- `kmeans2` on two separated blobs             -> labels
- all of the above on random gap patterns, some runs left unbridged
- `steffen_interp` on random tables           -> values, with the search
  starting at the first interval (see `steffen_fixed`)

Configured as glassesTools' `from_plane_gaze`: no Chebyshev filter, per-frequency downsample
schedule, poster-mm thresholds (GazeDeck holds angles; at 600 mm they convert back).

The reference 2-means is k-means++ with random init; on a noise-only window the split is
arbitrary, so weights vary per run. For weighting and fixation stages it is replaced by a port
of the Rust deterministic init (`kmeans2_labels`) so they compare exactly. The 2-means itself
is compared separately on windows with a unique partition.

    python3 -m venv /tmp/i2mc && /tmp/i2mc/bin/pip install I2MC==2.2.8
    /tmp/i2mc/bin/python tools/i2mc_reference.py > core/tests/fixtures/i2mc_reference.json
"""

import inspect
import json
import sys

import numpy as np
import I2MC
import I2MC.I2MC  # noqa: F401  (loads the module; the package name is shadowed by the function)
ref = sys.modules["I2MC.I2MC"]

SEED = 20261008
EDGE = 2
PAR = {
    "windowtime": 0.2,
    "steptime": 0.02,
    "windowtimeInterp": 0.25,
    "maxdisp": 50.0,
    "cutoffstd": 2.0,
    "onoffsetThresh": 3.0,
    "maxMergeDist": 20.0,
    "maxMergeTime": 81.0,
    "minFixDur": 50.0,
}
SCHEDULE = {200: [2, 5, 10], 120: [2, 3, 5], 60: [2, 5], 50: [2, 5], 90: [2, 3], 30: [2, 3]}


def kmeans2_deterministic(data):
    """Port of `i2mc.rs::kmeans2_labels`, returned in the reference's shape."""
    pts = np.asarray(data, dtype=float)
    n = len(pts)
    m = pts.mean(axis=0)
    d = pts - m
    sxx, sxy, syy = (d[:, 0] ** 2).sum(), (d[:, 0] * d[:, 1]).sum(), (d[:, 1] ** 2).sum()
    tr, det = sxx + syy, sxx * syy - sxy * sxy
    lam = 0.5 * tr + np.sqrt(max(0.25 * tr * tr - det, 0.0))
    if abs(sxy) > 1e-12:
        ax, ay = lam - syy, sxy
    elif sxx >= syy:
        ax, ay = 1.0, 0.0
    else:
        ax, ay = 0.0, 1.0
    proj = d[:, 0] * ax + d[:, 1] * ay
    # First index of min / max, as the Rust strict `<` / `>` scan.
    c = [pts[int(np.argmin(proj))].copy(), pts[int(np.argmax(proj))].copy()]
    if np.array_equal(c[0], c[1]):
        return np.zeros(n, dtype=int), np.array(c)
    labels = np.zeros(n, dtype=int)
    for _ in range(50):
        changed = False
        d0 = (pts[:, 0] - c[0][0]) ** 2 + (pts[:, 1] - c[0][1]) ** 2
        d1 = (pts[:, 0] - c[1][0]) ** 2 + (pts[:, 1] - c[1][1]) ** 2
        new = (d1 < d0).astype(int)
        if np.any(new != labels):
            changed = True
        labels = new
        m1 = int(labels.sum())
        if m1 == 0 or m1 == n:
            empty = 1 if m1 == 0 else 0
            cc = c[1 - empty]
            dd = (pts[:, 0] - cc[0]) ** 2 + (pts[:, 1] - cc[1]) ** 2
            labels[int(np.argmax(dd))] = empty
            changed = True
        for ci in (0, 1):
            sel = pts[labels == ci]
            if len(sel):
                c[ci] = np.array([sel[:, 0].sum() / len(sel), sel[:, 1].sum() / len(sel)])
        if not changed:
            break
    return labels, np.array(c)


def trace(freq, rng, script):
    """Synthetic surface-mm gaze. `script`: ('fix', ms, x, y) | ('sac', ms, x, y) | ('loss', samples)."""
    xs, ys, lost = [], [], []
    x, y = script[0][2], script[0][3]
    for ev in script:
        if ev[0] == "loss":
            for _ in range(ev[1]):
                xs.append(np.nan)
                ys.append(np.nan)
                lost.append(True)
            continue
        kind, ms, tx, ty = ev
        n = max(1, int(round(ms * freq / 1000.0)))
        for k in range(n):
            if kind == "fix":
                x, y = tx, ty
                px, py = tx + rng.normal(0, 0.6), ty + rng.normal(0, 0.6)
            else:
                f = (k + 1) / n
                px, py = x + (tx - x) * f, y + (ty - y) * f
            xs.append(float(px))
            ys.append(float(py))
            lost.append(False)
        if kind == "sac":
            x, y = tx, ty
    t0 = 1_772_000_000.0
    ts = [t0 + i / freq for i in range(len(xs))]
    return ts, xs, ys, lost


def five_cross(gap=None):
    s = [("fix", 400, 0, 0), ("sac", 40, 200, 0), ("fix", 350, 200, 0), ("sac", 40, 200, 150),
         ("fix", 300, 200, 150), ("sac", 40, 0, 150), ("fix", 380, 0, 150), ("sac", 40, 100, 75),
         ("fix", 420, 100, 75)]
    if gap is not None:
        s.insert(gap[0], ("loss", gap[1]))
    return s


CASES = [
    ("five_cross_200hz", 200, five_cross()),
    ("five_cross_120hz", 120, five_cross()),
    ("five_cross_90hz", 90, five_cross()),
    ("five_cross_60hz", 60, five_cross()),
    ("five_cross_50hz", 50, five_cross()),
    ("five_cross_30hz", 30, five_cross()),
    # A blink inside a fixation (bridged) and one across a saccade (not).
    ("blinks_200hz", 200, [("fix", 300, 0, 0), ("loss", 20), ("fix", 300, 0, 0), ("sac", 40, 150, 0),
                           ("loss", 15), ("fix", 400, 150, 0), ("sac", 40, 150, 120), ("fix", 400, 150, 120)]),
    # Loss runs of 12 and 13 at 50 Hz straddle the interpolation limit 0.25 s * 50 Hz = 12.5
    # (Python rounds half to even, Rust away from zero).
    ("loss_12_50hz", 50, [("fix", 500, 0, 0), ("loss", 12), ("fix", 500, 0, 0), ("sac", 60, 120, 0), ("fix", 600, 120, 0)]),
    ("loss_13_50hz", 50, [("fix", 500, 0, 0), ("loss", 13), ("fix", 500, 0, 0), ("sac", 60, 120, 0), ("fix", 600, 120, 0)]),
    ("loss_22_90hz", 90, [("fix", 500, 0, 0), ("loss", 22), ("fix", 500, 0, 0), ("sac", 40, 120, 0), ("fix", 600, 120, 0)]),
    ("loss_23_90hz", 90, [("fix", 500, 0, 0), ("loss", 23), ("fix", 500, 0, 0), ("sac", 40, 120, 0), ("fix", 600, 120, 0)]),
    # Loss starting exactly EDGE samples into the data.
    ("loss_at_edge_200hz", 200, [("fix", 10, 0, 0), ("loss", 6), ("fix", 500, 0, 0), ("sac", 40, 120, 0), ("fix", 500, 120, 0)]),
    # Two fixations close in time and space: merged.
    ("merge_200hz", 200, [("fix", 400, 0, 0), ("sac", 15, 8, 0), ("fix", 400, 8, 0), ("sac", 40, 150, 0), ("fix", 400, 150, 0)]),
]

# Exactly one window (200 ms, 40 samples at 200 Hz) of data before the first unbridged run,
# which the reference leaves unweighted, and one more. Data after the last run is one sample
# over a window: with exactly a window, the reference's end retreat steps into the run and
# 2-means a window holding a NaN, which neither implementation defines.
# Appended after the random cases so their draws stay unchanged.
BOUNDS = [
    (f"window_bounds_{n}_200hz", 200, [("fix", n * 5, 0, 0), ("loss", 60), ("fix", 500, 0, 0), ("sac", 40, 120, 0),
                                       ("fix", 500, 120, 0), ("loss", 60), ("fix", 205, 120, 0)])
    for n in (40, 41)
]

def nulls(a):
    return [None if not np.isfinite(v) else float(v) for v in a]


def run_case(name, freq, script, rng):
    return analyse(name, freq, *trace(freq, rng, script))


def analyse(name, freq, ts, xs, ys, lost):
    x = np.array(xs, dtype=float)
    y = np.array(ys, dtype=float)
    missing = np.array(lost, dtype=bool)
    ms_start, ms_end = ref.find_interp_wins(x, y, missing, PAR["windowtimeInterp"], EDGE, freq, PAR["maxdisp"])
    xi, yi, missing_i = ref.windowed_interpolate(x.copy(), y.copy(), missing, ms_start, ms_end, EDGE)
    window_n = int(PAR["windowtime"] / (1.0 / freq))
    downsamples = [f for f in SCHEDULE[freq] if window_n // f >= 2]
    weights, stopped = ref.two_cluster_weighting(
        xi.copy(), yi.copy(), missing_i, downsamples, False, 8.0, PAR["windowtime"], PAR["steptime"],
        freq, 100.0, False, "")
    assert not stopped, name
    t_ms = np.array(ts) * 1000.0
    fix = ref.get_fixations(weights, t_ms, xi, yi, missing, PAR)
    return {
        "name": name,
        "freq": freq,
        "ts": ts,
        "x": nulls(xs),
        "y": nulls(ys),
        "lost": lost,
        "window_n": window_n,
        "step_n": max(1, int(PAR["steptime"] / (1.0 / freq))),
        "interp_gap_n": round(PAR["windowtimeInterp"] / (1.0 / freq)),
        "downsamples": downsamples,
        "interp_x": nulls(xi),
        "interp_y": nulls(yi),
        "interp_missing": [bool(v) for v in missing_i],
        "weights": nulls(weights),
        "cutoff": nulls([fix["cutoff"]])[0],
        "fix_start": [int(v) for v in fix["start"]],
        "fix_end": [int(v) for v in fix["end"]],
        "fix_dur_ms": [float(v) for v in fix["dur"]],
        "fix_x": [float(v) for v in fix["xpos"]],
        "fix_y": [float(v) for v in fix["ypos"]],
    }


def kmeans_cases(rng):
    out = []
    for k in range(12):
        n = int(rng.integers(8, 41))
        split = int(rng.integers(2, n - 1))
        sep = rng.uniform(30, 200)
        ang = rng.uniform(0, 2 * np.pi)
        pts = rng.normal(0, 0.6, size=(n, 2))
        pts[split:] += sep * np.array([np.cos(ang), np.sin(ang)])
        labels, _ = ref.kmeans2(pts)
        labels = np.asarray(labels)
        if labels[0] != 0:
            labels = 1 - labels
        out.append({"pts": pts.tolist(), "labels": [int(v) for v in labels]})
    return out


def steffen_fixed():
    """The reference `steffen_interp` with bisection from `klo = 0, khi = n - 1`.
    As shipped it starts at `klo = 1, khi = n` (MATLAB 1-based): a first-interval query
    extrapolates from the second cubic, and one past `x[n-1]` indexes out of range."""
    src = inspect.getsource(ref.steffen_interp)
    assert src.count("klo = 1\n        khi = n\n") == 1
    src = src.replace("klo = 1\n        khi = n\n", "klo = 0\n        khi = n - 1\n")
    ns = dict(ref.__dict__)
    exec(src, ns)
    return ns["steffen_interp"]


def steffen_cases(rng):
    """Random tables (monotone runs and turns), queried anywhere in range, table points included."""
    f = steffen_fixed()
    out = []
    for _ in range(40):
        n = int(rng.integers(3, 13))
        x = np.cumsum(rng.uniform(0.2, 3.0, n)).round(3)
        kind = rng.integers(0, 3)
        if kind == 0:
            y = rng.normal(0, 10, n)
        elif kind == 1:
            y = np.cumsum(rng.exponential(5, n) ** rng.uniform(0.3, 2.5))
        else:
            y = np.cumsum(rng.normal(0, 1, n) * rng.choice([0.1, 10.0], n))
        y = y.round(3)
        q = np.concatenate([rng.uniform(x[0], x[-1], 12), x[[0, n // 2, n - 1]]])
        out.append({"x": x.tolist(), "y": y.tolist(), "q": q.tolist(), "yi": f(x, y, q).tolist()})
    return out


def random_gap_cases(rng):
    """Every stage on fixations and saccades with random loss runs: close runs (merged), runs
    across saccades (displacement gate), long runs (skipped by weighting), runs at the ends.
    No run starts exactly EDGE samples in (the one documented deviation)."""
    out = []
    for k in range(16):
        freq = [200, 50][k % 2]
        script = [("fix", 300, 0, 0)]
        for _ in range(4):
            tx, ty = rng.uniform(-150, 150, 2)
            script += [("sac", 40, tx, ty), ("fix", float(rng.uniform(150, 500)), tx, ty)]
        ts, xs, ys, lost = trace(freq, rng, script)
        xs = list(np.round(xs, 3))
        ys = list(np.round(ys, 3))
        n = len(xs)
        i = int(rng.integers(0, 2)) if rng.random() < 0.3 else EDGE + 1
        while i < n:
            if i != EDGE:
                length = int(rng.choice([1, 2, 3, 5, 8, 12, 13, 20, 40]))
                for j in range(i, min(n, i + length)):
                    xs[j], ys[j], lost[j] = np.nan, np.nan, True
                i += length
            i += int(rng.choice([1, 2, 3, 4, 10, 30, 80]))
        out.append(analyse(f"random_gaps_{k}_{freq}hz", freq, ts, xs, ys, lost))
    return out


def main():
    rng = np.random.default_rng(SEED)
    np.random.seed(SEED)
    km = kmeans_cases(rng)
    ref.kmeans2 = kmeans2_deterministic
    cases = [run_case(name, freq, script, rng) for name, freq, script in CASES]
    cases += random_gap_cases(rng)
    steffen = steffen_cases(rng)
    cases += [run_case(name, freq, script, rng) for name, freq, script in BOUNDS]
    json.dump({"i2mc_version": I2MC.__version__, "numpy_version": np.__version__, "seed": SEED,
               "par": PAR, "edge_samples": EDGE, "cases": cases, "kmeans": km,
               "steffen": steffen}, sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()

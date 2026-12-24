"""Small statistics helpers (numpy only)."""

import math
from collections import defaultdict

import numpy as np


def ols(rows, y, cols, cluster=None, fixed_effects=None):
    """
    Least squares of y(row) on cols {name: f(row)} plus an intercept and optional
    fixed-effect dummies (one per level of fixed_effects(row), first level dropped).
    Returns {name: (coef, se_naive, se_clustered)}, residual SD, n rows, n clusters.
    Clustered SEs (CR1) treat rows sharing cluster(row) as one unit of evidence.
    """
    names = list(cols)
    X = [[1.0] + [float(cols[c](r)) for c in names] for r in rows]
    if fixed_effects:
        levels = sorted({fixed_effects(r) for r in rows})[1:]
        X = [x + [1.0 if fixed_effects(r) == lv else 0.0 for lv in levels] for x, r in zip(X, rows)]
    X = np.array(X)
    Y = np.array([float(y(r)) for r in rows])
    n, p = X.shape
    if n <= p:
        raise ValueError(f"not enough data: {n} rows for {p} parameters")
    xtx_inv = np.linalg.pinv(X.T @ X)
    b = xtx_inv @ X.T @ Y
    u = Y - X @ b
    sigma2 = float(u @ u) / (n - p)
    se_naive = np.sqrt(np.diag(xtx_inv) * sigma2)
    se_cl, groups = se_naive, n
    if cluster:
        idx = defaultdict(list)
        for i, r in enumerate(rows):
            idx[cluster(r)].append(i)
        groups = len(idx)
        if groups > 1:
            meat = np.zeros((p, p))
            for members in idx.values():
                s = X[members].T @ u[members]
                meat += np.outer(s, s)
            v = xtx_inv @ meat @ xtx_inv * groups / (groups - 1) * (n - 1) / (n - p)
            se_cl = np.sqrt(np.maximum(np.diag(v), 0))
    out = {name: (float(b[i]), float(se_naive[i]), float(se_cl[i])) for i, name in enumerate(["const"] + names)}
    return out, math.sqrt(sigma2), n, groups


def line(x, y):
    """Slope and its standard error for y = a + b x."""
    x, y = np.asarray(x, float), np.asarray(y, float)
    if len(x) < 3:
        return None, None
    A = np.vstack([np.ones_like(x), x]).T
    coef, *_ = np.linalg.lstsq(A, y, rcond=None)
    r = y - A @ coef
    s = math.sqrt(float(r @ r) / (len(x) - 2) * float(np.linalg.inv(A.T @ A)[1, 1]))
    return float(coef[1]), s

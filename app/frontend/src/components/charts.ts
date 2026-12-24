// Small helpers for hand-drawn SVG charts.

export function scale(d0: number, d1: number, r0: number, r1: number) {
  const k = (r1 - r0) / (d1 - d0 || 1)
  return (v: number) => r0 + (v - d0) * k
}

/** Round tick values ("nice numbers") covering [lo, hi]. */
export function niceTicks(lo: number, hi: number, count = 5): number[] {
  if (!isFinite(lo) || !isFinite(hi) || hi <= lo) return [lo]
  const raw = (hi - lo) / count
  const mag = Math.pow(10, Math.floor(Math.log10(raw)))
  const step = [1, 2, 2.5, 5, 10].map((m) => m * mag).find((s) => s >= raw) || 10 * mag
  const out: number[] = []
  for (let v = Math.ceil(lo / step) * step; v <= hi + 1e-9; v += step) out.push(Math.round(v * 1000) / 1000)
  return out
}

/** Split a series into runs where the value is present (so lines break across gaps). */
export function runs<T>(items: T[], has: (x: T) => boolean): T[][] {
  const out: T[][] = []
  let cur: T[] = []
  for (const x of items) {
    if (has(x)) cur.push(x)
    else if (cur.length) { out.push(cur); cur = [] }
  }
  if (cur.length) out.push(cur)
  return out
}

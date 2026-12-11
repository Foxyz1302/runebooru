#!/usr/bin/env python3
"""Summarize a phone-geometry profile run (app LEAFBOORU_PROFILE_JSONL + Rune RUNE_FRAME_LOG).

Usage: analyze.py <name> <app.jsonl> <rune.jsonl> <kind>
kind: wheel | drag | settings | sheet
Slices (60 fps virtual timeline, seq == k):
  wheel:    wheel frames = rune rows with events>0; window = [first_ev, last_ev+2];
            stationary = [20, first_ev) + [last_ev+5, end)
  drag:     active = [48,120) (t 0.8 + 1.2s dur); stationary = [20,48)
  settings: wheel window like wheel (dy -60 x20 from t0.8); stationary pre + tail
  sheet:    wheel window [97,113); stationary = sheet-rest [70,96) + tail
Frame 0..9 (first-frame pipeline/text compiles) excluded everywhere.
"""
import json, sys, statistics

STAGES = ["view","commit","layout","text","paint","apply","upload","encode","submit","present"]

def pct(vals, p):
    if not vals: return float("nan")
    v = sorted(vals)
    return v[min(len(v)-1, round((len(v)-1)*p))]

def summ(label, rows):
    if not rows:
        print(f"  {label}: (none)"); return
    def col(get):
        return [get(r) for r in rows if get(r) is not None]
    print(f"  {label} (n={len(rows)}):")
    print(f"    redraw(wall-span) p50 {pct(col(lambda r:r['stages_ms']['redraw']),.5):.3f} p95 {pct(col(lambda r:r['stages_ms']['redraw']),.95):.3f} mean {statistics.mean(col(lambda r:r['stages_ms']['redraw'])):.3f}")
    print(f"    update_ms(enc)    p50 {pct(col(lambda r:r['update_ms']),.5):.3f} p95 {pct(col(lambda r:r['update_ms']),.95):.3f}")
    print(f"    encode_ms(enc)    p50 {pct(col(lambda r:r['encode_ms']),.5):.3f} p95 {pct(col(lambda r:r['encode_ms']),.95):.3f}")
    for s in STAGES:
        vals = col(lambda r, s=s: r["stages_ms"][s])
        print(f"    {s:<18} p50 {pct(vals,.5):7.3f} p95 {pct(vals,.95):7.3f} mean {statistics.mean(vals):7.3f}")
    ph = col(lambda r: (r["cache_counts"] or {}).get("paint_hits"))
    pm = col(lambda r: (r["cache_counts"] or {}).get("paint_misses"))
    mh = col(lambda r: (r["cache_counts"] or {}).get("memo_hits"))
    mm = col(lambda r: (r["cache_counts"] or {}).get("memo_misses"))
    if ph:
        print(f"    paint hits/misses med {pct(ph,.5):.0f}/{pct(pm,.5):.0f} mean {statistics.mean(ph):.0f}/{statistics.mean(pm):.0f} nodes~{statistics.mean(ph)+statistics.mean(pm):.0f} memo med {pct(mh,.5):.0f}/{pct(mm,.5):.0f}")

def wheel_cluster(app, ev):
    seqs = sorted(r["seq"] for r in app if ev.get(r["seq"],0) > 0 and r["seq"] >= 10)
    if not seqs: return []
    out=[seqs[0]]
    for s in seqs[1:]:
        if s - out[-1] > 10: break
        out.append(s)
    return out

def main():
    name, app_path, rune_path, kind = sys.argv[1:5]
    app = [json.loads(l) for l in open(app_path)]
    rune = [r for r in (json.loads(l) for l in open(rune_path)) if "k" in r]
    ev = {r["k"]: r.get("events",0) for r in rune}
    # rune log has one extra leading row sometimes; align by k if present else index
    def events_at(seq):
        return ev.get(seq, 0)
    print(f"== {name} kind={kind} frames={len(app)}")
    if kind in ("wheel","settings"):
        evseq = wheel_cluster(app, ev)
        if evseq:
            lo, hi = min(evseq), max(evseq)
            summ("wheel-event frames", [r for r in app if r["seq"] in set(evseq)])
            summ("fling window", [r for r in app if lo <= r["seq"] <= hi+2])
            summ("stationary (pre+tail)", [r for r in app if (20 <= r["seq"] < lo) or (r["seq"] > hi+4)])
            print(f"    wheel-event seqs {lo}..{hi} count {len(evseq)}")
    elif kind == "drag":
        summ("drag-active [48,120)", [r for r in app if 48 <= r["seq"] < 120])
        summ("momentum+tail [120,end)", [r for r in app if r["seq"] >= 120])
        summ("stationary pre [20,48)", [r for r in app if 20 <= r["seq"] < 48])
    elif kind == "sheet":
        summ("sheet-rest [70,96)", [r for r in app if 70 <= r["seq"] < 96])
        summ("sheet-wheel [97,113)", [r for r in app if 97 <= r["seq"] < 113])
        summ("sheet-tail", [r for r in app if r["seq"] >= 120])
    # rune cpu for slices
    def rune_summ(label, seqs):
        vals=[rune_by_k[s]["cpu_ms"] for s in seqs if s in rune_by_k]
        if vals: print(f"  rune cpu_ms {label}: p50 {pct(vals,.5):.3f} p95 {pct(vals,.95):.3f} mean {statistics.mean(vals):.3f} (n={len(vals)})")
    rune_by_k = {r["k"]: r for r in rune}
    if kind in ("wheel","settings"):
        evseq = wheel_cluster(app, ev)
        if evseq:
            lo,hi=min(evseq),max(evseq)
            rune_summ("wheel-event", [s for s in range(lo,hi+1) if events_at(s)>0])
            rune_summ("fling-window", list(range(lo,hi+3)))
            rune_summ("stationary", [r["seq"] for r in app if (20<=r["seq"]<lo) or r["seq"]>hi+4])

if __name__ == "__main__":
    main()

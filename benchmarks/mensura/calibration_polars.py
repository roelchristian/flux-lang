import polars as pl

readings = [(2, 3, 2100), (1, 2, 950), (2, 1, 1975),
            (1, 3, 1075), (2, 2, 2000), (1, 1, 1025)]
invalid = [*readings[:-1], (1, 2, 1025)]
targets = pl.DataFrame({"sensor": [1, 2], "target": [1000, 2000]})
coordinates = [(s, p) for s in (1, 2) for p in (1, 2, 3)]


def report(rows):
    ordered = pl.DataFrame(
        rows, schema=["sensor", "period", "reading"], orient="row"
    ).sort("sensor", "period")
    if ordered.select("sensor", "period").rows() != coordinates:
        return "invalid grid"
    if not ordered["reading"].is_between(-1_000_000, 1_000_000).all():
        return "invalid range"
    offsets = ordered.join(targets, on="sensor").with_columns(
        delta=pl.col("reading") - pl.col("target")
    )
    totals = offsets.group_by("sensor").agg(pl.col("delta").sum()).sort("sensor")
    loss, count = offsets.select(
        pl.col("delta").pow(2).sum().alias("loss"),
        (pl.col("delta").abs() > 50).sum().alias("count"),
    ).row(0)
    return " ".join(map(str, [*totals["delta"], loss, count]))


print(report(readings))
print(report(invalid))
print(report([(2, 3, 1_000_001), *readings[1:]]))

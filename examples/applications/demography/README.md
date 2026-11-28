# Demography: population change and regional shares

Run [the script](main.flx) from the repository root:

```sh
flux run-hir examples/applications/demography/main.flx
```

Group the [ward census](../../data/population.csv) by district and year, then
join newer totals to their baselines. East has no earlier total; West has an
earlier total of zero. Neither has a defined percentage change.

Join the [regional classification](../../data/regions.csv) to the latest
totals. Of 3,262 classified residents, Coastal has 2,300 (`1150/1631`) and
Inland 962 (`481/1631`). The regional shares remain exact rationals;
district change percentages are rounded. The [manifest](../../manifest.json)
has the full output.

readings = [(2, 3, 2100), (1, 2, 950), (2, 1, 1975),
            (1, 3, 1075), (2, 2, 2000), (1, 1, 1025)]
invalid = [readings[1:end-1]; [(1, 2, 1025)]]

function report(rows)
    ordered = sort(rows; by = row -> (row[1], row[2]))
    coords = [(sensor, period) for sensor in 1:2 for period in 1:3]
    [(sensor, period) for (sensor, period, _) in ordered] == coords || return "invalid grid"
    all(row -> -1000000 <= row[3] <= 1000000, ordered) || return "invalid range"
    targets = (1000, 2000)
    offsets = [Int64(value) - targets[sensor] for (sensor, _, value) in ordered]
    totals = vec(sum(reshape(offsets, 3, 2); dims = 1))
    loss = sum(abs2, offsets)
    findings = count(value -> abs(value) > 50, offsets)
    return join((totals..., loss, findings), " ")
end

println(report(readings))
println(report(invalid))
println(report([(2, 3, 1000001); readings[2:end]]))

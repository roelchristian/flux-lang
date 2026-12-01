import Data.List (sortOn)

type Row = (Integer, Integer, Integer)

readings :: [Row]
readings = [(2,3,2100), (1,2,950), (2,1,1975),
            (1,3,1075), (2,2,2000), (1,1,1025)]

invalid :: [Row]
invalid = init readings ++ [(1,2,1025)]

report :: [Row] -> String
report rows
    | map key ordered /= coords = "invalid grid"
    | any (\(_,_,value) -> abs value > 1000000) ordered = "invalid range"
    | otherwise = unwords (map show (totals ++ [loss, findings]))
  where
    key (sensor, period, _) = (sensor, period)
    ordered = sortOn key rows
    coords = [(sensor, period) | sensor <- [1,2], period <- [1..3]]
    offset (sensor, _, value) = value - (if sensor == 1 then 1000 else 2000)
    offsets = map offset ordered
    (first, second) = splitAt 3 offsets
    totals = map sum [first, second]
    loss = sum (map (^ (2 :: Int)) offsets)
    findings = fromIntegral (length (filter ((> 50) . abs) offsets))

main :: IO ()
main = mapM_ (putStrLn . report) [readings, invalid, (2,3,1000001) : tail readings]

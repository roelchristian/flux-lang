readings =: 6 3 $ 2 3 2100  1 2 950  2 1 1975  1 3 1075  2 2 2000  1 1 1025
invalid =: (}: readings) , 1 2 1025
coords =: 6 2 $ 1 1  1 2  1 3  2 1  2 2  2 3
targets =: 1000 2000

report =: 3 : 0
  ordered =. (/: 2 {."1 y) { y
  if. -. coords -: 2 {."1 ordered do. 'invalid grid' return. end.
  readings =. 2 {"1 ordered
  if. -. *./ (_1000000 <: readings) *. readings <: 1000000 do. 'invalid range' return. end.
  sensor =. 0 {"1 ordered
  offsets =. readings - (sensor - 1) { targets
  totals =. +/"1 (2 3 $ offsets)
  totals , (+/ offsets * offsets) , +/ 50 < | offsets
)

smoutput report readings
smoutput report invalid
smoutput report (1000001 (<0 2)} readings)
exit 0

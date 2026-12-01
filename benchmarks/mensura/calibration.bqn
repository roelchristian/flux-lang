readings ← ⟨2‿3‿2100, 1‿2‿950, 2‿1‿1975, 1‿3‿1075, 2‿2‿2000, 1‿1‿1025⟩
invalid ← (¯1↓readings)∾⟨1‿2‿1025⟩
targets ← 1000‿2000
coords ← ⟨1‿1, 1‿2, 1‿3, 2‿1, 2‿2, 2‿3⟩

Summary ← {
  values ← {2⊑𝕩}¨𝕩
  ∧´1000000≥|values ?
  sensors ← {0⊑𝕩}¨𝕩
  offsets ← values-(sensors-1)⊏targets
  totals ← +´˘2‿3⥊offsets
  result ← totals∾(+´offsets×offsets)‿(+´50<|offsets)
  1↓∾´{" "∾•Fmt 𝕩}¨result
;
  "invalid range"
}
Report ← {
  ordered ← (⍋{2↑𝕩}¨𝕩)⊏𝕩
  coords≡{2↑𝕩}¨ordered ?
  Summary ordered
;
  "invalid grid"
}
•Out Report readings
•Out Report invalid
•Out Report ⟨2‿3‿1000001⟩∾1↓readings

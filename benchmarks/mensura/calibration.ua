Readings ← [2_3_2100 1_2_950 2_1_1975 1_3_1075 2_2_2000 1_1_1025]
Invalid ← ⊂↘¯1 Readings 1_2_1025
Targets ← [1000 2000]
Coords ← [1_1 1_2 1_3 2_1 2_2 2_3]
Keys ← ⍉⊏[0 1]⍉
Values ← ⊏2⍉
Reference ← ⊏⊃(-1⊏0⍉)(⋅Targets)
Offsets ← -⊃Reference Values
Totals ← ≡/+↯[2 3]
Summarize ← $"_ _ _ _" ⊃(⊏0 Totals|⊏1 Totals|/+˙×|/+>50⌵) Offsets
Bounded ← ⨬(⋅"invalid range"|Summarize) ⊸(/↧≤1000000⌵Values)
Report ← ⨬(⋅"invalid grid"|Bounded) ⊸(≍Coords Keys) ⊏⍏⊸Keys
&p Report Readings
&p Report Invalid
&p Report (⊂2_3_1000001 ↘1 Readings)

# Exact calibration analytics

Run `flux check analytics.flx` and then `flux analytics.flx` from this directory.
The check does not read the runtime CSV files or create a report. Execution
writes a new `findings.csv` and prints `([2 3], [0.50 0.75], 1.9375, 2)`.
The existing report must be moved or removed before running again.

The inputs are six deliberately shuffled readings and two calibration targets.
Sorting joined rows by sensor and period puts readings in matrix order. A
shape refinement ties the decimal tensor to two sensors and three periods,
and its row reduction yields one exact total per sensor. The same offsets
produce a sum of squares of 31/16 and the two findings beyond ±0.50 mm.
The host operations run only when `! report` is evaluated.

This is a fixed-grid example, not evidence about arbitrary dataset sizes,
external query optimisation or host process isolation.

The shape checker enforces the matrix and reduction dimensions; it does not
prove that external data contains the right business keys. Before constructing the matrix, the script checks both input
counts and the exact sorted coordinate sequence. A duplicate that replaces a
missing coordinate is rejected even when the total row count is unchanged.
Invalid typed CSV input and invalid grids fail before output. An existing
report is not overwritten. A later trace failure does not undo a completed
write.

The report retains a typed Result and explicit force. Its unqualified action
type does not promise a closed capability set: the checker conservatively
leaves the mixed pipeline’s requirement unknown. Host checks still apply when
operations execute.

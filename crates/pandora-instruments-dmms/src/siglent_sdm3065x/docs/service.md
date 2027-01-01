# Siglent SDM3065X — Service & Verification Notes

- Allow at least **90 minutes warm-up** at `23 °C ± 5 °C` before precision verification.
- Published accuracy specifications are given for `24 Hours (±1 °C)`, `90 Days (±5 °C)`,
  and `1 Year (±5 °C)` as `±(% of reading + % of range)`.
- Built-in self-test: `*TST?` returns `0` when all internal diagnostic checks pass.
- Overload readings return the SCPI sentinel `+9.90000000E+37`.

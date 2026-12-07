---
title: Pitfalls of a pass that rewrites the lift's printed text by tokens
hook: `0..n` is a use not a field; `[T; 16]` types hold a `;`; closures (`|i|`) and `if let Some(o)` bind names; `[a, b] = f()` writes too; each cost an Emerald build (2026-12-06/07)
---

What readable/collapse-assign learned (quack, 2026-12-06), writing `codegen::native::collapse`
over `value_names::tokens` (single-byte punctuation):

- **A range's end is a use**: `for i in 0..count` tokenizes as `0 . . count`; a "after `.` is a
  field" rule missed it and Emerald's build failed (`warpCount` not found). Field only after one `.`.
- **Array types hold a `;`**: `let v2: Ref<[t::HatchData; 16]> = …` — a type scan stopping at
  `;` didn't see the `let`, so a deeper rebinding of `v2` went unnoticed and Metroid's build failed.
  Track `[`/`]` with `<`/`>`, and treat any `let [mut] NAME` as a binding even if unparsed.
- **Other binders in the lift**: closures (`|s|` 543 times in Emerald, also `|i|`, `|o|`, `|a|`,
  `|t|`, `|j|`, `|g|`) and `if let Some(o) =`; a rename across them changes meaning.
- **Array destructuring writes**: `[r0, r1, r2, r3] = call_fn(g, …)?;` (calls through a pointer)
  writes r0..r3; a "tuple `(a, x) =`" rule alone missed it and Emerald's build failed 56 times
  (E0384, a moved declaration lost its `mut`). The C programs and Metroid never print it. A
  statement-starting `[` closed by `]` then `=` is a write; `a[i] = v` isn't a write of `i`.
- **`let x = v;` nothing reads** raises the lift's `unread_lets` bar (agb programs): a declaration
  only written stays as `let mut x = 0; x = v;`.
- **Fast loop before a game lift**: the C programs (`GBAA_UNCAPPED=1 gbaa-lift $GBAA_DATA/c/c-chain-agbcc.gba
  /tmp/x --name c-chain-agbcc`) and `just lift-metrics --lower-bars` (reset the toml from git first
  when rerunning, or it lowers to the previous run's values). They never hit the bugs above: only
  Metroid's lift build (6 min in one job) did; run it before Emerald's (35+ min).

---
title: A names map older than pret-names' code changes the lift's shapes
hook: a lane's $GBAA_DATA/names/pokeemerald.toml made before a pret-names change lacks its fields; quack's lacked `forms` until 2026-12-06 (682 prototypes refused); rerun `just pret-names`
---

What readable/c-params found (quack, 2026-12-06).

- `$GBAA_DATA/names/*.toml` are derived files each machine makes for itself (`just pret-names`,
  `just pret-names-more` for mzm/tmc/katam); nothing remakes them when `pret-names` learns a new field.
  quack's `pokeemerald.toml` dated from 2026-11-24, before readable/lift-proto-two-forms taught
  pret-names to write `forms = [...]` (GetMonData2/GetBoxMonData2), so quack's Emerald lifts refused
  876 more prototypes than sparkle's (`proto_shapes_refused` 888, not 12) and printed `(u32, u32)`
  results where C returns one value (reg_params 9214 after the refresh, 10617 on an older lift before it).
- Tell: the lift's report.txt says `prototype refused: … read at 0x0806a684, in 0x0806a675`
  hundreds of times (GetBoxMonData2's read of `data`); or `grep -c "forms = "` on the map is 0.
- Fix: `just pret-names` (about a minute; needs `just fetch-pret`'s ELF). It writes the shared
  `$GBAA_DATA`, so every lane on the machine gets it; an A/B already running keeps the map it read.
- Before comparing a lift's numbers with another machine's, compare the maps' dates or diff them.

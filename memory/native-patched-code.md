---
title: RAM code the game patches, in the native lift
hook: only Rogue and Imperium patch (50 slots each); eu-stack a lift that grows; GBAA_PATCH_SURVEY-style early exit to list sites (2026-12-06)
---

- `codegen::patches` (native/lift-patched-iwram-loops) runs each ROM 1800
  frames with no input and lists copy instructions that ran with other
  bytes. Over the corpus (2026-12-06): Metroid, WarioWare, both Kirbys,
  moonbeam, Emerald and Minish Cap have none; Emerald Rogue and Imperium
  have 50 each (m4a's mixer: the decoder's pair at 0x03001e78 in
  Imperium, the interpolation slots from 0x03002100), all mergeable. Only
  the decoder's forward stores were seen; the reverse pair (a reversed
  sample) would stop the game with "the code patched this instruction to
  bytes the lift has no version of".
- To list the sites fast, a temporary `std::process::exit(0)` after the
  patch run in `native::lift` with the map printed (not committed): 10 s
  to 2 min a game under 4G.
- A lift that grows past its cap: `eu-stack -p PID` names the pass. The
  patched slots' selects made `clones::Norm::text` (a DAG written as a
  tree) exponential; it now stops at 4096 values a region. Any other pass
  that writes an IR value's tree out without a memo has the same risk.
- Imperium's holes-only lift: ~3 min, 0.5 GB, patches on or off.

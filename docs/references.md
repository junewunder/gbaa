# References

Where the reading list for each topic lives. Most research docs below hold
their sources with full citations and what we took from them; add a source
to the research doc that uses it. Name recovery's and asset extraction's
papers are listed here, below the table. The projects we built on are thanked in
[credits.md](credits.md).

| Topic | Sources and findings |
|---|---|
| Structuring control flow (goto elimination, irreducible regions) | [research/structured-control-flow.md](research/structured-control-flow.md) |
| Static recompilers, binary lifters, dynamic translators | [research/static-recompilers.md](research/static-recompilers.md) |
| Validating transformations (translation validation, differential testing) | [research/codegen-validation.md](research/codegen-validation.md) |
| Registers, calling conventions, SSA and type recovery | [research/registers-and-types.md](research/registers-and-types.md) |
| Code discovery and jump tables | [research/discovery-prior-art.md](research/discovery-prior-art.md), [research/jump-tables.md](research/jump-tables.md) |
| Name recovery | [research/name-recovery.md](research/name-recovery.md) |
| Asset formats and rippers | [research/asset-extraction.md](research/asset-extraction.md) |
| An LLVM IR backend | [research/llvm-backend.md](research/llvm-backend.md) |

Cited nowhere else:

- Carette, Kiselyov, Shan, "Finally Tagless, Partially Evaluated", JFP 2009:
  the tagless-final style of the `Sem` trait (decision 3,
  [sem-design.md](sem-design.md)).
- Sail ISA specification language: github.com/rems-project/sail (no
  ARMv4T model, one reason decision 3 writes the semantics by hand).

## Name recovery

Names for functions, data and locals ([research/name-recovery.md](research/name-recovery.md) holds what we took and the tools' commits).

- pret's symbols branches (`.sym` per build, CI-committed):
  github.com/pret/pokeemerald, pokeruby, pokefirered, pmd-red (branch
  `symbols`); the pokeemerald ELF, `.map` and DWARF from a local build.
- Hex-Rays, "IDA F.L.I.R.T. technology in depth", "Generate FLIRT
  signatures from libraries" and "FLIRT 2.0" (docs.hex-rays.com, core/flirt);
  IDA Lumina overview (docs.hex-rays.com, add-ons/lumina). rizin's FLIRT
  reader: `librz/sign/flirt.c`, github.com/rizinorg/rizin
- Ghidra Function ID and BSim: `Ghidra/Features/FunctionID`,
  `Ghidra/Features/BSim` in github.com/NationalSecurityAgency/ghidra
- BinDiff: github.com/google/bindiff
- Diaphora: github.com/joxeankoret/diaphora
- Binary Ninja WARP and SigKit: github.com/Vector35/warp,
  github.com/Vector35/sigkit
- decomp-toolkit (GameCube/Wii signatures): github.com/encounter/decomp-toolkit;
  objdiff: github.com/encounter/objdiff; ds-decomp (DS, ARM/Thumb
  signatures): github.com/AetiasHax/ds-decomp; coddog:
  github.com/ethteck/coddog
- Hyungjoon Koo, Soyeon Park, Taesoo Kim, "A Look Back on a Function
  Identification Problem", ACSAC 2021.
- Jeremy Lacomis et al., "DIRE: A Neural Approach to Decompiled Identifier
  Naming", ASE 2019 (arXiv:1909.09029).
- Qibin Chen et al., "Augmenting Decompiler Output with Learned Variable
  Names and Types" (DIRTY), USENIX Security 2022 (arXiv:2108.06363).
- Kuntal Kumar Pal et al., "'Len or index or count, anything but v1':
  Predicting Variable Names in Decompilation Output with Transfer
  Learning" (VarBERT), IEEE S&P 2024; github.com/sefcom/VarBERT
- Danning Xie et al., "ReSym: Harnessing LLMs to Recover Variable and Data
  Structure Symbols from Stripped Binaries", CCS 2024;
  github.com/lt-asset/resym
- Xiangzhe Xu et al., "Unleashing the Power of Generative Model in
  Recovering Variable Names from Stripped Binary" (GenNm, earlier LmPa),
  NDSS 2025 (arXiv:2306.02546).
- Peiwei Hu, Ruigang Liang, Kai Chen, "DeGPT: Optimizing Decompiler Output
  with LLM", NDSS 2024.
- Luke Dramko, Claire Le Goues, Edward J. Schwartz, "Idioms: Neural
  Decompilation With Joint Code and Type Definition Prediction", arXiv:2502.04536,
  2025; github.com/squaresLab/idioms
- Jingxuan He et al., "Debin: Predicting Debug Information in Stripped
  Binaries", CCS 2018; github.com/eth-sri/debin
- Yaniv David, Uri Alon, Eran Yahav, "Neural Reverse Engineering of
  Stripped Binaries using Augmented Control Flow Graphs" (NERO), OOPSLA
  2020 (arXiv:1902.09122).
- Xin Jin, Kexin Pei, Jun Yeon Won, Zhiqiang Lin, "SymLM: Predicting
  Function Names in Stripped Binaries via Context-Sensitive
  Execution-Aware Code Embeddings", CCS 2022; github.com/OSUSecLab/SymLM
- James Patrick-Evans, Moritz Dannehl, Johannes Kinder, "XFL: Naming
  Functions in Binaries with Extreme Multi-label Learning", IEEE S&P 2023
  (arXiv:2107.13404).
- Linxi Jiang, Xin Jin, Zhiqiang Lin, "Beyond Classification: Inferring
  Function Names in Stripped Binaries via Domain Adapted LLMs" (SymGen),
  NDSS 2025.
- Guoqiang Chen et al., "ReCopilot: Reverse Engineering Copilot in Binary
  Analysis", arXiv:2505.16366, 2025.
- Jun Yeon Won, Xin Jin et al., "REBENCH: A Procedural, Fair-by-Construction
  Benchmark for LLMs on Stripped-Binary Types and Names",
  arXiv:2604.27319, 2026.
- Xiuwei Shang et al., "An Empirical Study on the Effectiveness of Large
  Language Models for Binary Code Understanding", arXiv:2504.21803, 2025.
- Zeyu Gao et al., "DecompileBench: A Comprehensive Benchmark for
  Evaluating Decompilers in Real-World Scenarios", arXiv:2505.11340, 2025.
- Yujeong Kwon et al., "SoK: AI-Augmented Binary Reversing".
- Zhou Xuan, Xiangzhe Xu et al., "Identifying Adversary Tactics and
  Techniques in Malware Binaries with an LLM Agent" (TTPDetect),
  arXiv:2602.06325, 2026.
- Not read, cited through others: NFRE (ISSTA 2021), AsmDepictor (AsiaCCS
  2023), HexT5 (ASE 2023); LLM4Decompile (arXiv:2403.05286) and Nova
  (ICLR 2025) score re-executability, not names.

## Asset formats and rippers

Graphics and music out of a ROM at run time
([research/asset-extraction.md](research/asset-extraction.md) holds what we
took and the tools' commits).

- GBATEK, LCD sections (tiles, palettes, BG maps, OAM) and "BIOS
  Decompression Functions": problemkaputt.de/gbatek.htm. mGBA's
  `src/gba/bios.c` (HLE decompressors), `src/gba/renderers/`,
  `src/platform/qt/` (tile, sprite, map and palette viewers) and
  `src/debugger/access-logger.c`.
- pret's pokeemerald: `graphics/`, `sound/`, `src/m4a.c`, `src/m4a_1.s`,
  `include/gba/m4a_internal.h`, and its tools `gbagfx`, `mid2agb`,
  `wav2agb`, `scaninc`, `preproc`: github.com/pret/pokeemerald
- agbplay: github.com/ipatix/agbplay; midi2agb: github.com/ipatix/midi2agb
- GBA Mus Ripper (Bregalad): github.com/berg8793/gba-mus-ripper
- saptapper: github.com/loveemu/saptapper
- VGMusicStudio: github.com/Kermalis/VGMusicStudio
- Static rippers: Nintenlord.Hacking (github.com/TimoVesalainen/Nintenlord.Hacking),
  HexManiacAdvance (github.com/haven1433/HexManiacAdvance),
  PokemonGameEditor (github.com/Gamer2020/PokemonGameEditor), Tile Molester
  (github.com/toruzz/TileMolester).
- Code/data loggers: FCEUX (`web/help/CodeDataLogger.html`,
  github.com/TASEmulators/fceux), Mesen2 (github.com/SourMesen/Mesen2),
  BizHawk (github.com/TASEmulators/BizHawk).
- Texture replacement: Dolphin (`VideoCommon/TextureInfo.cpp`,
  `HiresTextures.cpp`), PPSSPP (`GPU/Common/TextureReplacer.cpp`), Azahar
  (github.com/azahar-emu/azahar), GLideN64 (`GLideNHQ/TxHiResLoader.cpp`),
  Mesen HD packs (mesen.ca/docs/hdpacks.html).
- Jim Chow, Ben Pfaff, Tal Garfinkel, Kevin Christopher, Mendel Rosenblum,
  "Understanding Data Lifetime via Whole System Simulation" (TaintBochs),
  USENIX Security 2004.
- Heng Yin, Dawn Song et al., "Panorama: Capturing System-wide Information
  Flow for Malware Detection and Analysis", CCS 2007; Dawn Song et al.,
  "BitBlaze: A New Approach to Computer Security via Binary Analysis",
  ICISS 2008.
- Andrew Henderson et al., "Make It Work, Make It Right, Make It Fast:
  Building a Platform-Neutral Whole-System Dynamic Binary Analysis
  Platform" (DECAF), ISSTA 2014.
- Vasileios Kemerlis et al., "libdft: Practical Dynamic Data Flow
  Tracking for Commodity Systems", VEE 2012.
- James Clause, Wanchun Li, Alessandro Orso, "Dytan: A Generic Dynamic
  Taint Analysis Framework", ISSTA 2007 (not read; cited through libdft).
- PANDA's taint2: github.com/panda-re/panda; Ryan Whelan, Tim Leek, David
  Kaeli, "Architecture-Independent Dynamic Information Flow Tracking", CC
  2013 (not read).
- Adam Summerville et al., "The VGLC: The Video Game Level Corpus", PCG
  2016 (arXiv:1606.07487); Matthew Guzdial, Mark Riedl, "Game Level
  Generation from Gameplay Videos", AIIDE 2016; Joseph Osborn, Adam
  Summerville, Michael Mateas, "Automatic Mapping of NES Games with
  Mappy", FDG 2017 (arXiv:1707.03908); Joseph Osborn et al., "MappyLand:
  Fast, Accurate Mapping for Console Games", AIIDE 2021.
- Aseprite file format: `docs/ase-file-specs.md` in
  github.com/aseprite/aseprite. Crates: aseprite-io
  (github.com/spebern/aseprite-io), asefile, aseprite-loader, png, midly,
  hound.

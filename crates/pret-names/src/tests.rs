use super::*;

fn sym(name: &str, value: u32, size: u64, kind: SymKind, global: bool, section: usize) -> Sym {
    Sym {
        name: name.to_string(),
        value,
        size,
        kind,
        global,
        section: Some(section),
        exec: section == 1,
    }
}

/// Section 1 is code, 2 ROM data, 3 RAM. Files `main.o` and `ram.o`
/// (section 0 stands for none).
fn syms() -> Vec<Sym> {
    use SymKind::*;
    vec![
        sym("main.o", 0, 0, File, false, 0),
        sym("$t", 0x0800_0000, 0, NoType, false, 1),
        sym("Main", 0x0800_0001, 0x20, Func, true, 1),
        sym("Helper", 0x0800_0021, 0x10, Func, true, 1),
        sym("Copied", 0x0800_0031, 0x10, Func, true, 1),
        sym("Dead", 0x0800_0041, 0x8, Func, true, 1),
        sym("Pointed", 0x0800_0049, 0x8, Func, true, 1),
        sym("asm_loop", 0x0800_0050, 0, NoType, false, 1),
        sym("Tail", 0x0800_0061, 0x8, Func, true, 1),
        sym("$d", 0x0800_0100, 0, NoType, false, 2),
        sym("gTable", 0x0800_0100, 8, Object, true, 2),
        sym("ram.o", 0, 0, File, false, 0),
        sym("EWRAM_START", 0x0200_0000, 0, NoType, false, 3),
        sym("gHeap", 0x0200_0000, 0x100, Object, true, 3),
        sym("sCounter", 0x0200_0100, 4, Object, false, 3),
    ]
}

#[test]
fn names_entries_and_explains_misses() {
    let mut rom = vec![0u8; 0x120];
    // A pool at 0x110: gHeap, gHeap+8, an unnamed RAM word, gTable+4,
    // and a pointer to Pointed (at 0x118, outside the pool's words read).
    let pool = [0x0200_0000u32, 0x0200_0008, 0x0200_0200, 0x0800_0104];
    for (i, w) in pool.iter().enumerate() {
        rom[0x100 + i * 4..0x104 + i * 4].copy_from_slice(&w.to_le_bytes());
    }
    rom[0x118..0x11c].copy_from_slice(&0x0800_0049u32.to_le_bytes());
    let ours = Ours {
        // Main, a continuation inside Main, Helper in ARM, an asm label,
        // one past every function, and one in a table.
        entries: [
            0x0800_0001,
            0x0800_0011,
            0x0800_0020,
            0x0800_0051,
            0x0800_0091,
            0x0800_0105,
        ]
        .into(),
        discovered: BTreeSet::new(),
        code: [(0x0800_0060, true)].into(),
        data: vec![(0x0800_0100, 0x0800_0110)],
        copies: vec![
            Copy {
                src: 0x0800_0030,
                dst: 0x0300_0000,
                len: 0x10,
                entries: [0x0300_0001].into(),
            },
            // Data copied over the same place later: one TOML key, not two.
            Copy {
                src: 0x0800_0100,
                dst: 0x0300_0000,
                len: 4,
                entries: BTreeSet::new(),
            },
        ],
    };
    let mut n = match_names(&syms(), &rom, &ours);
    let by: BTreeMap<u32, &Name> = n.entries.iter().map(|e| (e.key, &e.name)).collect();
    assert_eq!(
        by[&0x0800_0001],
        &Name::Func {
            name: "Main".into(),
            size: 0x20
        }
    );
    assert_eq!(
        by[&0x0800_0011],
        &Name::Inside {
            func: "Main".into(),
            off: 0x10
        }
    );
    assert_eq!(by[&0x0800_0020], &Name::OtherMode("Helper".into()));
    assert_eq!(by[&0x0800_0051], &Name::Label("asm_loop".into()));
    assert_eq!(by[&0x0800_0091], &Name::Unknown);
    assert_eq!(
        by[&0x0800_0105],
        &Name::Data {
            datum: "gTable".into(),
            off: 5
        }
    );
    let copied = n.entries.iter().find(|e| e.key == 0x0300_0001).unwrap();
    assert_eq!(copied.rom, Some(0x0800_0031));
    assert_eq!(
        copied.name,
        Name::Func {
            name: "Copied".into(),
            size: 0x10
        }
    );
    let missed: Vec<(&str, Miss)> = n
        .missed
        .iter()
        .map(|(r, m)| (r.name.as_str(), *m))
        .collect();
    assert_eq!(
        missed,
        [
            ("Helper", Miss::Dead),
            ("Dead", Miss::Dead),
            ("Pointed", Miss::Pointer),
            ("Tail", Miss::Reached)
        ]
    );
    assert_eq!(n.data[&0x0200_0000].name, "gHeap");
    assert_eq!(n.data[&0x0200_0000].aliases, ["EWRAM_START"]);
    assert!(
        !n.data.contains_key(&0x0800_0050),
        "asm labels in code aren't data"
    );
    assert_eq!(
        n.ram,
        PoolHits {
            exact: 1,
            inside: 1,
            unnamed: 1
        }
    );
    assert_eq!(
        n.rom,
        PoolHits {
            exact: 0,
            inside: 1,
            unnamed: 0
        }
    );
    assert_eq!(n.named(), 3);
    assert_eq!(
        n.copies,
        [
            CopyNames {
                src: 0x0800_0030,
                dst: 0x0300_0000,
                len: 0x10,
                entries: 1,
                funcs: vec![(0x0300_0001, "Copied".into())],
            },
            CopyNames {
                src: 0x0800_0100,
                dst: 0x0300_0000,
                len: 4,
                entries: 0,
                funcs: vec![],
            }
        ]
    );
    // Files: a global function by the local code before it, a static
    // exactly; a global datum has none.
    let file = |k: u32| n.entries.iter().find(|e| e.key == k).unwrap().file.clone();
    assert_eq!(file(0x0800_0001).as_deref(), Some("main.o"));
    assert_eq!(file(0x0800_0051).as_deref(), Some("main.o"));
    assert_eq!(file(0x0800_0091), None);
    assert_eq!(n.data[&0x0200_0100].file.as_deref(), Some("ram.o"));
    assert_eq!(n.data[&0x0200_0000].file, None);
    let sha = "f3ae088181bf583e55daf962a92bb46f4f1d07b7";
    let toml = n.toml(&["test".into()], sha, "pret/test@0", None);
    let parsed: toml::Table = toml.parse().expect("the names file is TOML");
    assert_eq!(parsed["map"]["rom_sha1"].as_str(), Some(sha));
    assert_eq!(parsed["functions"].as_table().unwrap().len(), 3);
    assert_eq!(parsed["data"].as_table().unwrap().len(), 3);
    assert!(toml.contains(
        "0x03000001 = { name = \"Copied\", size = 16, file = \"main.o\", rom = 0x08000031 }"
    ));
    assert!(toml.contains("0x02000100 = { name = \"sCounter\", size = 4, file = \"ram.o\" }"));
    assert!(toml.contains(
        "0x03000000 = { rom = 0x08000030, len = 16, also = [{ rom = 0x08000100, len = 4 }], functions = [{ key = 0x03000001, name = \"Copied\" }] }"
    ));
    // It loads as a source map, every function named.
    let m = codegen::names::SourceMap::from_texts(sha, &[&toml]).unwrap();
    for &k in m.functions.keys() {
        assert!(
            m.ident(codegen::names::Kind::Func, k).is_some(),
            "0x{k:08x}"
        );
    }
    assert_eq!(
        m.ident(codegen::names::Kind::Func, 0x0800_0001),
        Some("Main")
    );
    assert!(toml.contains("0x08000011 = { func = \"Main\", offset = 0x10 }"));
    // An object with no DWARF: its functions take its C file as `src`.
    n.obj_srcs.insert("main.o".into(), "src/main.c".into());
    let toml = n.toml(&["test".into()], sha, "pret/test@0", None);
    assert!(toml.contains(
        "0x03000001 = { name = \"Copied\", size = 16, file = \"main.o\", rom = 0x08000031, src = \"src/main.c\" }"
    ));
    let m = codegen::names::SourceMap::from_texts(sha, &[&toml]).unwrap();
    assert_eq!(m.functions[&0x0800_0001].src.as_deref(), Some("src/main.c"));
}

/// Two units whose abbrev tables run together unterminated (agbcc's):
/// each gets its own, cut at the repeated code and terminated.
#[test]
fn abbrev_tables_are_cut_and_terminated() {
    // Table at 0: code 1 (compile_unit, no children, name/string), code 2
    // (base_type, no children, no attrs). Table at 9: code 1 again.
    let abbrev = [
        1, 0x11, 0, 0x03, 0x08, 0, 0, // 0..7
        2, 0x24, 0, 0, 0, // 7..12
        1, 0x24, 0, 0, 0, // 12..17: the next table
    ];
    let unit = |off: u32| {
        let mut u = vec![9, 0, 0, 0, 2, 0];
        u.extend(off.to_le_bytes());
        u.push(4);
        u.extend([0, 0]);
        u
    };
    let mut info = unit(0);
    info.extend(unit(12));
    let (info2, ab2) = dwarf::fix_abbrevs(&info, &abbrev);
    assert_eq!(
        ab2,
        [
            1, 0x11, 0, 0x03, 0x08, 0, 0, 2, 0x24, 0, 0, 0, 0, 1, 0x24, 0, 0, 0, 0
        ]
    );
    assert_eq!(&info2[6..10], &0u32.to_le_bytes());
    assert_eq!(&info2[13 + 6..13 + 10], &13u32.to_le_bytes());
}

/// A DWARF 5 unit (modern GCC's default) keeps its abbrev offset after the
/// unit type and address size: that is the field moved, not the bytes
/// where DWARF 2 keeps it.
#[test]
fn a_dwarf5_header_moves_its_abbrev_offset() {
    let abbrev = [7u8, 1, 0x11, 0, 0x03, 0x08, 0, 0];
    // unit_length, version 5, DW_UT_compile, address size 4, offset 1.
    let mut info = vec![10, 0, 0, 0, 5, 0, 1, 4];
    info.extend(1u32.to_le_bytes());
    info.extend([0, 0]);
    let (info2, ab2) = dwarf::fix_abbrevs(&info, &abbrev);
    assert_eq!(ab2, [1, 0x11, 0, 0x03, 0x08, 0, 0, 0]);
    assert_eq!(&info2[4..8], &[5, 0, 1, 4]);
    assert_eq!(&info2[8..12], &0u32.to_le_bytes());
}

/// A line program a byte or few short of the next one is grown to it; a
/// wider gap (a program no unit names) is left alone.
#[test]
fn short_line_programs_grow_to_the_next() {
    let mut line = vec![0u8; 100];
    line[0..4].copy_from_slice(&15u32.to_le_bytes()); // gap to 20 is 16
    line[20..24].copy_from_slice(&10u32.to_le_bytes()); // gap to 60 is 36
    line[60..64].copy_from_slice(&35u32.to_le_bytes()); // gap to the end is 36
    let out = dwarf::fix_lines(&line, vec![60, 0, 20]);
    assert_eq!(&out[0..4], &16u32.to_le_bytes());
    assert_eq!(&out[20..24], &10u32.to_le_bytes());
    assert_eq!(&out[60..64], &36u32.to_le_bytes());
}

/// A modern build's `<stdin>` objects take their names from the map's
/// input sections, a long section name's address on the next line.
#[test]
fn stdin_objects_are_named_from_the_map() {
    use SymKind::*;
    let map = [
        " .text          0x00000000        0x0 data/unused.o",
        " .text          0x080003ac      0x628 src/main.o",
        "                0x080003ac                AgbMain",
        " .text.unlikely",
        "                0x080009d4       0x20 src/battle.o",
        " ewram_data     0x02000004        0x5 src/battle.o",
        " .bss           0x0300004e        0x3 src/siirtc.o",
        " .bss           0x03000051        0x1 src/factory.o",
    ]
    .join("\n");
    let sections = map_sections(&map);
    assert_eq!(sections[&0x0800_03ac], (0x0800_09d4, "main.o".to_string()));
    assert_eq!(
        sections[&0x0800_09d4],
        (0x0800_09f4, "battle.o".to_string())
    );
    assert_eq!(
        sections[&0x0200_0004],
        (0x0200_0009, "battle.o".to_string())
    );
    assert_eq!(sections.len(), 5);
    let mut syms = vec![
        sym("<stdin>", 0, 0, File, false, 0),
        sym("Cmd_end", 0x0800_0401, 4, Func, false, 1),
        sym("<stdin>", 0, 0, File, false, 0),
        sym("sState", 0x0200_0004, 1, Object, false, 3),
        sym("Cmd_end", 0x0800_09d5, 4, Func, false, 1),
        sym("<stdin>", 0, 0, File, false, 0),
        // An odd data address: bit 0 isn't a Thumb bit here.
        sym("sSwapped", 0x0300_0051, 1, NoType, false, 3),
        sym("<stdin>", 0, 0, File, false, 0),
        sym("AgbMain", 0x0800_03ad, 4, Func, true, 1),
    ];
    assert_eq!(name_stdin_files(&mut syms, &sections), 3);
    let files: Vec<&str> = syms
        .iter()
        .filter(|s| s.kind == File)
        .map(|s| s.name.as_str())
        .collect();
    // The last places only a global, which names no object.
    assert_eq!(files, ["main.o", "battle.o", "factory.o", "<stdin>"]);
}

#[test]
fn a_field_takes_the_define_family_pret_sets_it_with() {
    use dwarf::{Field, Layout};
    use values::*;
    let h = "#define OPTIONS_TEXT_SPEED_SLOW 0\n\
             #define OPTIONS_TEXT_SPEED_MID 1 // the default\n\
             #define  OPTIONS_TEXT_SPEED_FAST\t0x2\n\
             #define OPTIONS_TEXT_SPEED_COUNT 3\n\
             #define OPTIONS_TEXT_SPEED_LATER (OPTIONS_TEXT_SPEED_FAST + 1)\n\
             #define COOL_RIBBON_NORMAL 1\n\
             #define COOL_RIBBON_SUPER 2\n";
    let defs = defines_in(h, "include/constants/global.h");
    let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "OPTIONS_TEXT_SPEED_SLOW",
            "OPTIONS_TEXT_SPEED_MID",
            "OPTIONS_TEXT_SPEED_FAST",
            "OPTIONS_TEXT_SPEED_COUNT",
            "COOL_RIBBON_NORMAL",
            "COOL_RIBBON_SUPER"
        ]
    );
    assert_eq!(upper_snake("optionsTextSpeed"), "OPTIONS_TEXT_SPEED");
    assert_eq!(upper_snake("otId"), "OT_ID");
    let c = "gSaveBlock2Ptr->optionsTextSpeed = OPTIONS_TEXT_SPEED_MID;\n\
             if (p.cool == 2) x.coolRibbon = COOL_RIBBON_SUPER;\n\
             .effect = EFFECT_HIT, gContestMoves[m].effect != CONTEST_EFFECT_X;";
    let uses: std::collections::BTreeSet<_> = uses_in(c).into_iter().collect();
    assert!(uses.contains(&("optionsTextSpeed".into(), "OPTIONS_TEXT_SPEED_MID".into())));
    assert!(uses.contains(&("effect".into(), "CONTEST_EFFECT_X".into())));
    assert!(!uses.iter().any(|(f, _)| f == "cool"));
    let field = |name: &str, bits| Field {
        name: name.into(),
        off: 20,
        size: 2,
        ty: "u16".into(),
        bits,
    };
    let types = BTreeMap::from([(
        "struct SaveBlock2".to_string(),
        Layout::Struct {
            size: 24,
            fields: vec![
                field("optionsTextSpeed", Some((0, 3))),
                // Too narrow for FAST.
                field("optionsTextSpeed2", Some((3, 1))),
                field("cool", None),
                field("coolRibbon", None),
            ],
        },
    )]);
    let fams = families(&defs, &uses, &types);
    let ts = &fams["OPTIONS_TEXT_SPEED"];
    assert_eq!(ts.fields, ["struct SaveBlock2.optionsTextSpeed"]);
    // COUNT is a bound, not a value.
    assert_eq!(
        ts.names,
        [
            ("OPTIONS_TEXT_SPEED_SLOW".to_string(), 0),
            ("OPTIONS_TEXT_SPEED_MID".to_string(), 1),
            ("OPTIONS_TEXT_SPEED_FAST".to_string(), 2)
        ]
    );
    // `cool` spells COOL_RIBBON_* by name, but pret never sets it so.
    assert_eq!(fams["COOL_RIBBON"].fields, ["struct SaveBlock2.coolRibbon"]);
    assert!(!fams.contains_key("COOL"));
    // What it writes loads as codegen reads it.
    let text = format!("[map]\nrom_sha1 = \"00\"\n{}", toml(&fams));
    let m = codegen::names::SourceMap::from_texts("00", &[&text]).unwrap();
    let v = &m.values["OPTIONS_TEXT_SPEED"];
    assert_eq!(v.file, "include/constants/global.h");
    assert_eq!(
        v.fields,
        [(
            "struct SaveBlock2".to_string(),
            "optionsTextSpeed".to_string()
        )]
    );
    assert_eq!(v.names[1], ("OPTIONS_TEXT_SPEED_MID".to_string(), 1));
}

#[test]
fn a_field_or_global_takes_the_enum_its_type_is() {
    use dwarf::{Field, Layout};
    use values::*;
    // mzm's MAKE_ENUM, a plain enum, comments, an explicit value, a
    // reference to an earlier enumerator, and one left out whole.
    let h = "MAKE_ENUM(s16, GameMode) {\n  GM_SOFT_RESET, // 0\n  GM_INTRO,\n  GM_TITLE\n};\n\
             MAKE_ENUM(u8, SubMode) { SUB_A = 1, SUB_B, SUB_C = 5, SUB_D = SUB_A, SUB_COUNT };\n\
             enum Odd { ODD_A = 1 << 2, ODD_B };\n\
             typedef enum { ANON_A, ANON_B } Anon;\n";
    let es = enums_in(h, "include/constants/game_state.h");
    let got: Vec<(&str, Vec<u32>)> = es
        .iter()
        .map(|e| (e.name.as_str(), e.values.iter().map(|v| v.1).collect()))
        .collect();
    assert_eq!(
        got,
        [
            ("GameMode", vec![0, 1, 2]),
            ("SubMode", vec![1, 2, 5, 1, 2])
        ]
    );
    let ex =
        externs_in("extern GameMode gMainGameMode;\nextern u8 gArr[4];\n/* extern Foo gNo; */\n");
    assert_eq!(ex, [("gMainGameMode".to_string(), "GameMode".to_string())]);
    // The DWARF's enum (c/switch's `enum PenState_`), its typedef a
    // field's type.
    let types = BTreeMap::from([
        (
            "enum PenState_".to_string(),
            Layout::Enum {
                size: 4,
                values: vec![("PEN_IDLE".into(), 0), ("PEN_RIGHT".into(), 1)],
            },
        ),
        (
            "struct Pen".to_string(),
            Layout::Struct {
                size: 2,
                fields: vec![
                    Field {
                        name: "state".into(),
                        off: 0,
                        size: 1,
                        ty: "PenState".into(),
                        bits: None,
                    },
                    Field {
                        name: "step".into(),
                        off: 1,
                        size: 1,
                        ty: "u8".into(),
                        bits: None,
                    },
                ],
            },
        ),
    ]);
    let mut all = es.clone();
    all.extend(dwarf_enums(&types));
    let globals = BTreeMap::from([
        ("gMainGameMode".to_string(), ("GameMode".to_string(), 2)),
        ("gSub".to_string(), ("SubMode".to_string(), 1)),
        // Wider than a register: not a scalar.
        ("gWide".to_string(), ("GameMode".to_string(), 8)),
    ]);
    let fams = enum_families(&all, &types, &globals, &BTreeMap::new());
    assert_eq!(fams["GameMode"].globals, ["gMainGameMode"]);
    assert_eq!(fams["GameMode"].file, "include/constants/game_state.h");
    assert_eq!(fams["PenState"].fields, ["struct Pen.state"]);
    // SUB_COUNT is a bound; SUB_A and SUB_D share 1, so neither names it.
    assert_eq!(
        fams["SubMode"].names,
        [("SUB_B".to_string(), 2), ("SUB_C".to_string(), 5)]
    );
    assert_eq!(fams["SubMode"].globals, ["gSub"]);
    // What it writes loads as codegen reads it, and types the global.
    let text = format!(
        "[map]\nrom_sha1 = \"00\"\n[data]\n0x03000c70 = {{ name = \"gMainGameMode\", size = 2 }}\n{}",
        toml(&fams)
    );
    let m = codegen::names::SourceMap::from_texts("00", &[&text]).unwrap();
    assert_eq!(m.values["GameMode"].globals, ["gMainGameMode"]);
    let vs = m.typed.values_of_global(0x0300_0c70).unwrap();
    assert_eq!(vs[&1], "GM_INTRO");
    assert!(m.typed.has_values());
}

#[test]
fn a_declaration_types_a_label_by_its_name() {
    // agbcc writes `extern struct Kirby gKirbys[];`'s bound as `[1]`.
    assert_eq!(
        dwarf::unsized_decl("struct Kirby [1]".into()),
        "struct Kirby []"
    );
    assert_eq!(dwarf::unsized_decl("u8 [1][2]".into()), "u8 [][2]");
    assert_eq!(dwarf::unsized_decl("u8 [4]".into()), "u8 [4]");
    assert_eq!(dwarf::unsized_decl("u8 (*)[1]".into()), "u8 (*)[1]");
    let mut d = dwarf::Debug::default();
    d.globals.insert(0x0200_0000, ("gA".into(), "u32".into()));
    let mut two = std::collections::BTreeMap::new();
    two.insert("u16 []".to_string(), 2);
    two.insert("u16 [4]".to_string(), 2);
    two.insert("u8".to_string(), 1);
    d.decls.insert("gB".into(), two);
    // An address DWARF gives wins; else the most units' type, a length
    // over none on a tie.
    assert_eq!(d.data_fields(0x0200_0000, "gB"), ", type = \"u32\"");
    assert_eq!(d.data_fields(0x0200_0010, "gB"), ", type = \"u16 [4]\"");
    assert_eq!(d.data_fields(0x0200_0010, "gC"), "");
}
#[test]
fn a_parameter_takes_the_family_pret_calls_pass_it() {
    use values::*;
    // Calls with constants, a sum's base, a string with a comma, a
    // comment, nested calls and a keyword that isn't one.
    let c = "void HealPlayerParty(void) {\n\
             u16 hp = GetMonData(&gPlayerParty[i], MON_DATA_MAX_HP);\n\
             x = GetMonData(&p[i], MON_DATA_MOVE1 + j, buf); /* GetMonData(m, MON_DATA_X) */\n\
             Print(\"a, b\", FONT_NORMAL); if (FOO_A) Use(Twice(SE_A), SE_B ++);\n\
             SetMode(MODE_A); SetMode(TRUE); Both(ONE_A); Both(TWO_B); Clear(); }";
    let calls = calls_in(c);
    let got: Vec<(&str, usize, usize, &str)> = calls
        .iter()
        .map(|c| (c.func.as_str(), c.nargs, c.index, c.name.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("GetMonData", 2, 1, "MON_DATA_MAX_HP"),
            ("GetMonData", 3, 1, "MON_DATA_MOVE1"),
            ("Print", 2, 1, "FONT_NORMAL"),
            ("Twice", 1, 0, "SE_A"),
            ("SetMode", 1, 0, "MODE_A"),
            ("SetMode", 1, 0, "TRUE"),
            ("Both", 1, 0, "ONE_A"),
            ("Both", 1, 0, "TWO_B"),
        ]
    );
    let h = "#define FONT_SMALL 0\n#define FONT_NORMAL 1\n#define SE_A 1\n#define SE_B 2\n\
             #define MODE_A 0\n#define MODE_B 1\n#define ONE_A 1\n#define ONE_B 2\n\
             #define TWO_A 1\n#define TWO_B 2\n";
    let defs = defines_in(h, "include/constants/x.h");
    // pret's anonymous enum of a header outside constants/.
    let enums = enums_any(
        "enum {\n MON_DATA_PERSONALITY,\n MON_DATA_MAX_HP = 0x3a,\n MON_DATA_MOVE1 = 13,\n};\n",
        "include/pokemon.h",
    );
    assert_eq!(enums[0].name, "");
    // GetMonData is a macro that picks GetMonData2 or GetMonData3 by its
    // count, one address: the names file calls it GetMonData2.
    let resolve = |f: &str, n: usize| match (f, n) {
        ("GetMonData", 2 | 3) => Some("GetMonData2".to_string()),
        ("Print" | "SetMode" | "Both" | "Twice", _) => Some(f.to_string()),
        _ => None,
    };
    let mut fams = std::collections::BTreeMap::new();
    arg_families(&defs, &enums, &calls, resolve, &mut fams);
    assert_eq!(fams["MON_DATA"].args, ["GetMonData2:1"]);
    // A call passes MON_DATA_MOVE1 + j: a sum there may take a name.
    assert_eq!(fams["MON_DATA"].sums, ["GetMonData2:1"]);
    assert!(fams["FONT"].sums.is_empty());
    assert_eq!(fams["MON_DATA"].file, "include/pokemon.h");
    assert_eq!(
        fams["MON_DATA"].names[1],
        ("MON_DATA_MAX_HP".to_string(), 0x3a)
    );
    assert_eq!(fams["FONT"].args, ["Print:1"]);
    // One call passes SE_A alone; SE_B's `++` isn't a constant's sum.
    assert_eq!(fams["SE"].args, ["Twice:0"]);
    // TRUE is no family's: SetMode takes none. ONE_A and TWO_B are two
    // families' and share values: Both takes none.
    assert!(!fams.contains_key("MODE"));
    assert!(!fams.contains_key("ONE") && !fams.contains_key("TWO"));
    // What it writes loads as codegen reads it, and ties the register.
    let text = format!(
        "[map]\nrom_sha1 = \"00\"\n[functions]\n0x08000101 = {{ name = \"GetMonData2\", proto = \"u32 GetMonData3(struct Pokemon *mon, s32 field, u8 *data)\" }}\n{}",
        toml(&fams)
    );
    let m = codegen::names::SourceMap::from_texts("00", &[&text]).unwrap();
    assert_eq!(m.values["MON_DATA"].args, [("GetMonData2".to_string(), 1)]);
    let vs = m.typed.values_of_arg(0x0800_0101, 1).unwrap();
    assert_eq!(vs[&13], "MON_DATA_MOVE1");
    assert!(m.typed.values_of_arg(0x0800_0101, 0).is_none());
    assert_eq!(
        m.typed.sum_values_of_arg(0x0800_0101, 1).unwrap()[&13],
        "MON_DATA_MOVE1"
    );
    assert!(m.typed.has_values());
}

#[test]
fn a_bitfield_straddling_its_unit_is_placed_from_lower() {
    use dwarf::place_bits;
    // agbcc's struct { u8 a:4, b:2, c:1, d:1; u16 beats:10; }: `beats`
    // is at bits 8-17, DWARF 2 a u16 unit at 2 with bit_offset 14.
    assert_eq!(
        place_bits(2, 2, Some(10), Some(14), None),
        (0, 4, Some((8, 10)))
    );
    // The byte's fields stay as they were: `a` at bits 0-3, `d` at 7.
    assert_eq!(
        place_bits(0, 1, Some(4), Some(4), None),
        (0, 1, Some((0, 4)))
    );
    assert_eq!(
        place_bits(0, 1, Some(1), Some(0), None),
        (0, 1, Some((7, 1)))
    );
    // A u16 field inside its unit: `level : 6` after `beats : 10`.
    assert_eq!(
        place_bits(0, 2, Some(6), Some(0), None),
        (0, 2, Some((10, 6)))
    );
    // DWARF 4 counts from the struct's start: the same straddle.
    assert_eq!(
        place_bits(0, 2, Some(10), None, Some(8)),
        (0, 4, Some((8, 10)))
    );
    assert_eq!(
        place_bits(0, 2, Some(6), None, Some(26)),
        (2, 2, Some((10, 6)))
    );
    // Not a bitfield.
    assert_eq!(place_bits(4, 2, None, None, None), (4, 2, None));
}

#[test]
fn a_headers_declarations_are_read_as_prototypes() {
    use values::protos_in;
    let h = "u32 GetMonData3(struct Pokemon *mon, s32 field, u8 *data);\n\
             u32 GetMonData2(struct Pokemon *mon, s32 field); // two\n\
             extern const u8 *GetName(u16 id);\n\
             void (*sCallback)(void);\n\
             #define F(x) G(x);\n\
             typedef void (*TaskFunc)(u8 taskId);\n\
             return Foo(x);\n\
             x = Bar(y);\n";
    let ps = protos_in(h);
    assert_eq!(
        ps,
        [
            (
                "GetMonData3".to_string(),
                "u32 GetMonData3(struct Pokemon *mon, s32 field, u8 *data)".to_string()
            ),
            (
                "GetMonData2".to_string(),
                "u32 GetMonData2(struct Pokemon *mon, s32 field)".to_string()
            ),
            (
                "GetName".to_string(),
                "const u8 *GetName(u16 id)".to_string()
            ),
        ]
    );
}

#[test]
fn pieces_give_a_slot_where_they_agree() {
    use dwarf::{Home, home};
    // c-chain-gcc frame()'s ctx: piece 12; fbreg -32; piece 2; reg4;
    // piece 2; fbreg -28; piece 4. Its start: fbreg -44, so 12 with a
    // frame base 56 above sp.
    let ctx = [
        0x93, 12, 0x91, 0x60, 0x93, 2, 0x54, 0x93, 2, 0x91, 0x64, 0x93, 4,
    ];
    assert_eq!(home(&ctx, Some(56)), Some(Home::Slot(12)));
    assert_eq!(home(&ctx, None), None);
    // Disagreeing pieces (fbreg -28 where -32 + 4 = -28 would agree).
    let bad = [0x93, 12, 0x91, 0x60, 0x93, 2, 0x91, 0x60, 0x93, 4];
    assert_eq!(home(&bad, Some(56)), None);
    // Registers alone, and a bit piece: no slot.
    assert_eq!(home(&[0x93, 14, 0x54, 0x93, 2, 0x93, 4], Some(56)), None);
    assert_eq!(home(&[0x91, 0x60, 0x9d, 8, 0], Some(56)), None);
    // A plain slot is still one.
    assert_eq!(home(&[0x91, 0x60], Some(56)), Some(Home::Slot(24)));
}

#[test]
fn a_family_keeps_a_value_two_of_its_blocks_share() {
    use dwarf::{Field, Layout};
    use values::*;
    // pokemon.h's MON_MALE and MON_GIVEN_TO_PARTY are both 0, in two
    // blocks of one header.
    let h = "#define MON_GIVEN_TO_PARTY 0\n\
             #define MON_GIVEN_TO_PC 1\n\
             #define MON_CANT_GIVE 2\n\
             \n\
             #define MON_HAS_MAX_MOVES 0xFFFF\n\
             \n\
             #define MON_MALE 0x00\n\
             #define MON_FEMALE 0xFE\n\
             #define MON_GENDERLESS 0xFF\n";
    let defs = defines_in(h, "include/constants/pokemon.h");
    assert_eq!(defs[0].block, defs[2].block);
    assert_ne!(defs[2].block, defs[5].block);
    let call = |func: &str, name: &str| CallArg {
        func: func.into(),
        nargs: 2,
        index: 1,
        name: name.into(),
        sum: false,
    };
    let calls = [
        call("NameHasGenderSymbol", "MON_MALE"),
        call("NameHasGenderSymbol", "MON_FEMALE"),
        call("Give", "MON_GIVEN_TO_PC"),
        call("Give", "MON_HAS_MAX_MOVES"),
    ];
    let mut fams = BTreeMap::new();
    arg_families(&defs, &[], &calls, |f, _| Some(f.to_string()), &mut fams);
    // The gender block, 0 named.
    let g = &fams["MON:MON_MALE"];
    assert_eq!(g.args, ["NameHasGenderSymbol:1"]);
    assert_eq!(
        g.names,
        [
            ("MON_MALE".to_string(), 0),
            ("MON_FEMALE".to_string(), 0xfe),
            ("MON_GENDERLESS".to_string(), 0xff)
        ]
    );
    // Names the whole family holds keep it, 0 left out.
    let w = &fams["MON"];
    assert_eq!(w.args, ["Give:1"]);
    assert!(!w.names.iter().any(|&(_, v)| v == 0));
    // A field set with a shared name narrows the same way.
    let uses = uses_in("p->mon = MON_GIVEN_TO_PARTY;")
        .into_iter()
        .collect();
    let types = BTreeMap::from([(
        "struct X".to_string(),
        Layout::Struct {
            size: 4,
            fields: vec![Field {
                name: "mon".into(),
                off: 0,
                size: 1,
                ty: "u8".into(),
                bits: None,
            }],
        },
    )]);
    let fams = families(&defs, &uses, &types);
    let p = &fams["MON:MON_GIVEN_TO_PARTY"];
    assert_eq!(p.fields, ["struct X.mon"]);
    assert_eq!(p.names.len(), 3);
    // Codegen loads the narrowed key and names 0 there.
    let text = format!("[map]\nrom_sha1 = \"00\"\n{}", toml(&fams));
    let m = codegen::names::SourceMap::from_texts("00", &[&text]).unwrap();
    assert_eq!(m.values["MON:MON_GIVEN_TO_PARTY"].names[0].1, 0);
}

#[test]
fn a_function_whose_returns_name_one_family_takes_it() {
    use values::*;
    let c = "#define RET(x) { return MON_FEMALE; }\n\
             static const u8 sTable[] = { MON_MALE };\n\
             u8 GetGender(struct Pokemon *mon)\n{\n    if (Random() & 1) // return MON_X;\n        return MON_FEMALE;\n    \
             else\n        return (MON_MALE);\n}\n\
             u8 Mixed(void) { if (a) return MON_MALE; return TRUE; }\n\
             u8 Count(void) { return x + 1; }\n\
             void Str(void) { Print(\"return MON_FEMALE;\"); }\n";
    let rets = returns_in(c);
    assert_eq!(
        rets,
        [
            Return {
                func: "GetGender".into(),
                name: "MON_FEMALE".into()
            },
            Return {
                func: "GetGender".into(),
                name: "MON_MALE".into()
            },
            Return {
                func: "Mixed".into(),
                name: "MON_MALE".into()
            },
            Return {
                func: "Mixed".into(),
                name: "TRUE".into()
            },
        ]
    );
    let defs = defines_in(
        "#define MON_MALE 0x00\n#define MON_FEMALE 0xFE\n#define MON_GENDERLESS 0xFF\n",
        "include/constants/pokemon.h",
    );
    let mut fams = std::collections::BTreeMap::new();
    ret_families(&defs, &[], &rets, |f| Some(f.to_string()), &mut fams);
    // TRUE is no family's: Mixed takes none.
    assert_eq!(fams["MON"].rets, ["GetGender"]);
    let text = format!(
        "[map]\nrom_sha1 = \"00\"\n[functions]\n0x08000101 = {{ name = \"GetGender\", proto = \"u8 GetGender(struct Pokemon *mon)\" }}\n{}",
        toml(&fams)
    );
    let m = codegen::names::SourceMap::from_texts("00", &[&text]).unwrap();
    assert_eq!(m.values["MON"].rets, ["GetGender"]);
    assert_eq!(
        m.typed.values_of_ret(0x0800_0101).unwrap()[&0xfe],
        "MON_FEMALE"
    );
    assert!(m.typed.has_values());
}

#[test]
fn a_calls_result_compared_with_a_family_takes_it_by_its_constant_argument() {
    use values::*;
    let c = "void F(struct Pokemon *mon)\n{\n    u16 species = GetMonData(mon, MON_DATA_SPECIES);\n    \
             u8 lvl;\n    lvl = GetMonData(mon, MON_DATA_LEVEL);\n    if (species != SPECIES_SHEDINJA && lvl == MAX_LEVEL)\n        \
             return;\n    if (GetMonData(mon, MON_DATA_HELD_ITEM) == ITEM_NONE)\n        return;\n    \
             s->x = GetMonData(mon, MON_DATA_SPECIES);\n    if (s->x == ITEM_NONE) return;\n}\n";
    let k = keyed_in(c);
    let got: Vec<(&str, usize, &str, &str)> = k
        .iter()
        .map(|k| (k.func.as_str(), k.index, k.key.as_str(), k.name.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("GetMonData", 1, "MON_DATA_SPECIES", "SPECIES_SHEDINJA"),
            ("GetMonData", 1, "MON_DATA_LEVEL", "MAX_LEVEL"),
            ("GetMonData", 1, "MON_DATA_HELD_ITEM", "ITEM_NONE"),
        ]
    );
    let defs = defines_in(
        "#define MON_DATA_SPECIES 11\n#define MON_DATA_HELD_ITEM 12\n#define MON_DATA_LEVEL 56\n\
         #define SPECIES_NONE 0\n#define SPECIES_SHEDINJA 303\n#define ITEM_NONE 0\n#define ITEM_POTION 13\n\
         #define MAX_LEVEL 100\n#define MAX_MON_MOVES 4\n",
        "include/constants/x.h",
    );
    let mut fams = std::collections::BTreeMap::new();
    let resolve = |f: &str, _: usize| Some(format!("{f}2"));
    keyed_families(&defs, &[], &k, resolve, &mut fams);
    assert_eq!(fams["SPECIES"].keyed, ["GetMonData2:1:11"]);
    assert_eq!(fams["ITEM"].keyed, ["GetMonData2:1:12"]);
    // MAX_LEVEL's MAX is a bound word: maxima of many things, no family.
    assert!(!fams.contains_key("MAX"));
    let text = format!(
        "[map]\nrom_sha1 = \"00\"\n[functions]\n0x08000101 = {{ name = \"GetMonData2\", proto = \"u32 GetMonData3(struct Pokemon *mon, s32 field, u8 *data)\" }}\n{}",
        toml(&fams)
    );
    let m = codegen::names::SourceMap::from_texts("00", &[&text]).unwrap();
    assert_eq!(
        m.values["SPECIES"].keyed,
        [("GetMonData2".to_string(), 1, 11)]
    );
    assert_eq!(
        m.typed.values_of_keyed(0x0800_0101, 1, 11).unwrap()[&303],
        "SPECIES_SHEDINJA"
    );
    assert!(
        m.typed
            .values_of_keyed(0x0800_0101, 1, 12)
            .unwrap()
            .contains_key(&13)
    );
    assert_eq!(
        m.typed
            .keyed_regs(0x0800_0101)
            .into_iter()
            .collect::<Vec<_>>(),
        [1]
    );
}

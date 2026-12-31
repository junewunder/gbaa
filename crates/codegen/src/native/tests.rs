use super::*;

#[test]
fn batch_counts_add_and_diagnostics_stay_in_print_order() {
    let mut total = Soft::default();
    for k in [5, 2] {
        let mut batch = Soft {
            locals: 1,
            traps: vec![k],
            planted_slot: k == 5,
            ..Soft::default()
        };
        batch.access.insert((false, Where::Object), 3);
        batch
            .helpers
            .calls
            .entry("example".into())
            .or_default()
            .insert((k, 1));
        batch.value_names.get_mut().insert("VALUE".into(), k);
        total.merge(batch);
    }
    assert_eq!(total.traps, [5, 2]);
    assert_eq!(total.locals, 2);
    assert!(total.planted_slot);
    assert_eq!(total.access[&(false, Where::Object)], 6);
    assert_eq!(total.helpers.calls["example"].len(), 2);
    assert_eq!(total.value_names.get_mut()["VALUE"], 2);
}

/// A constant agrees with a family that holds it, in either order, and
/// rules out one that doesn't (readable/constants-assigned-by-name).
#[test]
fn a_family_takes_in_the_constants_it_holds() {
    let one = Fam::One(BTreeMap::from([(0, "A".into()), (2, "B".into())]));
    let c = |k: &[u32]| Fam::Consts(k.iter().copied().collect());
    assert_eq!(c(&[0]).meet(one.clone()), one);
    assert_eq!(one.clone().meet(c(&[0, 2])), one);
    assert_eq!(c(&[0]).meet(c(&[2])), c(&[0, 2]));
    assert_eq!(c(&[0]).meet(c(&[1])).meet(one.clone()), Fam::None);
    assert_eq!(one.clone().meet(c(&[1])), Fam::None);
    assert_eq!(Fam::Open.meet(c(&[1])), c(&[1]));
}

#[test]
fn only_known_non_io_ranges_skip_the_bank() {
    assert!(!store_may_reach_io(Where::Computed(metrics::region(
        0x0300_0000
    ))));
    assert!(store_may_reach_io(Where::Computed(metrics::region(
        0x0400_0208
    ))));
    assert!(store_may_reach_io(Where::Unknown));
}

#[test]
fn libgcc_division_is_known_by_its_symbol() {
    let d = |signed, mod_r0, rem| {
        Some(Div {
            signed,
            mod_r0,
            rem,
        })
    };
    assert_eq!(division_of("__divsi3"), d(true, false, None));
    assert_eq!(division_of("__udivsi3"), d(false, false, None));
    assert_eq!(division_of("__modsi3"), d(true, true, None));
    assert_eq!(division_of("__umodsi3"), d(false, true, None));
    assert_eq!(division_of("__aeabi_idiv"), d(true, false, None));
    assert_eq!(division_of("__aeabi_uidiv"), d(false, false, None));
    assert_eq!(division_of("__aeabi_idivmod"), d(true, false, Some(1)));
    // A linker's Thumb veneer of one.
    assert_eq!(
        division_of("____aeabi_uidivmod_from_thumb"),
        d(false, false, Some(1))
    );
    for other in ["__div0", "__aeabi_idiv0", "__aeabi_ldiv0", "divide", "Div"] {
        assert_eq!(division_of(other), None, "{other}");
    }
    assert!(is_name("v21") && is_name("unk_be3") && is_name("r1"));
    assert!(!is_name("0x5u32") && !is_name("r4 << 8") && !is_name("ld32(g, r1)"));
}

#[test]
fn a_taken_register_the_printed_code_never_reads_is_counted() {
    // r1 is only written; r0 is read after its write, as a loop's
    // exit may read the value it came with; r13's write reads it.
    let body =
        "    r1 = 5;\n    r0 = ld32(g, r1);\n    r13 = r13.wrapping_add(4);\n    return Ok(r0);\n";
    assert!(reads_name(body, "r0"));
    assert!(reads_name(body, "r13"));
    assert_eq!(taken_unread(body, ["r0", "r13"].into_iter()), 0);
    let only_written = "    r1 = 5;\n    [r2, r3] = f(g);\n    let r4 = 0;\n    return Ok(r0);\n";
    for r in ["r1", "r2", "r3", "r4"] {
        assert!(!reads_name(only_written, r), "{r}");
    }
    assert_eq!(taken_unread(only_written, ["r0", "r1"].into_iter()), 1);
    assert_eq!(taken_unread(only_written, ["r0"].into_iter()), 0);
    // A compound write, a match arm's pattern and a condition read.
    assert!(reads_name("    r1 += 1;\n", "r1"));
    assert!(reads_name("    match r2 { 0 => { r2 = 1; } }\n", "r2"));
    assert!(reads_name("    5 => r3 = r3 | 1,\n", "r3"));
    assert!(reads_name("    if cf { r0 = 1; }\n", "cf"));
    assert!(!reads_name("    cf = v7 >= 100;\n", "cf"));
}

#[test]
fn a_break_ending_an_arm_where_it_falls_anyway_goes() {
    assert_eq!(fall_off("    x = 1;\n    break 'b6;\n", 6), "    x = 1;\n");
    assert_eq!(fall_off("break 'b6;", 6), "");
    // Another label's, or one not at the end, stays.
    assert_eq!(fall_off("break 'b16;\n", 6), "break 'b16;\n");
    assert_eq!(fall_off("break 'b6; x = 1;\n", 6), "break 'b6; x = 1;\n");
}

#[test]
fn an_arm_diverges_only_when_its_last_statement_jumps_away() {
    assert!(diverges("    x = 1;\n    break 'b3;\n"));
    assert!(diverges("f(g)?; return Ok(r0);"));
    assert!(diverges("continue 'l2;"));
    assert!(!diverges(""));
    assert!(!diverges("x = 1;"));
    assert!(diverges(&format!("f(g)?;\n  {NEVER_RETURNS}\n")));
    assert!(!diverges(&format!("if x {{ {NEVER_RETURNS} }}")));
    // A block may fall off its end: taken to.
    assert!(!diverges("if v { return Ok(r0); }"));
    assert!(!diverges("let returned: u32 = 1;"));
}

#[test]
fn arms_of_the_same_code_are_one_and_the_last_takes_its_own() {
    let arms = vec![
        vec![(1, 1)],
        vec![(2, 4)],
        vec![(5, 5)],
        vec![(6, u32::MAX), (0, 0)],
    ];
    let bodies: Vec<String> = ["a", "b", "a", "b"].map(String::from).to_vec();
    let m = merge_arms(bodies.clone(), &arms, false);
    // 2..=4 is the last's code: `_` takes it.
    assert_eq!(
        m,
        vec![
            ("a".to_string(), vec![(1, 1), (5, 5)]),
            ("b".to_string(), vec![(0, 0), (6, u32::MAX)]),
        ]
    );
    // An open `match`'s last arm goes on in its block: none join it.
    let m = merge_arms(bodies, &arms, true);
    assert_eq!(m.len(), 3);
    assert_eq!(m[1], ("b".to_string(), vec![(2, 4)]));
}

/// A ROM whose reset jumps by `ldr r3, =0x03000000; bx r3` into code
/// a `[[copy]]` puts in IWRAM, `ldr r0, [r4]; bx lr`: it reads r4 as
/// it came. `first` and `before_jump` are the reset's first
/// instruction and the one before its `bx`; `pointer`, whether the
/// copy's address is also a word of the ROM besides the jump's literal.
fn jump_into_a_copy(first: u32, before_jump: u32, pointer: bool) -> Vec<Hole> {
    let mut words = vec![0xE1A0_0000u32; 0x48];
    words[0] = first;
    if first == BL_SHARER {
        // The called function loads the jump's literal too (one pool
        // entry shared) and stores it: `ldr r1, [pc, #-0x14]` (the word
        // at 0x14); `str r1, [r0]`; `bx lr`.
        words[8] = 0xE51F_1014;
        words[9] = 0xE580_1000;
        words[10] = 0xE12F_FF1E;
    }
    words[1] = 0xE59F_3008; // ldr r3, [pc, #8]: the word at 0x14
    words[2] = before_jump;
    words[3] = 0xE12F_FF13; // bx r3
    words[4] = 0xEAFF_FFFE; // b .
    words[5] = 0x0300_0000;
    words[6] = if pointer { 0x0300_0000 } else { 0 };
    words[0x40] = 0xE594_0000; // ldr r0, [r4]
    words[0x41] = 0xE12F_FF1E; // bx lr
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut holes = Holes::parse(
            "[[copy]]\nsrc = 0x08000100\ndst = 0x03000000\nlen = 8\nroots = [0x03000000]\nwhy = \"t\"\n",
        )
        .unwrap();
    holes.holes_only = true;
    // The ROM never makes its copy, which the patch run would take
    // for code patched to IWRAM's zeroes ([`crate::patches`]).
    holes.patches_ignored = true;
    lift(&rom, "t", &holes).holes
}

/// Chains of `&` with constants print as one mask, `!` its clear bits
/// where it has more set than clear, and chains of `|` as one; an `&`
/// then an `|` doesn't fold, nor a chain whose inner link is used
/// again; one past a write of the register it masks folds, the value
/// read before the write (native/lift-mask-fold).
#[test]
fn mask_chains_print_as_one_mask() {
    let mut words = [0xE1A0_0000u32; 0x18];
    words[0] = 0xE3C1_0002; // bic r0, r1, #2
    words[1] = 0xE3C0_0070; // bic r0, r0, #0x70
    words[2] = 0xE3C0_0A01; // bic r0, r0, #0x1000
    words[3] = 0xE581_0000; // str r0, [r1]
    words[4] = 0xE381_2001; // orr r2, r1, #1
    words[5] = 0xE382_2004; // orr r2, r2, #4
    words[6] = 0xE581_2004; // str r2, [r1, #4]
    words[7] = 0xE201_30F0; // and r3, r1, #0xf0
    words[8] = 0xE383_3001; // orr r3, r3, #1
    words[9] = 0xE581_3008; // str r3, [r1, #8]
    words[10] = 0xE201_40F0; // and r4, r1, #0xf0
    words[11] = 0xE204_5030; // and r5, r4, #0x30
    words[12] = 0xE581_400C; // str r4, [r1, #12]
    words[13] = 0xE581_5010; // str r5, [r1, #16]
    words[14] = 0xE201_60F0; // and r6, r1, #0xf0
    words[15] = 0xE3A0_1000; // mov r1, #0
    words[16] = 0xE206_7030; // and r7, r6, #0x30
    words[17] = 0xE581_7000; // str r7, [r1]
    words[18] = 0xEAFF_FFFE; // b .
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let l = lift(&rom, "t", &Holes::parse("").unwrap());
    let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
    let reset = &text[text.find("pub fn f_08000000(").expect("the reset")..];
    let reset = &reset[..reset.find("\n}\n").unwrap()];
    assert!(reset.contains("(r1 & !0x1072u32)"), "{reset}");
    assert!(reset.contains("(r1 | 0x5u32)"), "{reset}");
    assert!(reset.contains("((r1 & 0xf0u32) | 0x1u32)"), "{reset}");
    assert!(reset.contains("(v37 & 0x30u32)"), "{reset}");
    assert!(reset.contains("(r1 & 0x30u32)"), "{reset}");
    assert_eq!(l.metrics.get("masks_folded"), Some(4));
    assert_eq!(l.metrics.get("mask_chains"), Some(0));
    assert!(
        l.report.contains(
            "4 links of `&` or `|` with constants folded into the next one's mask; 0 chains left"
        ),
        "{}",
        l.report
    );
}

/// A function called by name, whose address ROM also holds, unaligned,
/// in a script's bytes: a pointer made from them must find it in
/// `FNS`. With other bytes there, only its caller reaches it.
#[test]
fn a_function_script_bytes_point_to_is_in_fns() {
    let in_fns = |script: u32| {
        let mut words = [0u32; 24];
        words[0] = 0xe28f_0001; // add r0, pc, #1
        words[1] = 0xe12f_ff10; // bx r0: Thumb from 0x08000008
        words[2] = 0xf801_f000; // bl 0x0800000e
        words[3] = 0x4770_e7fe; // b .; bx lr
        let mut rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        rom[0x41..0x45].copy_from_slice(&script.to_le_bytes());
        let l = lift(&rom, "t", &Holes::parse("").unwrap());
        let (_, fns) = l
            .files
            .iter()
            .find(|(_, t)| t.contains("pub static FNS:"))
            .unwrap();
        fns.contains("(0x0800000f, ")
    };
    assert!(in_fns(0x0800_000f));
    assert!(!in_fns(0x0800_0011));
}

#[test]
fn named_rom_read_needs_the_arrays_scale_and_extent() {
    let print = |shift: u32, mask: u32, named: bool| {
        let mut words = [0u32; 24];
        words[0] = 0xe59f_2010; // ldr r2, [pc, #16]
        words[1] = 0xe201_1000 | mask; // and r1, r1, #mask
        words[2] = 0xe792_0001 | shift << 7; // ldr r0, [r2, r1, lsl #shift]
        words[3] = 0xe583_0000; // str r0, [r3]
        words[4] = 0xe583_2004; // str r2, [r3, #4] (the table's address)
        words[5] = 0xeaff_fffe; // b .
        words[6] = 0x0800_0020;
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let sha = crate::names::sha1_hex(&rom);
        let map = format!(
            "[map]\nrom_sha1 = \"{sha}\"\n[data]\n0x08000020 = {{ name = \"gMasks\", size = 16, type = \"const u32 [4]\" }}\n"
        );
        let names = crate::names::SourceMap::from_texts(&sha, &[&map]).unwrap();
        let mut h = Holes::parse("").unwrap();
        if named {
            h.names = names.data_sizes();
        }
        h.fields = Some(std::sync::Arc::new(fields::Maps {
            types: names.typed.clone(),
            ..Default::default()
        }));
        let l = lift(&rom, "t", &h);
        l.files.iter().map(|(_, t)| t.as_str()).collect::<String>()
    };
    let t = print(2, 3, true);
    let reset = &t[t.find("pub fn f_08000000(").unwrap()..];
    let reset = &reset[..reset.find("\n}\n").unwrap()];
    assert!(
        reset.contains("rom_tables::gMasks[") && !reset.contains("0x8000020"),
        "{reset}"
    );
    assert!(reset.contains("gMasks /* 0x08000020 */"), "{reset}");
    assert!(t.contains("pub const gMasks: u32 = 0x08000020;"));
    assert!(t.contains("pub static gMasks: super::RomTable<u32, 4>"));
    assert!(!t.contains("gMasks_"));
    for t in [print(1, 3, true), print(2, 7, true), print(2, 3, false)] {
        assert!(t.contains("ROM_08000020[rix(") && !t.contains("gMasks["));
    }
}

/// A shift pair prints as a cast, and an `and` with a register a block
/// before set to 0xff as `as u8` (native/lift-narrowing-casts).
#[test]
fn narrowing_idioms_print_as_casts() {
    let mut words = [0xE1A0_0000u32; 0x10];
    words[0] = 0xE1A0_0C01; // mov r0, r1, lsl #24
    words[1] = 0xE1A0_0C40; // mov r0, r0, asr #24
    words[2] = 0xE581_0000; // str r0, [r1]
    words[3] = 0xE3A0_20FF; // mov r2, #0xff
    words[4] = 0xEAFF_FFFF; // b 0x08000014
    words[5] = 0xE001_3002; // and r3, r1, r2
    words[6] = 0xE581_3000; // str r3, [r1]
    words[7] = 0xEAFF_FFFE; // b .
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let l = lift(&rom, "t", &Holes::parse("").unwrap());
    let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
    let reset = &text[text.find("pub fn f_08000000(").expect("the reset")..];
    let reset = &reset[..reset.find("\n}\n").unwrap()];
    assert!(reset.contains(" as i8 as u32"), "{reset}");
    assert!(reset.contains(" as u8 as u32"), "{reset}");
    assert!(!reset.contains("prim::shift"), "{reset}");
    assert_eq!(l.metrics.get("shift_pairs_left"), Some(0));
    assert_eq!(l.metrics.get("narrowing_casts"), Some(2));
    assert!(
        l.report
            .contains("0 of the guest's 1 shift pairs still printed"),
        "{}",
        l.report
    );
}

/// The reset of [`a_loop_lifts_as_a_rust_loop`], then `words` from
/// 0x0800000c, lifted with `holes`: its text and metrics.
fn countdown(after: &[u32], holes: &Holes) -> (String, Metrics) {
    let mut words = [0xE1A0_0000u32; 0x10];
    words[0] = 0xE3A0_000A; // mov r0, #10
    words[1] = 0xE250_0001; // subs r0, r0, #1
    words[2] = 0x1AFF_FFFD; // bne 0x08000004
    words[3..3 + after.len()].copy_from_slice(after);
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let l = lift(&rom, "t", holes);
    let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
    let reset = &text[text.find("pub fn f_08000000(").expect("the reset")..];
    (reset[..reset.find("\n}\n").unwrap()].to_string(), l.metrics)
}

/// A reset passing `f` (0x08000010) a pointer to 0x08000080, which
/// loops `for (i = 0; i < gCount; i++) cb(store)` (`gCount` the byte
/// at 0x03000070) calling it each round; 0x08000080 stores a byte to
/// `store`. `f`'s text.
fn calls_through_a_pointer_in_a_round(store: u32) -> String {
    let mut words = [0xE1A0_0000u32; 0x28];
    words[0] = 0xE59F_0004; // ldr r0, [pc, #4]: the word at 0x0c
    words[1] = 0xEB00_0001; // bl 0x08000010
    words[2] = 0xEAFF_FFFE; // b .
    words[3] = 0x0800_0080;
    words[4] = 0xE92D_4070; // push {r4, r5, r6, lr}
    words[5] = 0xE1A0_6000; // mov r6, r0
    words[6] = 0xE59F_5030; // ldr r5, [pc, #0x30]: the word at 0x50
    words[7] = 0xE5D5_1000; // ldrb r1, [r5]
    words[8] = 0xE351_0000; // cmp r1, #0
    words[9] = 0xDA00_0006; // ble 0x08000044
    words[10] = 0xE3A0_4000; // mov r4, #0
    words[11] = 0xE1A0_E00F; // mov lr, pc
    words[12] = 0xE12F_FF16; // bx r6
    words[13] = 0xE284_4001; // add r4, r4, #1
    words[14] = 0xE5D5_1000; // ldrb r1, [r5]
    words[15] = 0xE154_0001; // cmp r4, r1
    words[16] = 0xBAFF_FFF9; // blt 0x0800002c
    words[17] = 0xE8BD_8070; // pop {r4, r5, r6, pc}
    words[20] = 0x0300_0070;
    words[32] = 0xE59F_1008; // ldr r1, [pc, #8]: the word at 0x90
    words[33] = 0xE5C1_0000; // strb r0, [r1]
    words[34] = 0xE12F_FF1E; // bx lr
    words[36] = store;
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let l = lift(&rom, "t", &Holes::parse("").unwrap());
    let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
    let f = text
        .find("pub fn x_08000010(")
        .or_else(|| text.find("pub fn f_08000010("))
        .map(|i| &text[i..])
        .expect("f");
    f[..f.find("\n}\n").unwrap()].to_string()
}

/// A round's call through a pointer whose callee set is complete
/// stores what its callees do (unit
/// `native/lift-for-ram-bounds-games`): to the bound's byte, the loop
/// stays a `loop`; elsewhere, a `for` to the loaded bound.
#[test]
fn a_round_calling_through_a_pointer_stores_its_callees_writes() {
    let other = calls_through_a_pointer_in_a_round(0x0300_0080);
    assert!(other.contains("    for r4 in "), "{other}");
    let bound = calls_through_a_pointer_in_a_round(0x0300_0070);
    assert!(!bound.contains("for "), "{bound}");
    assert!(bound.contains("    loop {"), "{bound}");
}

/// A reset calling `f` (0x08000010), `TrySelectRibbonUp`'s shape: it
/// keeps an 8-byte frame and returns 0 when r0 <= 8 or, past 24, r1 is
/// 0; otherwise both other paths share a byte store and return 1. The
/// two `return 0` paths share `mov r0, #0`, which falls into the
/// epilogue (`add sp`, `pop`; with `store`, `strb r0, [r3]` first).
/// `f`'s text.
fn early_return(store: bool) -> String {
    let mut words = [0xE1A0_0000u32; 0x20];
    words[0] = 0xEB00_0002; // bl 0x08000010
    words[1] = 0xEAFF_FFFE; // b .
    words[4] = 0xE92D_4010; // push {r4, lr}
    words[5] = 0xE24D_D008; // sub sp, sp, #8
    words[6] = 0xE350_0018; // cmp r0, #24
    words[7] = 0x8A00_0003; // bhi 0x08000030
    words[8] = 0xE350_0008; // cmp r0, #8
    words[9] = 0x9A00_0008; // bls 0x0800004c
    words[10] = 0xE240_1009; // sub r1, r0, #9
    words[11] = 0xEA00_0003; // b 0x08000040
    words[12] = 0xE351_0000; // cmp r1, #0
    words[13] = 0x0A00_0004; // beq 0x0800004c
    words[14] = 0xE28D_0004; // add r0, sp, #4
    words[15] = 0xEB00_0007; // bl 0x08000060
    words[16] = 0xE5C2_1000; // strb r1, [r2]
    words[17] = 0xE3A0_0001; // mov r0, #1
    words[18] = 0xEA00_0000; // b 0x08000050
    words[19] = 0xE3A0_0000; // mov r0, #0
    let tail: &[u32] = if store {
        &[0xE5C3_0000, 0xE28D_D008, 0xE8BD_8010] // strb r0, [r3]; add sp, sp, #8; pop {r4, pc}
    } else {
        &[0xE28D_D008, 0xE8BD_8010] // add sp, sp, #8; pop {r4, pc}
    };
    words[20..20 + tail.len()].copy_from_slice(tail);
    words[24] = 0xE5C0_1000; // strb r1, [r0]
    words[25] = 0xE12F_FF1E; // bx lr
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let l = lift(&rom, "t", &Holes::parse("").unwrap());
    let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
    let f = text
        .find("pub fn x_08000010(")
        .or_else(|| text.find("pub fn f_08000010("))
        .map(|i| &text[i..])
        .expect("f");
    f[..f.find("\n}\n").unwrap()].to_string()
}

#[test]
fn a_short_circuit_read_is_only_on_the_second_path() {
    let words = [
        0xeb00_0000u32, // bl f
        0xeaff_fffe,    // b .
        0xe350_0000,    // f: cmp r0, #0
        0x0a00_0003,    // beq set
        0xe5d1_2000,    // ldrb r2, [r1]
        0xe352_0000,    // cmp r2, #0
        0x0a00_0002,    // beq done
        0xeaff_ffff,    // b set
        0xe3a0_0004,    // set: mov r0, #4
        0xeaff_ffff,    // b done
        0xe5c3_0000,    // done: strb r0, [r3]
        0xe12f_ff1e,    // bx lr
    ];
    let rom: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let l = lift(&rom, "t", &Holes::parse("").unwrap());
    let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
    let f = text
        .split("pub fn f_08000008(")
        .nth(1)
        .unwrap()
        .split("\n}")
        .next()
        .unwrap();
    assert_eq!(f.matches("ld8(").count(), 1, "{f}");
    assert_eq!(f.matches("st8(").count(), 1, "{f}");
    assert!(f.contains("&&") && !f.contains("break 'b"), "{f}");
    assert!(f.find("&&") < f.find("ld8("), "{f}");
}

/// A break to a tail that only returns is that tail, an early return
/// at the decision; a tail that stores first stays one labelled
/// block's code, the store printed once after it (the stack
/// restoration a tail may also hold is
/// `joins::tests::a_stack_restoring_tail_is_a_return`'s).
#[test]
fn a_break_to_the_epilogue_is_an_early_return() {
    let f = early_return(false);
    assert!(!f.contains("break 'b4;"), "{f}");
    assert!(!f.contains("'b4: {"), "{f}");
    let ret0 = f.find("r0 = 0x0u32;\n").expect("the return 0") + 13;
    assert!(f[ret0..].trim_start().starts_with("return r0;"), "{f}");
    let f = early_return(true);
    assert!(f.contains("'b4: {"), "{f}");
    assert!(f.contains("break 'b4;"), "{f}");
    assert_eq!(f.matches("st8(g, r3, r0);").count(), 1, "{f}");
}

/// A reset that counts r0 down from 10 in a loop and then spins
/// prints from its structuring plan: an unlabelled loop and no `match b`,
/// the countdown a `for` over its range (`native/lift-for-loops`), its
/// step left out; with `--no-for-loops`, a `loop`.
#[test]
fn a_loop_lifts_as_a_rust_loop() {
    const SPIN: u32 = 0xEAFF_FFFE; // b .
    let (reset, m) = countdown(&[SPIN], &Holes::parse("").unwrap());
    assert!(
        reset.contains("    for r0 in (1_u32..=10).rev() {"),
        "{reset}"
    );
    let body = &reset[reset.find("for r0 in ").unwrap()..];
    assert!(!body.contains("continue '"), "{reset}");
    assert!(body.contains("hw::idle(g)?;\n"), "{reset}");
    assert!(!body.contains("r0 = "), "the step is left out: {reset}");
    assert!(!reset.contains("match b"), "{reset}");
    assert_eq!(m.get("functions_in_match"), Some(0));
    assert_eq!(m.get("blocks_structured_pct"), Some(100));
    assert_eq!(m.get("loops_for"), Some(1));
    let old = Holes {
        no_for_loops: true,
        ..Holes::parse("").unwrap()
    };
    let (reset, m) = countdown(&[SPIN], &old);
    assert!(reset.contains("    loop {"), "{reset}");
    assert_eq!(m.get("loops_for"), Some(0));
}

/// A pool word pointing at text the map's `[text]` decodes gets the
/// mod view's note above the statement that uses it (unit
/// `native/lift-text`); `lines` leaves the comment out, and without
/// the map the text is the same but for it.
#[test]
fn a_constant_pointing_at_text_gets_its_text_as_a_comment() {
    let mut words = [0xE1A0_0000u32; 0x10];
    words[0] = 0xE59F_0010; // ldr r0, =0x08000020
    words[1] = 0xE3A0_1403; // mov r1, #0x03000000
    words[2] = 0xE581_0000; // str r0, [r1]
    words[3] = 0xEAFF_FFFE; // b .
    words[6] = 0x0800_0020;
    let mut rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    rom.truncate(0x20);
    rom.extend(b"HI THERE\xff\0\0\0");
    let sha = crate::names::sha1_hex(&rom);
    let chars: Vec<String> = "HI TER"
        .chars()
        .map(|c| format!("{{ bytes = \"{:02X}\", char = \"{c}\" }}", c as u32))
        .collect();
    let map = format!(
        "[map]\nrom_sha1 = \"{sha}\"\n[data]\n0x08000020 = {{ name = \"sHello\", size = 9 }}\n\
             [text]\nchars = [{}]\n",
        chars.join(", ")
    );
    let names = crate::names::SourceMap::from_texts(&sha, &[&map]).unwrap();
    assert!(names.text.is_some());
    let with = Holes {
        text: Some(std::sync::Arc::new(names)),
        ..Holes::parse("").unwrap()
    };
    // The code's files, and src/text.rs (native/lift-text-editable).
    let text = |h: &Holes| {
        let l = lift(&rom, "t", h);
        let t: String = l
            .files
            .iter()
            .filter(|(p, _)| p != "text.rs")
            .map(|(_, t)| t.as_str())
            .collect();
        let statics = l
            .files
            .iter()
            .find(|(p, _)| p == "text.rs")
            .unwrap()
            .1
            .clone();
        (t, l.metrics, statics)
    };
    let (t, m, statics) = text(&with);
    let (plain, pm, none) = text(&Holes::parse("").unwrap());
    // The string is a static an edit changes; the constant reads it
    // where it is, so it may not grow.
    assert!(
            statics.contains("pub static TEXT_08000020: Text = Text { at: 0x08000020, slot: 9, grow: false, refs: &[0x18], s: \"HI THERE\" };"),
            "{statics}"
        );
    assert!(none.contains("pub static TEXTS: &[&Text] = &[];"), "{none}");
    assert_eq!(
        (m.get("text_statics"), pm.get("text_statics")),
        (Some(1), Some(0))
    );
    let note = format!("{TEXT_NOTE}sHello: \"HI THERE\"");
    let at = t.find(&note).unwrap_or_else(|| panic!("{note} in {t}"));
    let next = t[at..].lines().nth(1).unwrap();
    assert!(next.contains("0x8000020"), "{next}");
    // The note's line, at whatever depth it sits, is all that differs.
    let without: String = t
        .split_inclusive('\n')
        .filter(|l| l.trim() != note)
        .collect();
    assert_eq!(without, plain);
    assert_eq!(m.get("text_notes"), Some(1));
    assert_eq!(pm.get("text_notes"), Some(0));
    assert_eq!(m.get("lines"), pm.get("lines"));
}

/// A register local takes its DWARF variable's name where every
/// access of the register is in the variable's range, and the
/// parameter its prototype's name where its local is never written
/// (unit `native/lift-local-names`); a range that misses an access
/// leaves a comment where it starts, which `lines` leaves out.
#[test]
fn register_locals_take_their_dwarf_names_where_liveness_agrees() {
    let mut words = [0xE1A0_0000u32; 0x10];
    words[0] = 0xE3A0_0003; // mov r0, #3
    words[1] = 0xEB00_0001; // bl 0x08000010
    words[2] = 0xEAFF_FFFE; // b .
    words[4] = 0xE1A0_2000; // count: mov r2, r0
    words[5] = 0xE252_2001; // subs r2, r2, #1
    words[6] = 0x1AFF_FFFD; // bne 0x08000014
    words[7] = 0xE3A0_1403; // mov r1, #0x03000000
    words[8] = 0xE581_2000; // str r2, [r1]
    words[9] = 0xE12F_FF1E; // bx lr
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let sha = crate::names::sha1_hex(&rom);
    let lifted = |from: u32| {
        let map = format!(
            "[map]\nrom_sha1 = \"{sha}\"\n[functions]\n\
                 0x08000010 = {{ name = \"count\", size = 24, proto = \"void count(u32 k)\" }}\n\
                 [locals]\n0x08000010 = [\n  {{ name = \"left\", reg = 2, from = {from:#010x}, to = 0x08000028, type = \"u32\" }},\n]\n"
        );
        let names = crate::names::SourceMap::from_texts(&sha, &[&map]).unwrap();
        let h = Holes {
            dwarf: Some(std::sync::Arc::new(names)),
            ..Holes::parse("").unwrap()
        };
        let l = lift(&rom, "t", &h);
        let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
        let f = &text[text.find("pub fn f_08000010(").expect("count")..];
        (f[..f.find("\n}\n").unwrap()].to_string(), l.metrics)
    };
    let (f, m) = lifted(0x0800_0010);
    assert!(f.contains("left") && !f.contains("r2"), "{f}");
    assert!(f.contains("k: u32") && !f.contains("r0"), "{f}");
    assert_eq!(
        (m.get("locals_named"), m.get("locals_noted")),
        (Some(2), Some(0))
    );
    // The range starts after the first write: a comment, not a name.
    let (f, m) = lifted(0x0800_0014);
    assert!(f.contains("r2") && !f.contains("let mut left"), "{f}");
    // A read of r2 where its block starts takes the variable's name
    // (native/lift-let-names).
    assert!(f.contains("let left: u32 = r2;"), "{f}");
    assert!(
        f.contains(&format!("{}r2: left", local_names::LOCAL_NOTE)),
        "{f}"
    );
    assert_eq!(
        (m.get("locals_named"), m.get("locals_noted")),
        (Some(1), Some(1))
    );
    let (_, plain) = {
        let l = lift(&rom, "t", &Holes::parse("").unwrap());
        (l.files, l.metrics)
    };
    assert_eq!(m.get("lines"), plain.get("lines"));
    assert_eq!(plain.get("locals_named"), None);
}

/// Each source line's first instruction gets the line table's `//
/// file:line` above its statement (unit `native/lift-line-comments`):
/// a row repeating the line before it prints nothing, a row with no
/// file takes its function's; `lines` leaves the comments out, and
/// without the table the text is the same but for them.
#[test]
fn a_source_line_prints_as_a_comment_above_its_statement() {
    let words = [
        0xE3A0_0005u32, // mov r0, #5
        0xE3A0_1403,    // mov r1, #0x03000000
        0xE581_0000,    // str r0, [r1]
        0xE3A0_0006,    // mov r0, #6
        0xE581_0004,    // str r0, [r1, #4]
        0xEAFF_FFFE,    // b .
    ];
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let sha = crate::names::sha1_hex(&rom);
    let map = format!(
        "[map]\nrom_sha1 = \"{sha}\"\n[functions]\n\
             0x08000000 = {{ name = \"start\", size = 24, src = \"c/t.c\" }}\n\
             [lines]\n0x08000000 = 3\n0x08000004 = 3\n0x0800000c = \"c/u.h:4\"\n"
    );
    let names = crate::names::SourceMap::from_texts(&sha, &[&map]).unwrap();
    let starts = line_starts(&names);
    assert_eq!(
        starts.into_iter().collect::<Vec<_>>(),
        [
            (0x0800_0000, "c/t.c:3".to_string()),
            (0x0800_000c, "c/u.h:4".to_string())
        ]
    );
    let with = Holes {
        lines: line_starts(&names),
        ..Holes::parse("").unwrap()
    };
    let text = |h: &Holes| {
        let l = lift(&rom, "t", h);
        let t: String = l
            .files
            .iter()
            .filter(|(p, _)| p != "text.rs")
            .map(|(_, t)| t.as_str())
            .collect();
        (t, l.metrics)
    };
    let (t, m) = text(&with);
    let (plain, pm) = text(&Holes::parse("").unwrap());
    for (note, stored) in [("// c/t.c:3", "= 5;"), ("// c/u.h:4", "= 6;")] {
        let at = t.find(note).unwrap_or_else(|| panic!("{note} in {t}"));
        let next = t[at..].lines().nth(1).unwrap();
        assert!(next.contains(stored), "{note} then {next}");
    }
    let stripped: String = t
        .lines()
        .filter(|l| !is_line_note(l))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(stripped, plain);
    assert_eq!(m.get("line_notes"), Some(2));
    assert_eq!(pm.get("line_notes"), Some(0));
    assert_eq!(m.get("lines"), pm.get("lines"));
    assert!(!is_line_note("// sp+8: x") && !is_line_note("// r4: keyInput"));
}

/// A source line's comment with nothing under it goes
/// (readable/lift-empty-source-comments): the earlier of two in a row,
/// one above a block's `}` (a block marker between is nothing); one
/// above a statement, or a text note, stays.
#[test]
fn a_source_line_comment_with_no_statement_under_it_goes() {
    let t = "fn f() {\n    // c/t.c:3\n    // c/t.c:4\n    let a = 1;\n    if a {\n        \
                 // c/t.c:5\n        g(a);\n        // c/t.c:6\n    } else {\n        \
                 // c/t.c:8\n        pc(0x08000010);\n    }\n    // c/t.c:9\n    \
                 // text: x: \"y\"\n    h(x);\n}\n";
    let want = "fn f() {\n    // c/t.c:4\n    let a = 1;\n    if a {\n        \
                    // c/t.c:5\n        g(a);\n    } else {\n        pc(0x08000010);\n    }\n    \
                    // c/t.c:9\n    // text: x: \"y\"\n    h(x);\n}\n";
    assert_eq!(drop_bare_notes(t), want);
}

/// A countdown whose register a block after the loop reads stays a
/// `loop`: the `for` binding would hide its last value.
#[test]
fn a_counter_read_after_its_loop_stays_a_loop() {
    let after = [
        0xEAFF_FFFF, // b 0x08000010, a block of its own
        0xE3A0_1403, // mov r1, #0x03000000
        0xE581_0000, // str r0, [r1]
        0xEAFF_FFFE, // b .
    ];
    let (reset, m) = countdown(&after, &Holes::parse("").unwrap());
    assert!(reset.contains("    loop {"), "{reset}");
    assert_eq!(m.get("loops_for"), Some(0));
}

/// A value read from r0 and used once prints inside its use, but not
/// past a write of r0 between them: there it stays a `let`.
#[test]
fn a_single_use_value_prints_inside_its_use_unless_a_write_comes_between() {
    let mut words = [0xE1A0_0000u32; 0x10];
    words[0] = 0xE280_1001; // add r1, r0, #1
    words[1] = 0xE3A0_0000; // mov r0, #0
    words[2] = 0xE3A0_2403; // mov r2, #0x03000000
    words[3] = 0xE582_1000; // str r1, [r2]
    words[4] = 0xE3A0_1000; // mov r1, #0
    words[5] = 0xEB00_0001; // bl 0x08000020 (reads r0)
    words[6] = 0xEAFF_FFFE; // b .
    words[8] = 0xE280_0001; // add r0, r0, #1
    words[9] = 0xE12F_FF1E; // bx lr
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let print = |holes: &Holes| {
        let l = lift(&rom, "t", holes);
        let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
        let reset = &text[text.find("pub fn f_08000000(").expect("the reset")..];
        (reset[..reset.find("\n}\n").unwrap()].to_string(), l.metrics)
    };
    let (reset, m) = print(&Holes::parse("").unwrap());
    let sum = reset
        .find(": u32 = r0.wrapping_add(0x1);")
        .unwrap_or_else(|| panic!("r0 + 1 a let: {reset}"));
    // r0's new value, only the call reads, is its argument
    // (native/lift-register-locals).
    let write = reset
        .find("(g, r13, 0x0u32)")
        .unwrap_or_else(|| panic!("r0's new value the call's argument: {reset}"));
    assert!(sum < write, "{reset}");
    // Constants print at their use.
    assert!(!reset.contains(": u32 = 0x"), "{reset}");
    let (old, old_m) = print(&Holes {
        keep_temps: true,
        ..Holes::parse("").unwrap()
    });
    assert!(old.contains(": u32 = 0x"), "{old}");
    assert!(m.get("value_lets") < old_m.get("value_lets"));
}

/// `bl 0x08000020`, the start of a function [`jump_into_a_copy`] gives
/// a load and store of the jump's literal.
const BL_SHARER: u32 = 0xEB00_0006;

#[test]
fn code_in_a_copy_only_jumped_into_takes_the_jumpers_registers() {
    const NOP: u32 = 0xE1A0_0000;
    const SET_R4: u32 = 0xE3A0_4402; // mov r4, #0x02000000
    let text = |hs: Vec<Hole>| hs.iter().map(|h| h.to_string()).collect::<Vec<_>>();
    // The jumper sets r4, and no word but the jump's literal holds the
    // copy's address: no pointer call reaches it.
    assert_eq!(
        text(jump_into_a_copy(SET_R4, NOP, false)),
        Vec::<String>::new()
    );
    // A pointer may call it: r4 zeroed.
    let hs = text(jump_into_a_copy(SET_R4, NOP, true));
    assert!(
        hs.iter().any(|h| h.contains("reads r4-r11 at entry: r4")),
        "{hs:?}"
    );
    // The literal stored too (`str r3, [r0]`): the address escapes.
    let hs = text(jump_into_a_copy(SET_R4, 0xE580_3000, false));
    assert!(
        hs.iter().any(|h| h.contains("reads r4-r11 at entry: r4")),
        "{hs:?}"
    );
    // Another function loads the same pool entry and stores it: the
    // literal isn't the jump's alone (the jumper sets r4 just before
    // the jump, so only the pointer call zeroes it).
    let hs = text(jump_into_a_copy(BL_SHARER, SET_R4, false));
    assert!(
        hs.iter().any(|h| h.contains("reads r4-r11 at entry: r4")),
        "{hs:?}"
    );
    // The jumper handing on the r4 it came with takes it from its
    // callers: `a_jump_into_a_copy_passes_what_the_copy_reads`.
}

/// A function at 0x08000010 that jumps into a copy at 0x03000000
/// (`ldr r3, =0x03000000; bx r3`) reading r4 as it came, `bl`ed by
/// the reset after `set` (and through a pointer too, its key a ROM
/// word, where `pointer`): the hard holes.
fn jump_with_callers_regs(set: u32, pointer: bool) -> Vec<String> {
    let mut words = vec![0xE1A0_0000u32; 0x48];
    words[0] = set;
    words[1] = 0xEB00_0001; // bl 0x08000010
    words[2] = 0xEAFF_FFFE; // b .
    words[4] = 0xE59F_3008; // ldr r3, [pc, #8]: the word at 0x20
    words[6] = 0xE12F_FF13; // bx r3
    words[8] = 0x0300_0000;
    words[9] = if pointer { 0x0800_0010 } else { 0 };
    words[0x40] = 0xE594_0000; // ldr r0, [r4]
    words[0x41] = 0xE12F_FF1E; // bx lr
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut holes = Holes::parse(
            "[[copy]]\nsrc = 0x08000100\ndst = 0x03000000\nlen = 8\nroots = [0x03000000]\nwhy = \"t\"\n",
        )
        .unwrap();
    holes.holes_only = true;
    // The ROM never makes its copy, which the patch run would take
    // for code patched to IWRAM's zeroes ([`crate::patches`]).
    holes.patches_ignored = true;
    lift(&rom, "t", &holes)
        .holes
        .iter()
        .map(|h| h.to_string())
        .collect()
}

/// A jump into another context's function passes it every register:
/// the jumper takes what the target reads as it came from its callers,
/// as a tail call's caller does (native/ram-jump-passes-regs).
#[test]
fn a_jump_into_a_copy_passes_what_the_copy_reads() {
    const SET_R4: u32 = 0xE3A0_4402; // mov r4, #0x02000000
    // Its caller sets r4 and calls it directly: no hole.
    assert_eq!(jump_with_callers_regs(SET_R4, false), Vec::<String>::new());
    // A pointer may call it, with r4 zeroed: the read is hard, its.
    let hs = jump_with_callers_regs(SET_R4, true);
    assert!(
        hs.iter().any(|h| h.contains("hard hole in f_08000010")
            && h.contains("reads r4-r11 at entry: r4, which 0x03000000 takes")),
        "{hs:?}"
    );
    assert!(
        !hs.iter().any(|h| h.contains("another code context's")),
        "{hs:?}"
    );
}

/// A ROM whose reset sets r4 (`set`) and calls 0x08000010, which
/// jumps into an IWRAM copy at 0x03000000: `push {lr}; ldr r1, =K;
/// mov lr, pc; bx r1; pop {pc}`, K = 0x08000030 the ROM's `ldr r0,
/// [r4]; bx lr`, which reads r4 as it came. `takes`: whether the
/// holes file names the copy's call (at 0x0300000c) as reaching K.
/// The holes, and the copy's text.
fn copy_calls_rom_taker(set: u32, takes: bool) -> (Vec<String>, String) {
    let mut words = vec![0xE1A0_0000u32; 0x48];
    words[0] = set;
    words[1] = 0xEB00_0001; // bl 0x08000010
    words[2] = 0xEAFF_FFFE; // b .
    words[4] = 0xE59F_3008; // ldr r3, [pc, #8]: the word at 0x20
    words[6] = 0xE12F_FF13; // bx r3
    words[8] = 0x0300_0000;
    words[12] = 0xE594_0000; // 0x08000030: ldr r0, [r4]
    words[13] = 0xE12F_FF1E; // bx lr
    words[0x40] = 0xE52D_E004; // 0x03000000: push {lr}
    words[0x41] = 0xE59F_1008; // ldr r1, [pc, #8]: the word at 0x03000014
    words[0x42] = 0xE1A0_E00F; // mov lr, pc
    words[0x43] = 0xE12F_FF11; // bx r1
    words[0x44] = 0xE49D_F004; // pop {pc}
    words[0x45] = 0x0800_0030;
    let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut file = String::from(
        "[[copy]]\nsrc = 0x08000100\ndst = 0x03000000\nlen = 0x18\nroots = [0x03000000]\nwhy = \"t\"\n\
             [[roots]]\nkeys = [0x08000030]\nwhy = \"t\"\n",
    );
    if takes {
        file.push_str("[[takes]]\nentry = 0x08000030\nsites = [0x0300000c]\nwhy = \"t\"\n");
    }
    // The ROM never makes its copy ([`jump_into_a_copy`]).
    let holes = Holes {
        patches_ignored: true,
        ..Holes::parse(&file).unwrap()
    };
    let l = lift(&rom, "t", &holes);
    let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
    let copy = text
        .find("pub fn x_03000000(")
        .or_else(|| text.find("pub fn f_03000000("))
        .map(|i| &text[i..])
        .map(|t| t[..t.find("\n}\n").unwrap()].to_string())
        .expect("the copy");
    (l.holes.iter().map(|h| h.to_string()).collect(), copy)
}

/// A `[[takes]]` site in one code context, an IWRAM copy, reaching a
/// taker in another, the ROM, passes its registers: the copy takes
/// them in turn from its jumper, which takes them from the reset,
/// which sets them (native/lift-takes-across-copies).
#[test]
fn a_takes_site_passes_into_another_context() {
    const SET_R4: u32 = 0xE3A0_4402; // mov r4, #0x02000000
    let (hs, copy) = copy_calls_rom_taker(SET_R4, true);
    assert_eq!(hs, Vec::<String>::new());
    assert!(
        copy.contains("x_08000030(g, Regs { r: [r0, r1, r2, r3, r4,"),
        "{copy}"
    );
    // Unnamed, the pointer call zeroes r4: a hole.
    let (hs, _) = copy_calls_rom_taker(SET_R4, false);
    assert!(!hs.is_empty(), "{hs:?}");
}

#[test]
fn each_function_keeps_only_the_entries_something_calls() {
    let e = |k: u32, shaped: bool| Entries {
        adapter: if shaped {
            format!("pub fn a_{k:08x}() {{ f_{k:08x}() }}\n")
        } else {
            String::new()
        },
        keep_x: format!("pub fn f_{k:08x}() {{ x_{k:08x}() }}\npub fn x_{k:08x}() {{\n"),
        no_x: format!("pub fn f_{k:08x}() {{\n"),
        taker: false,
    };
    // 1 falls into 2; 3 is reached by a pointer; 4 is called by name
    // by a stand-in (5); 6 has a name.
    let entries: BTreeMap<u32, Entries> = [1, 2, 3, 4, 6]
        .map(|k| (k, e(k, true)))
        .into_iter()
        .collect();
    let mut out: Vec<(u32, String)> = [1, 2, 3, 4, 6]
        .map(|k| {
            let body = if k == 1 {
                "    x_00000002()\n}\n"
            } else {
                "}\n"
            };
            (k, format!("{}{body}", entries[&k].all()))
        })
        .into_iter()
        .collect();
    out.push((5, "pub fn f_00000005() { a_00000004() }\n".into()));
    let reach = BTreeSet::from([3]);
    let named = BTreeMap::from([(6, "named".to_string())]);
    let extra = one_entry(&mut out, &entries, &reach, &named);
    let text = |k: u32| out.iter().find(|(o, _)| *o == k).unwrap().1.clone();
    assert_eq!(text(1), "pub fn f_00000001() {\n    x_00000002()\n}\n");
    assert_eq!(text(2), format!("{}}}\n", entries[&2].keep_x));
    assert_eq!(
        text(3),
        format!("{}{}}}\n", entries[&3].adapter, entries[&3].no_x)
    );
    assert_eq!(
        text(4),
        format!("{}{}}}\n", entries[&4].adapter, entries[&4].no_x)
    );
    assert_eq!(text(6), format!("{}}}\n", entries[&6].keep_x));
    assert_eq!(extra, 4);
}

#[test]
fn a_function_exits_through_a_wait_or_a_callee_that_can() {
    let out = vec![
        (
            1,
            "r0 = f_00000002(g, r13, x(1))?; f_00000003(g)?;".to_string(),
        ),
        (2, "bank_sp(g, r13); hw::idle(g)?;".to_string()),
        (3, "r0 = f_00000004(g, r13)?;".to_string()),
        (4, "Ok(r0)".to_string()),
        // A tail call of one that can exit, and one that sets lr.
        (5, "return f_00000002(g, r13);".to_string()),
        (6, "r0 = { g.lr = r14; f_00000004(g, r13) }?;".to_string()),
        // A stand-in, and a call through an adapter.
        (7, "f_00000004(g, sp, a)".to_string()),
        (8, "a_00000004(g, sp, a)?;".to_string()),
        // A tail call through a pointer, and of one that can't exit.
        (
            9,
            "return call_fn(g, r0, r13, [r0, r1, r2, r3]);".to_string(),
        ),
        (10, "return f_00000004(g, r13);".to_string()),
    ];
    // 2 waits, 1 and 5 call it; 7 is forced, 8 calls an adapter, 9
    // returns `call_fn`'s `Result`.
    assert_eq!(
        cannot_exit(&out, &BTreeSet::from([7])),
        BTreeSet::from([3, 4, 6, 10])
    );
}

#[test]
fn a_function_that_cannot_exit_returns_its_value() {
    let mut out = vec![
            (
                1,
                "pub fn f_00000001(g: &mut Game, r13: u32) -> Result<(u32, u32), Exit> {\n    \
                 r0 = f_00000002(g, r13)?;\n    return Ok((r0, f(r1)));\n}\n"
                    .to_string(),
            ),
            (
                3,
                "pub fn a_00000003(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> { let [mut r0, mut r1, mut r2, mut r3] = a; r0 = f_00000003(g, sp)?; Ok([r0, r1, r2, r3]) }\n\
                 pub fn f_00000003(g: &mut Game, sp: u32) -> Result<u32, Exit> { x_00000003(g, Regs::call(sp, [0, 0, 0, 0])) }\n\
                 pub fn x_00000003(g: &mut Game, s: Regs) -> Result<u32, Exit> {\n    \
                 hw::idle(g)?; r0 = { g.lr = r14; f_00000001(g, r13) }?;\n    return f_00000002(g, r13);\n}\n"
                    .to_string(),
            ),
            (7, "    f_00000001(g, sp, a)?;\n    f_00000002(g, sp, a)\n".to_string()),
        ];
    no_result(&mut out, &BTreeSet::from([1, 2]));
    assert_eq!(
        out[0].1,
        "pub fn f_00000001(g: &mut Game, r13: u32) -> (u32, u32) {\n    \
             r0 = f_00000002(g, r13);\n    return (r0, f(r1));\n}\n"
    );
    assert!(out[1].1.contains("r0 = f_00000003(g, sp)?; Ok("));
    assert!(out[1].1.contains("-> Result<u32, Exit> { x_00000003"));
    assert!(
        out[1]
            .1
            .contains("r0 = { g.lr = r14; f_00000001(g, r13) };")
    );
    assert!(out[1].1.contains("return Ok(f_00000002(g, r13));"));
    assert_eq!(
        out[2].1,
        "    f_00000001(g, sp, a);\n    Ok(f_00000002(g, sp, a))\n"
    );
    assert!(!returns_result(&out[0].1, 1));
    assert!(returns_result(&out[1].1, 3));
}

#[test]
fn dense_ids_go_to_functions_every_read_address_of_which_is_proven() {
    // A's two words and C's word and constant are proven; B's word
    // isn't, so its constant stays a key too; A's unread word at 0x10
    // stays a key and stops nothing.
    let (a, b, c) = (0x0800_0101u32, 0x0800_0201u32, 0x0800_0301u32);
    let rom: Vec<u8> = [a, a, b, c, a]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    let mut flow = fnref::Flow {
        read: [0x0800_0000, 0x0800_0004, 0x0800_0008, 0x0800_000c].into(),
        ..Default::default()
    };
    flow.holes.insert(
        fnref::Origin::Word(0x0800_0008),
        (0x0800_0100, fnref::Why::Arithmetic),
    );
    flow.consts.insert(fnref::Origin::Code(0x0800_0101, 3), c);
    flow.consts.insert(fnref::Origin::Code(0x0800_0201, 1), b);
    let words = (0..5u32)
        .map(|i| (0x0800_0000 + 4 * i, ([a, a, b, c, a][i as usize], false)))
        .collect();
    let none = BTreeSet::new();
    let d = dense_ids(&flow, &words, &none, &[], &rom, &Holes::default());
    assert_eq!(d.ids, [(a, 1), (c, 2)].into());
    assert_eq!(
        d.words,
        [(0x0800_0000, 1), (0x0800_0004, 1), (0x0800_000c, 2)].into()
    );
    assert_eq!(d.at, [((0x0800_0101, 3), 2)].into());
    assert_eq!(d.left, 3);
    // A key a stand-in names stays one; an unsettled flow makes none.
    let mut h = Holes::default();
    h.standins.insert(
        0x0800_0400,
        ("call_fn(g, 0x08000101, sp, a)".into(), "".into()),
    );
    assert_eq!(
        dense_ids(&flow, &words, &none, &[], &rom, &h).ids,
        [(c, 1)].into()
    );
    // So does one a script holds.
    let script = BTreeSet::from([a]);
    let h = Holes::default();
    assert_eq!(
        dense_ids(&flow, &words, &script, &[], &rom, &h).ids,
        [(c, 1)].into()
    );
    flow.unsettled = true;
    assert!(
        dense_ids(&flow, &words, &none, &[], &rom, &Holes::default())
            .ids
            .is_empty()
    );
}

#[test]
fn a_flow_that_did_not_settle_gives_no_callee_sets() {
    let mut flow = fnref::Flow::default();
    flow.sites.insert(
        0x0800_0100,
        fnref::Site {
            callees: [0x0800_0201].into(),
            complete: true,
            tail: false,
            lost: None,
        },
    );
    assert_eq!(complete_sets(&flow).len(), 1);
    flow.unsettled = true;
    assert!(complete_sets(&flow).is_empty());
}

#[test]
fn a_complete_callee_set_passes_what_its_callees_read() {
    let sh = |params, results| Some(Shape { params, results });
    // f reads r0 and gives r0; g reads r1 and gives r0 and r2. The
    // call passes r0, r1, and r2, which f leaves as it came while g
    // changes it; it takes back r0 and r2, and r3 stays the caller's.
    let shapes = |c: u32| match c {
        1 => sh(0b0001, 0b0001),
        2 => sh(0b0010, 0b0101),
        _ => None,
    };
    assert_eq!(site_args(&[1, 2].into(), shapes), (0b0111, 0b0101));
    // Every callee gives r0 back: it isn't passed for that.
    assert_eq!(site_args(&[1].into(), shapes), (0b0001, 0b0001));
    // A four-register callee: all four, both ways.
    assert_eq!(site_args(&[1, 3].into(), shapes), (0xf, 0xf));
    assert_eq!(
        call_fn_text("k", 0b0011, 0b0001),
        "{ let o = call_fn(g, k, r13, [r0, r1, 0, 0])?; r0 = o[0]; }"
    );
    assert_eq!(
        call_fn_text("k", 0xf, 0xf),
        "[r0, r1, r2, r3] = call_fn(g, k, r13, [r0, r1, r2, r3])?;"
    );
    // Nothing back (each callee leaves only its lr in r0).
    assert_eq!(
        call_fn_text("k", 0b0001, 0),
        "{ call_fn(g, k, r13, [r0, 0, 0, 0])?; }"
    );
}

#[test]
fn the_reset_and_installed_irq_handlers_print_their_psr_ops() {
    let p = PsrFns {
        wrappers: BTreeSet::from([0x0300_0c7c, 0x0800_0104]),
    };
    assert_eq!(p.place(RESET), Some(PsrPlace::Boot));
    assert_eq!(p.place(0x0800_0104), Some(PsrPlace::Wrapper));
    assert_eq!(p.place(0x0300_0c7c), Some(PsrPlace::Wrapper));
    // A critical section's elsewhere stays a hole.
    assert_eq!(p.place(0x0800_2728), None);
}

#[test]
fn holes_file_parses_a_standins_proto() {
    let t = "[[standin]]\nentry = 0x0800017d\nwhy = \"w\"\ncode = \"\"\nproto = true\n";
    assert!(
        Holes::parse(t)
            .unwrap()
            .standin_protos
            .contains(&0x0800_017d)
    );
    assert!(Holes::parse(&t.replace("true", "1")).is_err());
}

#[test]
fn holes_file_parses_a_standins_check() {
    let t = "[[standin]]\nentry = 0x0800017d\nwhy = \"w\"\ncode = \"\"\ncheck = { seed = 7, digest = \"00ff\" }\n";
    let h = Holes::parse(t).unwrap();
    assert_eq!(
        h.checks[&0x0800_017d],
        FnCheck {
            seed: 7,
            runs: 2000,
            digest: Some(0xFF)
        }
    );
    assert!(Holes::parse(&t.replace("\"00ff\"", "\"zz\"")).is_err());
    assert!(Holes::parse(&t.replace("seed = 7", "seed = \"7\"")).is_err());
}

#[test]
fn prefix_fn_renames_one_functions_entries() {
    let t = "pub fn f_08000100(g: &mut Game) { x_08000100(g) }\npub fn x_08000100(g: &mut Game) { x_08000100(g); ax_08000100(g); x_081000100; f_08000100(g) }\n";
    assert_eq!(
        prefix_fn(t, 0x0800_0100, "ref_"),
        "pub fn ref_f_08000100(g: &mut Game) { ref_x_08000100(g) }\npub fn ref_x_08000100(g: &mut Game) { ref_x_08000100(g); ax_08000100(g); x_081000100; f_08000100(g) }\n"
    );
}

#[test]
fn holes_file_parses_standins_and_jumps() {
    let h = Holes::parse(
        r#"
[[standin]]
entry = 0x03000000
why = "the IRQ wrapper"
code = '''
pub fn f_03000000() {}
'''

[[jump]]
at = 0x08001234
targets = [0x08001240, 0x08001251]
why = "a table"
"#,
    )
    .unwrap();
    assert_eq!(h.standins[&0x0300_0000].1, "the IRQ wrapper");
    assert!(h.standins[&0x0300_0000].0.contains("f_03000000"));
    assert!(h.lr.is_empty());
    assert_eq!(h.jumps[&0x0800_1234].0, vec![0x0800_1240, 0x0800_1251]);
    let yield_ = "[[standin]]\nentry = 0x080001a1\nwhy = \"a yield\"\ncode = \"\"\nlr = ";
    let h = Holes::parse(&format!("{yield_}true\n")).unwrap();
    assert_eq!(h.lr, BTreeSet::from([0x0800_01a1]));
    assert!(Holes::parse(&format!("{yield_}1\n")).is_err());
    let h = Holes::parse(
            "[[copy]]\nsrc = 0x08000104\ndst = 0x03000c7c\nlen = 0x230\nroots = [0x03000c7c, 0x03000d84]\nwhy = \"seen\"\n",
        )
        .unwrap();
    assert_eq!(
        h.copies_seen,
        vec![SeenCopy {
            src: 0x0800_0104,
            dst: 0x0300_0c7c,
            len: 0x230,
            roots: vec![0x0300_0c7c, 0x0300_0d84],
            why: "seen".into(),
        }]
    );
    assert!(Holes::parse("[[copy]]\nsrc = 0x08000104\nwhy = \"x\"\n").is_err());
    let h =
        Holes::parse("[[stack]]\nstart = 0x0203bee0\nend = 0x0203ffe0\nwhy = \"task stacks\"\n")
            .unwrap();
    assert_eq!(
        h.stacks,
        vec![SeenStack {
            start: 0x0203_bee0,
            end: 0x0203_ffe0,
            why: "task stacks".into(),
        }]
    );
    assert!(Holes::parse("[[stack]]\nstart = 0x10\nend = 0x10\nwhy = \"x\"\n").is_err());
    assert!(Holes::parse("[[stack]]\nstart = 0x10\nwhy = \"x\"\n").is_err());
    // Garbage: RAM the game never reads, inside EWRAM or IWRAM.
    let h = Holes::parse("[[garbage]]\nstart = 0x02020000\nend = 0x02020002\nwhy = \"padding\"\n")
        .unwrap();
    assert_eq!(
        h.garbage,
        vec![SeenGarbage {
            start: 0x0202_0000,
            end: 0x0202_0002,
            why: "padding".into(),
        }]
    );
    assert!(h.stacks.is_empty());
    assert!(
        Holes::parse("[[garbage]]\nstart = 0x08000000\nend = 0x08000002\nwhy = \"x\"\n").is_err()
    );
    assert!(
        Holes::parse("[[garbage]]\nstart = 0x0203fffe\nend = 0x03000002\nwhy = \"x\"\n").is_err()
    );
    assert!(
        Holes::parse("[[garbage]]\nstart = 0x02000002\nend = 0x02000002\nwhy = \"x\"\n").is_err()
    );
    let h = Holes::parse("[[open_bus]]\nat = 0x0803500c\nwhy = \"no room\"\n").unwrap();
    assert_eq!(h.open_bus[&0x0803_500c], "no room");
    assert!(Holes::parse("[[open_bus]]\nwhy = \"x\"\n").is_err());
    let twice = "[[open_bus]]\nat = 0x10\nwhy = \"x\"\n";
    assert!(Holes::parse(&format!("{twice}{twice}")).is_err());
    // Roots: function starts only data reaches, one why for the list.
    let h =
        Holes::parse("[[roots]]\nkeys = [0x080a0b21, 0x080a0c01]\nwhy = \"tilesets\"\n").unwrap();
    assert_eq!(h.roots.len(), 2);
    assert_eq!(h.roots[&0x080a_0c01], "tilesets");
    assert!(Holes::parse("[[roots]]\nkeys = [0x03000001]\nwhy = \"x\"\n").is_err());
    assert!(Holes::parse("[[roots]]\nkeys = [0x08000001, 0x08000001]\nwhy = \"x\"\n").is_err());
    assert!(Holes::parse("[[roots]]\nwhy = \"x\"\n").is_err());
    let h = Holes::parse(
            "[[takes]]\nentry = 0x08000015\nsites = [0x08000006, 0x08000020]\nwhy = \"its caller's r5\"\n",
        )
        .unwrap();
    assert_eq!(h.takes[&0x0800_0015].0, vec![0x0800_0006, 0x0800_0020]);
    assert!(Holes::parse("[[takes]]\nentry = 0x08000015\nwhy = \"no sites\"\n").is_err());
    // No sites: code only jumped into.
    let h =
        Holes::parse("[[takes]]\nentry = 0x08000015\nsites = []\nwhy = \"jumped into\"\n").unwrap();
    assert!(h.takes[&0x0800_0015].0.is_empty());
    assert_eq!(
        taking(0x0800_0015, 0b10_0010, false),
        "x_08000015(g, Regs { r: [r0, r1, r2, r3, 0, r5, 0, 0, 0, r9, 0, 0, 0, r13, RET], f: [false; 4] })"
    );
    assert!(Holes::parse("[[nothing]]\nx = 1\n").is_err());
    assert!(Holes::parse("[[standin]]\nwhy = \"no entry\"\n").is_err());
    // What a stand-in passes sp on to (native/lift-frame-exact-irq-reach).
    let hs = Holes::parse(
        "[[standin]]\nentry = 0x030016c5\nwhy = \"w\"\ncode = \"\"\nsp_to = [0x08057f7d]\n",
    )
    .unwrap();
    assert_eq!(hs.sp_to.get(&0x030016c5), Some(&vec![0x08057f7d]));
    assert!(Holes::parse("[[standin]]\nentry = 1\nwhy = \"w\"\ncode = \"\"\nsp_to = 2\n").is_err());
    assert_eq!(h.skip_fn_flow, None);
    let h = Holes::parse("skip_fn_flow = \"too slow\"\n").unwrap();
    assert_eq!(h.skip_fn_flow.as_deref(), Some("too slow"));
    assert!(Holes::parse("skip_fn_flow = true\n").is_err());
    // The allocators (native/fnref-heap-sites): a list of keys.
    let h = Holes::parse("allocators = [0x08000291, 0x080002ed]\n").unwrap();
    assert_eq!(h.allocators, BTreeSet::from([0x0800_0291, 0x0800_02ed]));
    assert!(Holes::parse("allocators = 3\n").is_err());
}

#[test]
fn pure_ops_print_as_rust() {
    let v = ValueId;
    let expr = |op: &Op| super::expr(op, &super::v, &super::v);
    assert_eq!(expr(&Op::Const(0x1234)), "0x1234u32");
    assert_eq!(
        expr(&Op::Bin(BinOp::Sub, v(1), v(2))),
        "v1.wrapping_sub(v2)"
    );
    assert_eq!(expr(&Op::TestBit { v: v(3), n: 31 }), "(v3 >> 31) & 1 != 0");
    assert_eq!(
        expr(&Op::Shift {
            kind: ShiftType::Asr,
            v: v(4),
            amount: v(5)
        }),
        "prim::shift(ShiftType::Asr, v4, v5, false).0"
    );
}

/// A `for`'s body that still scales its variable, by name or a `let`
/// of it, counts; one that only adds to it or names it as an index
/// doesn't (native/lift-for-index).
#[test]
fn counter_arith_finds_a_scaled_variable() {
    assert!(counter_arith("    let v3: u32 = r4 << 2;\n", 4));
    assert!(counter_arith(
        "    let v1: u32 = r4;\n    x = (v1 << 1).wrapping_add(v1);\n",
        4
    ));
    assert!(counter_arith(
        "    x = 0x64u32.wrapping_mul(r8).wrapping_add(0x20244ec);\n",
        8
    ));
    assert!(!counter_arith(
        "    x = r14 << 2;\n    y = r4.wrapping_add(0x1);\n",
        4
    ));
    assert!(!counter_arith(
        "    g.get(Ref::<[u16; 12]>::new(r6).idx(r4));\n",
        4
    ));
}

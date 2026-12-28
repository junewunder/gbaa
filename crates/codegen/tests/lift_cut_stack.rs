//! A checked cut must load the stack arguments its original lift took by value.

use codegen::native::{FnCheck, Holes, lift};

#[test]
fn checked_cut_loads_stack_arguments_in_order() {
    let mut rom = vec![0u8; 0x100];
    rom[..4].copy_from_slice(&0xea00_002eu32.to_le_bytes()); // b 0x080000c0
    rom[0xc0..0xc4].copy_from_slice(&0xe28f_0001u32.to_le_bytes()); // add r0, pc, #1
    rom[0xc4..0xc8].copy_from_slice(&0xe12f_ff10u32.to_le_bytes()); // bx r0
    let thumb = [
        0xb082u16, // sub sp, #8
        0x9000, 0x9101, // str r0, [sp]; str r1, [sp, #4]
        0xf000, 0xf803, // bl 0x080000d8
        0x9000, 0xb002, 0xe7fe, // str r0, [sp]; add sp, #8; spin
        0x1840, 0x1880, 0x18c0, // add r1, r2 and r3 into r0
        0x9900, 0x1840, // add the fifth argument
        0x9901, 0x1a40, // subtract the sixth
        0x4770, // bx lr
    ];
    for (dst, h) in rom[0xc8..].as_chunks_mut::<2>().0.iter_mut().zip(thumb) {
        dst.copy_from_slice(&h.to_le_bytes());
    }
    let key = 0x0800_00d9;
    let mut holes = Holes::default();
    holes.cut_want.insert(key);
    let original = lift(&rom, "stack", &holes);
    let cut = &original.cut_texts[&key];
    assert!(cut.contains("sa0: u32, sa4: u32"), "{cut}");
    holes.cuts.insert(key, cut.clone());
    holes.fn_check.insert(key, FnCheck::default());
    let checked = lift(&rom, "stack", &holes);
    assert!(checked.holes.is_empty(), "{}", checked.report);
    let adapter = checked
        .files
        .iter()
        .flat_map(|(_, text)| text.lines())
        .find(|line| line.contains("pub fn new_f_080000d9("))
        .unwrap();
    assert!(
        adapter.contains(
            "let stk0: u32 = ld32(g, sp); let stk4: u32 = ld32(g, sp.wrapping_add(0x4));"
        ),
        "{adapter}"
    );
    assert!(
        adapter.contains("cut_f_080000d9(g, sp, r0, r1, r2, r3, stk0, stk4)"),
        "{adapter}"
    );
}

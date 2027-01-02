//! The check on small functions written by hand: what it must let pass, and
//! what it must catch.

use super::*;
use crate::facts::file::Doc;
use crate::game::Game;
use crate::tree::{K, Place, Prog, Root, S, Step, T, X};
use crate::views::{all, check, check_tree, view, whole};

#[derive(Clone, Copy)]
pub(crate) enum I {
    H(u16),
    /// A call of the function so many on.
    Bl(usize),
    /// Its address.
    Word(usize),
}
pub(crate) use I::*;

pub(crate) fn code(h: &[u16]) -> Vec<I> {
    h.iter().map(|&h| H(h)).collect()
}

/// A cartridge of Thumb functions, the first its main. Gives their keys.
fn cartridge(fs: &[Vec<I>]) -> (Game, Vec<u32>) {
    told(fs, |_| String::new())
}

/// The same with facts, which may need the functions' addresses.
pub(crate) fn told(fs: &[Vec<I>], facts: impl Fn(&[u32]) -> String) -> (Game, Vec<u32>) {
    let (g, k) = tried(fs, facts);
    assert_eq!(g.wrong, Vec::<String>::new());
    (g, k)
}

/// The same, where some of the facts may be none.
pub(crate) fn tried(fs: &[Vec<I>], facts: impl Fn(&[u32]) -> String) -> (Game, Vec<u32>) {
    let size = |i: &I| if matches!(i, H(_)) { 2 } else { 4 };
    let mut at = vec![];
    let mut end = 12u32;
    for f in fs {
        at.push(end);
        end = (end + f.iter().map(size).sum::<u32>()).next_multiple_of(4);
    }
    // ldr r0, [pc]; bx r0; .word main
    let mut rom: Vec<u8> = [0xe59f_0000u32, 0xe12f_ff10, 0x0800_000d]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    for (f, &a) in fs.iter().zip(&at) {
        rom.resize(a as usize, 0);
        for i in f {
            match i {
                H(h) => rom.extend(h.to_le_bytes()),
                Word(n) => rom.extend((0x0800_0001 + at[*n]).to_le_bytes()),
                Bl(n) => {
                    let d = at[*n].wrapping_sub(rom.len() as u32 + 4);
                    rom.extend((0xf000 | (d >> 12 & 0x7ff) as u16).to_le_bytes());
                    rom.extend((0xf800 | (d >> 1 & 0x7ff) as u16).to_le_bytes());
                }
            }
        }
    }
    rom.resize(end as usize + 64, 0);
    let at: Vec<u32> = at.iter().map(|a| 0x0800_0000 + a).collect();
    let sha = codegen::names::sha1_hex(&rom);
    let text = facts(&at);
    let mut d = Doc::default();
    let head = format!("[facts]\nformat = 1\nrom_sha1 = \"{sha}\"\n");
    d.add("t.toml", &format!("{head}{text}"), &sha);
    let mut g = Game::of(rom, vec![], d).unwrap();
    g.settle();
    (g, at.iter().map(|a| a | 1).collect())
}

fn values(g: &Game, k: u32) -> Fun {
    crate::lift::values(g, k).unwrap().clone()
}

fn checked(g: &Game, f: &Fun) -> Verdict {
    check(g, f, &mut Mem::new(g.rom), 40, 1, &mut |c, m, i| {
        c.values(m, i)
    })
}

fn agrees(g: &Game, f: &Fun) -> Verdict {
    let v = checked(g, f);
    assert_eq!(v.wrong, None, "{}", f.text(&|_| None));
    assert!(v.runs + v.parts > 30, "{:?}", v.skips);
    v
}

fn caught(g: &Game, f: &Fun, by: &str) {
    let d = checked(g, f).wrong.expect("nothing caught");
    assert!(d.contains(by), "{d}");
}

/// Takes the stores to this stack offset out.
fn without_store(f: &Fun, o: i32) -> Fun {
    let mut f = f.clone();
    let Fun { ops, blocks, .. } = &mut f;
    let to = |e: &V| matches!(ops[*e], Op::Store(_, a, _) if ops[a] == Op::Sp(o));
    let n: usize = blocks.iter().map(|b| b.effs.len()).sum();
    for b in blocks.iter_mut() {
        b.effs.retain(|e| !to(e));
    }
    assert!(blocks.iter().map(|b| b.effs.len()).sum::<usize>() < n);
    f
}

/// main: r0 = 0x02000000, calls the second function, stays.
fn main() -> Vec<I> {
    vec![H(0xb500), H(0x2002), H(0x0600), Bl(1), H(0xe7fe)]
}

/// The fifth argument of a call through a pointer, which only the stack
/// shows.
#[test]
fn a_fifth_argument_not_passed_is_caught() {
    // push {r4, lr}; sub sp, #4; ldr r4, [r0]; r1 = 9; str r1, [sp];
    // r0..r3 = 1..4; bl (bx r4); add sp, #4; pop {r4}; pop {r0}; bx r0
    let mut f = code(&[
        0xb510, 0xb081, 0x6804, 0x2109, 0x9100, 0x2001, 0x2102, 0x2203, 0x2304,
    ]);
    f.push(Bl(2));
    f.extend(code(&[0xb001, 0xbc10, 0xbc01, 0x4700]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4720])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    let mut cut = f.clone();
    for op in &mut cut.ops {
        if let Op::Call(To::Ptr(_), a) = op {
            assert_eq!(a.len(), 5);
            a.pop();
        }
    }
    caught(&g, &cut, "argument 4 isn't passed");
}

/// The second word of a local struct whose address a callee gets.
#[test]
fn a_dropped_word_of_a_local_is_caught() {
    // push {lr}; sub sp, #8; r1 = 1; str r1, [sp]; r1 = 2;
    // str r1, [sp, #4]; mov r0, sp; bl sum; add sp, #8; pop {r0}; bx r0
    let mut f = code(&[0xb500, 0xb082, 0x2101, 0x9100, 0x2102, 0x9101, 0x4668]);
    f.push(Bl(2));
    f.extend(code(&[0xb002, 0xbc01, 0x4700]));
    // sum: ldr r1, [r0]; ldr r2, [r0, #4]; add r1, r2; str r1, [r0]; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x6801, 0x6842, 0x1889, 0x6001, 0x4770])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    // The word is the object's, and isn't written.
    let cut = without_store(&f, -8);
    caught(&g, &cut, "memory at call 0");
    // The object ends before it.
    let mut cut = cut;
    assert_eq!(cut.objs.len(), 1);
    cut.objs[0].size = 4;
    caught(&g, &cut, "the word put at stack[-8]");
}

/// An array of three pairs, which one loop steps through and another reads two
/// neighbours of.
/// `past`: so that it reads one more than there is, which is in the next array,
/// where it puts what it finds.
fn pairs(past: bool) -> (Game, u32) {
    // push {r4, lr}; sub sp, #24; r1 = sp; r2 = 0; l: [r1] = r2;
    // [r1, #4] = r2; r1 += 8; r2 += 1; cmp r2, #2; ble l; r2 = 0;
    // m: r3 = r2 * 8; r1 = [sp + r3]; r0 = [sp + 8 + r3]; r0 -= r1;
    // [0x02000000 + r3] = r0; r2 += 1; cmp r2, #1; ble m; r0 = [sp];
    // add sp, #24; pop {r4}; pop {r1}; bx r1
    let mut f = code(&[
        0xb510, 0xb086, 0x4669, 0x2200, 0x600a, 0x604a, 0x3108, 0x3201, 0x2a02, 0xddf9, 0x2200,
        0x00d3, 0x4668, 0x18c0, 0x6801, 0xac02, 0x18e4, 0x6820, 0x1a40, 0x2102, 0x0609, 0x50c8,
        0x3201, 0x2a01, 0xddf1, 0x9800, 0xb006, 0xbc10, 0xbc02, 0x4708,
    ]);
    if past {
        // sub sp, #48; .. [sp + 24 + r3] = r0; .. cmp r2, #2; ..
        // r0 = [sp + 40]; add sp, #48
        let other = [
            (1, 0xb08c),
            (19, 0xa906),
            (20, 0x46c0),
            (23, 0x2a02),
            (25, 0x980a),
            (26, 0xb00c),
        ];
        other.iter().for_each(|&(n, x)| f[n] = H(x));
    }
    let (g, k) = cartridge(&[main(), f]);
    (g, k[1])
}

/// What a loop steps through isn't over after its first element, where the
/// second has an address of its own; nor where the next array starts, if it
/// goes on into that.
#[test]
fn a_local_goes_on_as_far_as_a_loop() {
    for (past, is) in [(false, (-32, 24)), (true, (-56, 48))] {
        let (g, k) = pairs(past);
        let f = values(&g, k);
        let objs: Vec<(i32, u32)> = f.objs.iter().map(|o| (o.off, o.size)).collect();
        assert_eq!(objs, [is], "{}", f.text(&|_| None));
        fine(&g, k);
    }
}

/// Where a loop goes on from one local into the next, which lies beside it on
/// the stack only.
#[test]
fn a_loop_past_a_local_is_caught() {
    let (g, k) = pairs(false);
    let mut f = values(&g, k);
    let tree = |f: &Fun| {
        let p = crate::tree::program(&g, f).unwrap();
        let mut m = Mem::new(g.rom);
        check_tree(&g, (f, &p), &mut m, 24, 1, &mut |c, m, i| c.tree(m, i)).wrong
    };
    let one = |off, size| crate::value::Obj {
        off,
        size,
        guess: true,
    };
    f.objs = vec![one(-32, 24)];
    assert_eq!(tree(&f), None);
    f.objs = vec![one(-32, 8), one(-24, 16)];
    let d = tree(&f).expect("nothing caught");
    assert!(d.contains("goes outside a local, to stack[-24]"), "{d}");
}

/// An array that a loop enters at its first element starts there, though all
/// that is used of it is by an index, and the next element has an address of
/// its own.
#[test]
fn an_array_starts_where_a_loop_enters_it() {
    // push {r4, lr}; sub sp, #16; r2 = 0; l: r3 = r2 * 4; r3 += sp;
    // [r3] = r2; r2 += 1; cmp r2, #3; ble l; r2 = 0; m: r3 = r2 * 4; r1 = sp;
    // r0 = r1 + r3; r2 += 1; r3 = r2 * 4; r1 += r3; r0 = [r0]; r1 = [r1];
    // r0 -= r1; [0x02000000 + r3] = r0; cmp r2, #2; ble m; add sp, #16;
    // pop {r4}; pop {r1}; bx r1
    let f = code(&[
        0xb510, 0xb084, 0x2200, 0x0093, 0x446b, 0x601a, 0x3201, 0x2a03, 0xddf9, 0x2200, 0x0093,
        0x4669, 0x18c8, 0x3201, 0x0093, 0x18c9, 0x6800, 0x6809, 0x1a40, 0x2102, 0x0609, 0x50c8,
        0x2a02, 0xddf1, 0xb004, 0xbc10, 0xbc02, 0x4708,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    let f = values(&g, k[1]);
    let objs: Vec<(i32, u32)> = f.objs.iter().map(|o| (o.off, o.size)).collect();
    assert_eq!(objs, [(-24, 16)], "{}", f.text(&|_| None));
    fine(&g, k[1]);
}

/// Nor an element before, by a loop that looks whether there is one first.
#[test]
fn an_array_does_not_start_before_what_a_loop_keeps_to() {
    // push {r4, lr}; sub sp, #16; r2 = 0; l: r3 = r2 * 4; r3 += sp;
    // [r3] = r2; r2 += 1; cmp r2, #3; ble l; r2 = 0; r0 = 0; o: r4 = r2;
    // w: cmp r4, #0; ble n; r3 = r4 * 4; r1 = sp; r1 -= 4; r0 = [r1 + r3];
    // r1 += 4; [r1 + r3] = r0; r4 -= 1; b w; n: r2 += 1; cmp r2, #3; ble o;
    // add sp, #16; pop {r4}; pop {r1}; bx r1
    let f = code(&[
        0xb510, 0xb084, 0x2200, 0x0093, 0x446b, 0x601a, 0x3201, 0x2a03, 0xddf9, 0x2200, 0x2000,
        0x1c14, 0x2c00, 0xdd07, 0x00a3, 0x4669, 0x3904, 0x58c8, 0x3104, 0x50c8, 0x3c01, 0xe7f5,
        0x3201, 0x2a03, 0xddf1, 0xb004, 0xbc10, 0xbc02, 0x4708,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    let f = values(&g, k[1]);
    let objs: Vec<(i32, u32)> = f.objs.iter().map(|o| (o.off, o.size)).collect();
    assert_eq!(objs, [(-24, 16)], "{}", f.text(&|_| None));
    fine(&g, k[1]);
}

/// But it does start at what a loop comes to, for all a test says of another
/// variable, or of two.
#[test]
fn an_array_starts_where_a_guarded_loop_gets_to() {
    // push {r4, lr}; sub sp, #20; r2 = 0; l: r3 = r2 * 4; r3 += sp; [r3] = r2;
    // r2 += 1; cmp r2, #4; ble l; r0 = 0; r2 = 0;
    let fills = [
        0xb510, 0xb085, 0x2200, 0x0093, 0x446b, 0x601a, 0x3201, 0x2a04, 0xddf9, 0x2000, 0x2200,
    ];
    // n: r2 += 1; cmp r2, #3; ble o; add sp, #20; pop {r4}; pop {r1}; bx r1
    let ends = |back: u16| [0x3201, 0x2a03, back, 0xb005, 0xbc10, 0xbc02, 0x4708];
    // for (j = 0; j < i; j++) a[j + 1] = a[j];
    // o: r4 = 0; w: cmp r4, r2; bge n; r3 = r4 * 4; r1 = sp; r0 = [r1 + r3];
    // r1 += 4; [r1 + r3] = r0; r4 += 1; b w
    let two: &[u16] = &[
        0x2400, 0x4294, 0xda06, 0x00a3, 0x4669, 0x58c8, 0x3104, 0x50c8, 0x3401, 0xe7f6,
    ];
    // if (i > 0) for (j = i; j >= 0; j--) s += a[j];
    // o: cmp r2, #0; ble n; r4 = r2; w: cmp r4, #0; blt n; r3 = r4 * 4;
    // r1 = sp; r1 = [r1 + r3]; r0 += r1; r4 -= 1; b w
    let after: &[u16] = &[
        0x2a00, 0xdd09, 0x1c14, 0x2c00, 0xdb06, 0x00a3, 0x4669, 0x58c9, 0x1840, 0x3c01, 0xe7f7,
    ];
    for (loops, back) in [(two, 0xddf2), (after, 0xddf1)] {
        let f = code(&[&fills[..], loops, &ends(back)].concat());
        let (g, k) = cartridge(&[main(), f]);
        let f = values(&g, k[1]);
        let objs: Vec<(i32, u32)> = f.objs.iter().map(|o| (o.off, o.size)).collect();
        assert_eq!(objs, [(-28, 20)], "{}", f.text(&|_| None));
        fine(&g, k[1]);
    }
}

/// Where the code itself goes far from its frame, by an index made up for it,
/// the print needn't.
#[test]
fn a_run_far_from_its_frame_is_not_compared() {
    // f(p): push {lr}; sub sp, #8; r1 = 1; [sp] = r1; r1 = 2; [sp, #4] = r1;
    // r0 = halfword [p]; r0 <<= 16; r0 >>= 14 (signed); r0 += sp; r0 = [r0];
    // add sp, #8; pop {r1}; bx r1
    let f = code(&[
        0xb500, 0xb082, 0x2101, 0x9100, 0x2102, 0x9101, 0x8800, 0x0400, 0x1380, 0x4468, 0x6800,
        0xb002, 0xbc02, 0x4708,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    let f = values(&g, k[1]);
    let p = crate::tree::program(&g, &f).unwrap();
    let mut m = Mem::new(g.rom);
    let v = check_tree(&g, (&f, &p), &mut m, 24, 1, &mut |c, m, i| c.tree(m, i));
    assert_eq!(v.wrong, None);
    assert!(
        v.runs > 0 && v.skips.contains_key(OUTSIDE),
        "{} {:?}",
        v.runs,
        v.skips
    );
}

/// Nor where it is a part of an element that it goes to there: by where that
/// is, not by where the element starts.
#[test]
fn a_run_far_from_its_frame_goes_to_a_part() {
    // f(p): push {lr}; sub sp, #16; r1 = 1; [sp] = r1; [sp, #4] = r1;
    // [sp, #8] = r1; [sp, #12] = r1; r0 = halfword [p]; r0 <<= 16;
    // r0 >>= 13 (signed); r0 += sp; r0 = [r0, #4]; add sp, #16; pop {r1}; bx r1
    let f = code(&[
        0xb500, 0xb084, 0x2101, 0x9100, 0x9101, 0x9102, 0x9103, 0x8800, 0x0400, 0x1340, 0x4468,
        0x6840, 0xb004, 0xbc02, 0x4708,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    let f = values(&g, k[1]);
    let mut p = crate::tree::program(&g, &f).unwrap();
    // As a table of pairs, from sp.
    let pair = |n| Ty::Array(Box::new(Ty::Array(Box::new(Ty::U32), 2)), n);
    p.objs[0] = (String::new(), -20, pair(2));
    crate::views::each_place(&mut p.body, &mut |at| {
        let [Step::Idx(x, 4)] = &at.steps[..] else {
            return;
        };
        let (row, n) = match &x.k {
            K::Int(k) => (crate::tree::int(k.div_ceil(2)), (k + 1) % 2),
            K::Bin(_, x, _) => ((**x).clone(), 1),
            k => panic!("{k:?}"),
        };
        at.steps = vec![Step::Idx(row, 8), Step::Idx(crate::tree::int(n), 4)];
    });
    let mut m = Mem::new(g.rom);
    let v = check_tree(&g, (&f, &p), &mut m, 24, 1, &mut |c, m, i| c.tree(m, i));
    assert_eq!(v.wrong, None);
    assert!(
        v.runs > 0 && v.skips.contains_key(OUTSIDE),
        "{} {:?}",
        v.runs,
        v.skips
    );
}

/// Where every run does, there is none to go by.
#[test]
fn a_function_that_only_goes_far_from_its_frame_has_no_run() {
    // As before, with r1 = 0x80; r1 <<= 8; r0 |= r1; r0 <<= 2 for the index.
    let f = code(&[
        0xb500, 0xb082, 0x2101, 0x9100, 0x2102, 0x9101, 0x8800, 0x2180, 0x0209, 0x4308, 0x0080,
        0x4468, 0x6800, 0xb002, 0xbc02, 0x4708,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    let Said::NoRun(_) = said(&g, k[1]) else {
        panic!("{}", line(&g, k[1]))
    };
    assert!(line(&g, k[1]).contains(OUTSIDE), "{}", line(&g, k[1]));
}

/// The type made up for a local has as many bytes as the local.
#[test]
fn a_local_is_no_bigger_than_it_is() {
    let (g, k) = pairs(false);
    let mut f = values(&g, k);
    for size in [6, 7, 24] {
        f.objs[0].size = size;
        let p = crate::tree::program(&g, &f).unwrap();
        assert_eq!(g.size(&p.objs[0].2), size);
    }
}

/// The same from one row of a local's table into the next.
#[test]
fn a_loop_past_a_row_is_caught() {
    let (g, k) = pairs(false);
    let f = values(&g, k);
    let mut p = crate::tree::program(&g, &f).unwrap();
    let mut tree = |rows: bool| {
        let ty = |n| Ty::Array(Box::new(Ty::U32), n);
        let two = rows.then(|| Ty::Array(Box::new(ty(2)), 3));
        p.objs[0].2 = two.unwrap_or_else(|| ty(6));
        crate::views::each_place(&mut p.body, &mut |at| {
            if rows && matches!(at.root, Root::Local(0)) {
                at.steps.insert(0, Step::Idx(crate::tree::int(0), 8));
            }
        });
        let mut m = Mem::new(g.rom);
        check_tree(&g, (&f, &p), &mut m, 24, 1, &mut |c, m, i| c.tree(m, i)).wrong
    };
    assert_eq!(tree(false), None);
    let d = tree(true).expect("nothing caught");
    assert!(d.contains("goes outside a local"), "{d}");
}

/// What a callee only gives back as it came is an argument of whoever calls
/// it, too, though nobody goes by it there.
#[test]
fn what_is_given_back_as_it_came_is_passed() {
    // f: push {lr}; bl g; r1 = 2; r1 <<= 24; [r1] = r1; pop {r0}; bx r0
    let mut f = vec![H(0xb500), Bl(2)];
    f.extend(code(&[0x2102, 0x0609, 0x6009, 0xbc01, 0x4700]));
    // g: push {lr}; r1 = 2; r1 <<= 24; r1 = [r1]; cmp r1, #0; beq e; r0 = 5;
    // e: pop {r1}; bx r1
    let taken = code(&[
        0xb500, 0x2102, 0x0609, 0x6809, 0x2900, 0xd000, 0x2005, 0xbc02, 0x4708,
    ]);
    let (g, k) = cartridge(&[main(), f, taken]);
    let f = values(&g, k[1]);
    let text = f.text(&|_| None);
    assert!(text.contains(&format!("call f_{:08x}(a0)", k[2])), "{text}");
    let l = line(&g, k[1]);
    assert!(l.starts_with("agrees"), "{l}");
}

/// The print of the function at `k`.
fn printed(g: &Game, k: u32) -> String {
    crate::lift::text(g, &crate::lift::lift(g, k).unwrap()).text
}

/// What a BIOS call leaves in r0-r3 is its to give, to who reads it: what it
/// changes as its results, and the rest as it was. Who reads a result in r0
/// alone calls it by that.
#[test]
fn what_a_bios_call_leaves_is_read() {
    // f(a, b, c, d): push {lr}; swi #`n`; r2 = r`r`; r3 = 2; r3 <<= 24;
    // [r3] = r2; pop {r0}; bx r0
    let reads = |n: u16, r: u16| {
        let f = [
            0xb500,
            0xdf00 | n,
            0x1c02 | r << 3,
            0x2302,
            0x061b,
            0x601a,
            0xbc01,
            0x4700,
        ];
        let (g, k) = cartridge(&[main(), code(&f)]);
        let p = printed(&g, k[1]);
        assert!(
            line(&g, k[1]).starts_with("agrees"),
            "{p}{}",
            line(&g, k[1])
        );
        p
    };
    let all = [
        (0x0e, 0, "bios_left(0xe, &["),
        (0x0e, 2, "bios_left(0xe, &["),
        (0x0f, 1, "a1, a2, a3], g);"),
        (0x0b, 1, "a1, a2], g)?;"),
        // It is r3's own where the copy isn't made.
        (0x0c, 3, "a1, a2, a3], g)?;"),
        (0x0b, 2, "long_bios(0xb, &["),
        (0x08, 0, "= bios(0x8, &["),
        (0x19, 0, "bios_left(0x19, &["),
    ];
    for (n, r, calls) in all {
        let p = reads(n, r);
        assert!(p.contains(calls), "{n:#x}, r{r}: {p}");
    }
}

/// So is what a function that takes it finds where the BIOS left it.
#[test]
fn what_a_bios_call_leaves_is_passed() {
    // f(a, b, c): push {lr}; swi 0xb; bl g; pop {r0}; bx r0
    // g(a, b): r2 = 2; r2 <<= 24; [r2] = r0; [r2, 4] = r1; bx lr
    let mut f = code(&[0xb500, 0xdf0b]);
    f.extend([Bl(2)]);
    f.extend(code(&[0xbc01, 0x4700]));
    let to = code(&[0x2202, 0x0612, 0x6010, 0x6051, 0x4770]);
    let (g, k) = cartridge(&[main(), f, to]);
    let p = printed(&g, k[1]);
    assert!(p.contains("bios_left") && p.contains(".1"), "{p}");
    assert!(line(&g, k[1]).starts_with("agrees"), "{p}");
}

/// The check has both sides find the same there, and tells who takes another.
#[test]
fn another_of_what_a_bios_call_leaves_is_caught() {
    // f(a, b, c): push {lr}; swi 0xb; r3 = 2; r3 <<= 24; [r3] = r1;
    // pop {r0}; bx r0
    let f = code(&[0xb500, 0xdf0b, 0x2302, 0x061b, 0x6019, 0xbc01, 0x4700]);
    let (g, k) = cartridge(&[main(), f]);
    let mut f = values(&g, k[1]);
    agrees(&g, &f);
    let one = f
        .ops
        .iter_mut()
        .find(|o| matches!(o, Op::Nth(_, 1)))
        .unwrap();
    let Op::Nth(c, _) = *one else { unreachable!() };
    *one = Op::Nth(c, 0);
    caught(&g, &f, "0x2000000");
}

/// A pointer to where there is no memory isn't taken for anything else a run
/// has a number for.
#[test]
fn a_call_to_nowhere_is_a_call() {
    // push {lr}; r0 = 5; ldr r3, =0x46323334; bl (bx r3); pop {r0}; bx r0
    let mut f = code(&[0xb500, 0x2005, 0x4b02]);
    f.push(Bl(2));
    f.extend(code(&[0xbc01, 0x4700, 0, 0x3334, 0x4632]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4718])]);
    let mut f = values(&g, k[1]);
    agrees(&g, &f);
    let five = f.ops.iter_mut().find(|o| **o == Op::Const(5)).unwrap();
    *five = Op::Const(6);
    caught(&g, &f, "argument 0");
}

/// An argument a named function takes.
#[test]
fn an_argument_not_passed_is_caught() {
    // push {lr}; r1 = 5; bl f; pop {r0}; bx r0
    let f = vec![H(0xb500), H(0x2105), Bl(2), H(0xbc01), H(0x4700)];
    // str r1, [r0]; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x6001, 0x4770])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    let mut cut = f.clone();
    for op in &mut cut.ops {
        if let Op::Call(_, a) = op {
            a.pop();
        }
    }
    caught(&g, &cut, "argument 1 isn't passed");
}

/// A task: a loop round a call, with no end to compare.
#[test]
fn a_loop_without_end_is_compared_on_its_calls() {
    // push {r4, lr}; r4 = r0; l: ldr r0, [r4]; bl f; str r0, [r4, #4]; b l
    let task = |o: u16| {
        vec![
            H(0xb510),
            H(0x1c04),
            H(0x6820),
            Bl(2),
            H(0x6060 + o * 0x40),
            H(0xe7fa),
        ]
    };
    // f: add r0, #1; bx lr
    let callee = || code(&[0x3001, 0x4770]);
    let (g, k) = cartridge(&[main(), task(0), callee()]);
    let f = values(&g, k[1]);
    let v = agrees(&g, &f);
    assert!(v.runs == 0 && v.parts > 30);
    let (other, k) = cartridge(&[main(), task(1), callee()]);
    caught(&g, &values(&other, k[1]), "memory at call 1");
}

/// The high half of an argument whose low half is all that's read.
#[test]
fn only_the_bits_a_callee_reads_count() {
    // push {lr}; r1 = r0 (add #0); bl f; pop {r0}; bx r0
    let f = vec![H(0xb500), H(0x6801), Bl(2), H(0xbc01), H(0x4700)];
    // strh r1, [r0]; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x8001, 0x4770])]);
    assert_eq!(g.sigs[&k[2]].params[1].bits, 0xffff);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    let narrow = |n: u8| {
        let mut cut = f.clone();
        let call = cut.ops.iter().position(|o| matches!(o, Op::Call(..)));
        let Op::Call(_, a) = cut.ops[call.unwrap()].clone() else {
            unreachable!()
        };
        let low = cut.add(Op::Bits {
            v: a[1],
            lo: 0,
            n,
            signed: false,
        });
        if let Op::Call(_, a) = &mut cut.ops[call.unwrap()] {
            a[1] = low;
        }
        cut
    };
    agrees(&g, &narrow(16));
    caught(&g, &narrow(8), "argument 1 is");
}

/// What `gbaa-read check` says of a function.
fn said(g: &Game, k: u32) -> Said {
    all(g, &[k], Level::Tree, 24).remove(0).1
}

/// It agrees if this is right, and only then.
fn only_if(g: &Game, k: u32, fact: &str) {
    match said(g, k) {
        Said::AgreesIf(v) => assert_eq!(v.trusts, [fact]),
        s => panic!("{s:?}"),
    }
}

fn fine(g: &Game, k: u32) {
    let s = said(g, k);
    assert!(matches!(s, Said::Agrees(_)), "{s:?}");
}

const SURE: &str = "by = \"agents\", sure = 90, why = \"w\" }";

/// A function with a hole says nothing of itself: its callers pass what its
/// code reads, and the check holds them to that.
#[test]
fn a_function_with_a_hole_takes_what_its_code_reads() {
    // push {lr}; ldr r1, [r0]; bl f; pop {r0}; bx r0
    let caller = vec![H(0xb500), H(0x6801), Bl(2), H(0xbc01), H(0x4700)];
    // sub sp, #4; str r0, [r1]; bx lr: that is another stack from there on
    let (g, k) = cartridge(&[main(), caller, code(&[0xb081, 0x6008, 0x4770])]);
    assert!(crate::lift::values(&g, k[2]).is_err());
    assert_eq!(g.sigs[&k[2]].params.len(), 2);
    assert!(g.sigs[&k[2]].params.iter().all(|p| p.bits == !0));
    let f = values(&g, k[1]);
    agrees(&g, &f);
    fine(&g, k[1]);
    let mut cut = f.clone();
    for op in &mut cut.ops {
        if let Op::Call(_, a) = op {
            a.clear();
        }
    }
    caught(&g, &cut, "isn't passed");
}

/// The same wrong idea of a function in the lift and in the check: its own
/// check finds it.
#[test]
fn what_a_function_says_of_itself_is_tried() {
    // str r1, [r0]; bx lr
    let (mut g, k) = cartridge(&[main(), code(&[0x6001, 0x4770])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    g.sigs.get_mut(&k[1]).unwrap().params[1].bits = 0xffff;
    caught(&g, &f, "looks at more of its arguments");
    g.sigs.get_mut(&k[1]).unwrap().params.pop();
    caught(&g, &f, "looks at more of its arguments");
    // ldr r0, [r0]; bx lr, and main keeps what it gives.
    let main = vec![
        H(0xb500),
        H(0x2002),
        H(0x0600),
        Bl(1),
        H(0x2102),
        H(0x0609),
        H(0x6008),
        H(0xe7fe),
    ];
    let (mut g, k) = cartridge(&[main, code(&[0x6800, 0x4770])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    g.bits.insert(k[1], 0xff);
    caught(&g, &f, "more bits than we say");
}

/// A local of two words, its address passed on, that someone says is one.
#[test]
fn a_size_that_loses_a_store_is_refused_and_listed() {
    let mut f = code(&[0xb500, 0xb082, 0x2101, 0x9100, 0x2102, 0x9101, 0x4668]);
    f.push(Bl(2));
    f.extend(code(&[0xb002, 0xbc01, 0x4700]));
    let sum = || code(&[0x6801, 0x6842, 0x1889, 0x6001, 0x4770]);
    let of = |t: &str| {
        let t = format!("stack.0xc.type = {{ is = \"{t}\", {SURE}");
        let fs = [main(), vec![], sum()];
        let mut fs: Vec<Vec<I>> = fs.into_iter().collect();
        fs[1] = f
            .iter()
            .map(|i| match i {
                H(h) => H(*h),
                Bl(n) => Bl(*n),
                Word(n) => Word(*n),
            })
            .collect();
        told(&fs, |at| format!("[function.0x{:08x}]\n{t}", at[1]))
    };
    let (g, k) = of("u32");
    let v = values(&g, k[1]);
    assert_eq!(v.objs[0].size, 8, "{}", v.text(&|_| None));
    agrees(&g, &v);
    fine(&g, k[1]);
    let about = format!("function 0x{:08x} stack.0xc type", k[1] & !1);
    assert!(g.facts.clashes().any(|c| c.about == about));
}

/// Each fact that changes what a function does is named in the verdict.
#[test]
fn a_fact_the_code_does_not_show_is_named() {
    // f: str r0, [r1]; bx lr. caller: ldr r0, [r0]; r1 = 0x02000000; bl f
    let take = || code(&[0x6008, 0x4770]);
    let caller = || {
        let mut f = code(&[0xb500, 0x6800, 0x2102, 0x0609]);
        f.extend([Bl(2), H(0xbc01), H(0x4700)]);
        f
    };
    let (g, k) = cartridge(&[main(), caller(), take()]);
    fine(&g, k[1]);
    fine(&g, k[2]);
    // A type that is too narrow, where it is used and where it is passed.
    let (g, k) = told(&[main(), caller(), take()], |at| {
        let t = format!("param.0.type = {{ is = \"u8\", {SURE}");
        format!("[function.0x{:08x}]\n{t}", at[2])
    });
    let fact = format!("function 0x{:08x} param.0 is u8", k[2] & !1);
    only_if(&g, k[2], &fact);
    only_if(&g, k[1], &fact);
    // Fewer arguments than it reads.
    let (g, k) = told(&[main(), caller(), take()], |at| {
        let t = format!("takes = {{ is = 1, {SURE}");
        format!("[function.0x{:08x}]\n{t}", at[2])
    });
    // The code has the last word.
    fine(&g, k[2]);
    assert_eq!(g.sigs[&k[2]].params.len(), 2);
}

/// A narrow argument says what the function looks at, not what its callers
/// leave in the register: nobody has to be trusted for it, unless the code
/// looks at more.
#[test]
fn a_narrow_argument_is_what_the_function_looks_at() {
    // caller: ldr r0, [r0]; r1 = 0x02000000; bl f. All of the word is passed.
    let caller = || {
        let mut f = code(&[0xb500, 0x6800, 0x2102, 0x0609]);
        f.extend([Bl(2), H(0xbc01), H(0x4700)]);
        f
    };
    // f: shifts left and right by `32 - bits`; str r0, [r1]; bx lr
    let take = |bits: u16, signed: bool| {
        let n = (32 - bits) << 6;
        let right = if signed { 0x1000 } else { 0x0800 };
        code(&[n, right | n, 0x6008, 0x4770])
    };
    for (bits, signed, is, holds) in [
        (8, false, "u8", true),
        (8, true, "s8", true),
        (16, false, "u16", true),
        (16, true, "s16", true),
        (16, false, "u8", false),
        (16, true, "s8", false),
        (9, false, "u8", false),
    ] {
        let (g, k) = told(&[main(), caller(), take(bits, signed)], |at| {
            let t = format!("param.0.type = {{ is = \"{is}\", {SURE}");
            format!("[function.0x{:08x}]\n{t}", at[2])
        });
        let c = &g.param(k[2], 0).unwrap().c;
        let fact = format!("function 0x{:08x} param.0 is {c}", k[2] & !1);
        for k in &k[1..] {
            match holds {
                true => fine(&g, *k),
                false => only_if(&g, *k, &fact),
            }
        }
    }
}

#[test]
fn a_result_said_not_to_be_is_named() {
    // main keeps what f gives: ldr r0, [r0]; bx lr
    let main = || {
        let mut m = vec![H(0xb500), H(0x2002), H(0x0600), Bl(1)];
        m.extend(code(&[0x2102, 0x0609, 0x6008, 0xe7fe]));
        m
    };
    let get = || code(&[0x6800, 0x4770]);
    let (g, k) = cartridge(&[main(), get()]);
    fine(&g, k[1]);
    for (is, lost) in [("void", true), ("u8", false)] {
        let (g, k) = told(&[main(), get()], |at| {
            let t = format!("returns = {{ is = \"{is}\", {SURE}");
            format!("[function.0x{:08x}]\n{t}", at[1])
        });
        let fact = format!("function 0x{:08x} returns is {is}", k[1] & !1);
        only_if(&g, k[1], &fact);
        match said(&g, k[0]) {
            Said::NotConverted(_) if lost => {}
            Said::AgreesIf(v) if !lost => assert_eq!(v.trusts, [fact]),
            s => panic!("{s:?}"),
        }
    }
}

#[test]
fn a_pointer_call_said_to_pass_less_is_named() {
    let f = || {
        let mut f = code(&[
            0xb510, 0xb081, 0x6804, 0x2109, 0x9100, 0x2001, 0x2102, 0x2203, 0x2304,
        ]);
        f.push(Bl(2));
        f.extend(code(&[0xb001, 0xbc10, 0xbc01, 0x4700]));
        f
    };
    let (g, k) = cartridge(&[main(), f(), code(&[0x4720])]);
    fine(&g, k[1]);
    for n in [1, 4] {
        // The call is ten halfwords in.
        let (g, k) = told(&[main(), f(), code(&[0x4720])], |at| {
            let (f, call) = (at[1], at[1] + 18);
            format!("[function.0x{f:08x}]\ncall.0x{call:08x}.passes = {{ is = {n}, {SURE}")
        });
        only_if(
            &g,
            k[1],
            &format!("call.0x{:08x} passes {n}", (k[1] & !1) + 18),
        );
    }
}

/// Every flag has a form, whatever it is the flag of.
#[test]
fn every_flag_has_a_form() {
    let sets: [&[u16]; 9] = [
        &[0x1843],         // adds r3, r0, r1
        &[0x1a43],         // subs r3, r0, r1
        &[0x4288],         // cmp r0, r1
        &[0x42c8],         // cmn r0, r1
        &[0x2805],         // cmp r0, #5
        &[0x1843, 0x4148], // adds r3, r0, r1; adcs r0, r1
        &[0x1a43, 0x4188], // subs r3, r0, r1; sbcs r0, r1
        &[0x1843, 0x4088], // adds r3, r0, r1; lsls r0, r1
        &[0x1843, 0x41c8], // adds r3, r0, r1; rors r0, r1
    ];
    for set in sets {
        for cond in 2..14u16 {
            // b<cond> 1f; r0 = 7; bx lr; 1: r0 = 9; bx lr
            let mut f = code(set);
            f.extend(code(&[0xd001 | cond << 8, 0x2007, 0x4770, 0x2009, 0x4770]));
            let (g, k) = cartridge(&[main(), f]);
            agrees(&g, &values(&g, k[1]));
            let s = said(&g, k[1]);
            assert!(matches!(s, Said::Agrees(_)), "{set:x?} {cond}: {s:?}");
        }
    }
    // asrs and lsrs by a register.
    for shift in [0x4108, 0x40c8] {
        let f = code(&[0x1843, shift, 0xd201, 0x2007, 0x4770, 0x2009, 0x4770]);
        let (g, k) = cartridge(&[main(), f]);
        agrees(&g, &values(&g, k[1]));
    }
}

/// The BIOS's division gives the rest and the size too, and a wait is a call
/// like any other.
#[test]
fn what_the_bios_divides_and_waits_for() {
    for swi in [0xdf06, 0xdf07] {
        // swi; r0 += r1; r0 += r3; bx lr
        let (g, k) = cartridge(&[main(), code(&[swi, 0x1840, 0x18c0, 0x4770])]);
        assert!(matches!(said(&g, k[1]), Said::Agrees(_)));
    }
    // push {r4, lr}; r4 = r0; r0 = [r4]; swi 5; r1 = [r4]; r0 = r1 - r0
    // (kept in r5); pop ..
    let wait = code(&[
        0xb530, 0x1c04, 0x6825, 0xdf05, 0x6821, 0x1b48, 0xbc30, 0xbc02, 0x4708,
    ]);
    let (g, k) = cartridge(&[main(), wait]);
    let s = said(&g, k[1]);
    assert!(matches!(s, Said::Agrees(_)), "{s:?}");
    let p = printed(&g, k[1]);
    assert!(p.contains("long_bios(0x5, &[], g)?"), "{p}");
}

/// A name makes no division of a function that does something else.
#[test]
fn a_division_is_one_by_its_code() {
    // r2 = 0; r3 = 32; l: add r0, r0; adc r2, r2; cmp r2, r1; bcc s;
    // sub r2, r1; add r0, #1; s: sub r3, #1; bne l; bx lr
    let div = code(&[
        0x2200, 0x2320, 0x1800, 0x4152, 0x428a, 0xd301, 0x1a52, 0x3001, 0x3b01, 0xd1f7, 0x4770,
    ]);
    // add r0, r0, r1; bx lr
    let add = code(&[0x1840, 0x4770]);
    let main = vec![H(0xb500), Bl(1), Bl(2), H(0xe7fe)];
    let (g, k) = told(&[main, div, add], |at| {
        let name =
            |a: u32, n: &str| format!("[function.0x{a:08x}]\nname = {{ is = \"{n}\", {SURE}\n");
        name(at[1], "__udivsi3") + &name(at[2], "__divsi3")
    });
    assert_eq!(g.division(k[1]), Some(crate::value::Bin::UDiv));
    assert_eq!(g.division(k[2]), None);
}

/// A run leaves nothing behind for the next function's, which may be
/// another one each time.
#[test]
fn a_run_starts_from_the_same_memory_whatever_ran_before() {
    let mut m = Mem::new(&[]);
    let read = |m: &mut Mem| {
        m.salt = 2;
        [0x1234_5678u32, 0x0200_0000].map(|a| m.load(W::W, a))
    };
    let first = read(&mut m);
    m.salt = 1;
    m.store(W::W, 0x1234_5678, 7);
    m.store(W::W, 0x0200_0000, 7);
    m.reset();
    assert_eq!(read(&mut m), first);
}

/// Code written by hand may give its result in another register than r0, and
/// count on those that what it calls leaves alone.
#[test]
fn what_is_called_by_hand_gives_and_keeps_other_registers() {
    // mov r12, lr; bl g; strb r3, [r1, #4]; cmp r3, #0; beq e;
    // strb r3, [r0]; e: bx r12
    let f = |g: usize| {
        let mut f = vec![H(0x46f4), Bl(g)];
        f.extend(code(&[0x710b, 0x2b00, 0xd000, 0x7003, 0x4760]));
        f
    };
    // ldrb r3, [r1, #1]; bx lr
    let gives = code(&[0x784b, 0x4770]);
    // The same, but for r1 = 0.
    let spoils = code(&[0x784b, 0x2100, 0x4770]);
    let (g, k) = cartridge(&[main(), f(3), f(4), gives, spoils]);
    assert!(matches!(said(&g, k[1]), Said::Agrees(_)));
    assert!(matches!(said(&g, k[3]), Said::Agrees(_)));
    assert_eq!((g.sigs[&k[3]].gives.len(), g.result(k[3])), (1, 3));
    let p = printed(&g, k[1]);
    assert!(p.contains(&format!("f_{:08x}(a0, a1", k[3] & !1)), "{p}");
    assert!(matches!(said(&g, k[2]), Said::NotConverted(_)));
}

/// Where a value is missing, what the function does with its arguments may
/// be too, so it says nothing of them.
#[test]
fn a_function_that_misses_a_value_says_nothing_of_itself() {
    // push {r4, lr}; r4 = r0; swi 0x30; str r2, [r4]; pop {r4}; pop {r0};
    // bx r0
    let f = code(&[0xb510, 0x1c04, 0xdf30, 0x6022, 0xbc10, 0xbc01, 0x4700]);
    let (g, k) = cartridge(&[main(), f]);
    let s = said(&g, k[1]);
    assert!(matches!(s, Said::NotConverted(_)), "{s:?}");
    let (ours, code) = (&g.sigs[&k[1]], &g.code[&k[1]]);
    assert!(!code.params.is_empty());
    assert_eq!(ours.params.len(), code.params.len());
    assert!(ours.params.iter().all(|p| p.bits == !0));
    assert!(!g.bits.contains_key(&k[1]));
}

/// The registers and words as they come back: each function gets two of
/// this one's words by address.
#[test]
fn two_words_passed_by_address_are_both_kept() {
    // swap: r2 = [r0]; r3 = [r1]; [r0] = r3; [r1] = r2; bx lr
    let swap = [0x6802, 0x680b, 0x6003, 0x600a, 0x4770];
    // set: r2 = 1; r3 = 2; [r0] = r2; [r1] = r3; bx lr
    let set = [0x2201, 0x2302, 0x6002, 0x600b, 0x4770];
    for (args, to) in [
        ([0x4668, 0xa901], &swap),
        ([0xa801, 0x4669], &swap),
        ([0x4668, 0xa901], &set),
        ([0xa801, 0x4669], &set),
    ] {
        // push {lr}; sub sp, #8; [sp] = r0; [sp, #4] = r1; the addresses;
        // bl; r0 = [sp]; r1 = [sp, #4]; r0 -= r1; add sp, #8; pop {r1}; bx r1
        let mut f = code(&[0xb500, 0xb082, 0x9000, 0x9101]);
        f.extend(code(&args));
        f.push(Bl(2));
        f.extend(code(&[0x9800, 0x9901, 0x1a40, 0xb002, 0xbc02, 0x4708]));
        let (g, k) = cartridge(&[main(), f, code(to)]);
        agrees(&g, &values(&g, k[1]));
        fine(&g, k[1]);
    }
}

/// A load goes before the call it stands before: what it reads may be what
/// the callee writes.
#[test]
fn a_load_moved_past_a_call_is_caught() {
    // push {r4, lr}; r4 = [r0]; bl; r1 = 0x02000000; [r1] = r4; pop {r4};
    // pop {r0}; bx r0
    let mut f = vec![H(0xb510), H(0x6804), Bl(2)];
    f.extend(code(&[0x2102, 0x0609, 0x600c, 0xbc10, 0xbc01, 0x4700]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4770])]);
    let mut f = values(&g, k[1]);
    agrees(&g, &f);
    let b = f.blocks.iter_mut().find(|b| b.effs.len() == 3).unwrap();
    b.effs.swap(0, 1);
    let v = check(&g, &f, &mut Mem::new(g.rom), 12, 1, &mut |c, m, i| {
        c.values(m, i)
    });
    assert!(v.wrong.is_some(), "{v:?}");
}

/// After a call that doesn't come back there is padding, not code.
#[test]
fn what_follows_a_call_that_never_returns_is_not_run() {
    // push {lr}; cmp r0, #0; beq on; bl stop; 0; .word; on: r0 = the word;
    // pop {r1}; bx r1
    let mut f = code(&[0xb500, 0x2800, 0xd004]);
    f.push(Bl(2));
    f.extend(code(&[
        0, 0x1234, 0x0300, 0x4801, 0xbc02, 0x4708, 0, 0x5678, 0,
    ]));
    let (g, k) = cartridge(&[main(), f, code(&[0xe7fe])]);
    agrees(&g, &values(&g, k[1]));
    fine(&g, k[1]);
}

/// What only a jump hands back, and a second result read alone.
#[test]
fn a_result_is_given_through_a_jump_and_in_r1() {
    // push {lr}; bl last; r0 = 1; bl jump; pop {r1}; bx r1
    let f = vec![H(0xb500), Bl(3), H(0x2001), Bl(2), H(0xbc02), H(0x4708)];
    // jump: b last. last: r0 += 1; bx lr
    let last = code(&[0x1c40, 0x4770]);
    let (g, k) = cartridge(&[main(), f, code(&[0xe000]), last]);
    for &k in &k[1..] {
        agrees(&g, &values(&g, k));
    }
    // push {lr}; bl two; r0 = r1; pop {r1}; bx r1
    let f = vec![H(0xb500), Bl(2), H(0x1c08), H(0xbc02), H(0x4708)];
    // two: r1 = r0 + 1; r0 = 0; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x1c41, 0x2000, 0x4770])]);
    for &k in &k[1..] {
        agrees(&g, &values(&g, k));
    }
}

/// A register its callee's summary has it read and its code makes nothing
/// of needn't be passed.
#[test]
fn an_argument_a_callee_only_seems_to_read_is_not_asked_for() {
    // push {lr}; bl; pop {r1}; bx r1
    let f = vec![H(0xb500), Bl(2), H(0xbc02), H(0x4708)];
    // bx pc; nop; cmp r0, #0; strne r0, [r1]; movne r3, #1; moveq r3, #2;
    // add r0, r0, r3; bx lr
    let arm = |last: u32| {
        let arm = [
            0xe350_0000u32,
            0x1581_0000,
            0x13a0_3001,
            0x03a0_3002,
            last,
            0xe12f_ff1e,
        ];
        let mut c = code(&[0x4778, 0x46c0]);
        c.extend(arm.iter().flat_map(|&w| [H(w as u16), H((w >> 16) as u16)]));
        c
    };
    let two = |k: &[u32]| format!("[function.0x{:08x}]\ntakes = {{ is = 2, {SURE}\n", k[1]);
    let (g, k) = told(&[main(), f, arm(0xe080_0003)], two);
    let f = values(&g, k[1]);
    let (w, v) = (whole(&g), view(&g, &f, None));
    let w = World::new(&w, &g.devices.words);
    let c = Checker::new(&w, &v, &BTreeSet::new(), None);
    assert_eq!(
        c.short.values().collect::<Vec<_>>(),
        [&BTreeSet::from([2, 3])]
    );
    // The callee's values have it where neither sets r3, which never is.
    let at = (k[1] & !1) + 4;
    let says = format!("argument 3 of the call at 0x{at:08x} is set wherever it is used");
    only_if(&g, k[1], &says);
}

/// A call through a pointer takes nothing past a register nobody set.
#[test]
fn a_pointer_call_ends_at_a_register_nothing_set() {
    // push {r4, lr}; r4 = r0; bl g; r3 = [r4]; r0 = r4; bl (bx r3);
    // pop {r4}; pop {r0}; bx r0
    let mut f = vec![H(0xb510), H(0x1c04), Bl(2), H(0x6823), H(0x1c20), Bl(3)];
    f.extend(code(&[0xbc10, 0xbc01, 0x4700]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4770]), code(&[0x4718])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    assert_eq!(by_pointer(&f).map(|c| c.1).collect::<Vec<_>>(), [1]);
}

/// But one that is set past it is left out, which is told.
#[test]
fn what_is_set_past_a_register_nothing_set_is_told() {
    // push {r4, lr}; bl h; r3 = [0x02000000]; r0 = 1; r2 = 5; bl (bx r3);
    // pop {r4}; pop {r0}; bx r0
    let mut f = vec![H(0xb510), Bl(2), H(0x2302), H(0x061b), H(0x681b)];
    f.extend([H(0x2001), H(0x2205), Bl(3)]);
    f.extend(code(&[0xbc10, 0xbc01, 0x4700]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4770]), code(&[0x4718])]);
    assert_eq!(
        by_pointer(&values(&g, k[1]))
            .map(|c| c.1)
            .collect::<Vec<_>>(),
        [1]
    );
    let Said::AgreesIf(v) = said(&g, k[1]) else {
        panic!("{:?}", said(&g, k[1]));
    };
    assert!(v.trusts[0].ends_with(" passes no more than 1"), "{v:?}");
    assert!(!v.sure);
}

/// What no input gets to is said.
#[test]
fn code_no_run_reached_is_listed() {
    // r0 *= r0; r2 = 3; r0 &= r2; cmp r0, #3; bne on; [r1] = r0; on: bx lr.
    // No square is 3 more than a multiple of 4.
    let f = code(&[0x4340, 0x2203, 0x4010, 0x2803, 0xd100, 0x6008, 0x4770]);
    let (g, k) = cartridge(&[main(), f]);
    let v = agrees(&g, &values(&g, k[1]));
    assert_eq!(v.stretches.len(), 3);
    assert_eq!(v.unreached, BTreeSet::from([k[1] - 1 + 10]));
    // That the way there wasn't taken says no more.
    assert_eq!(v.skipped().count(), 0);
}

/// Nor is the way past an `if`, which leads to no code of its own.
#[test]
fn a_way_no_run_took_is_listed() {
    // The same, but beq on: it is never taken.
    let f = code(&[0x4340, 0x2203, 0x4010, 0x2803, 0xd000, 0x6008, 0x4770]);
    let (g, k) = cartridge(&[main(), f]);
    let v = agrees(&g, &values(&g, k[1]));
    let at = k[1] - 1;
    assert_eq!(v.unreached, BTreeSet::new());
    assert_eq!(v.untaken, BTreeSet::from([(at + 8, at + 12)]));
    let line = said(&g, k[1]).line(&|k| format!("f_{k:x}"));
    assert!(line.starts_with("agrees where it ran: "), "{line}");
    let way = format!(
        " runs, in all its code; none took 1 of the ways out of its branches: {:#010x}-{:#010x}",
        at + 8,
        at + 12
    );
    assert!(line.ends_with(&way), "{line}");
}

/// A way out of the function that none took is one, too.
#[test]
fn a_return_no_run_took_is_listed() {
    // bx pc; nop; mul r2, r0, r0; and r2, r2, #3; cmp r2, #3; bxeq lr;
    // str r2, [r1]; bx lr
    let arm = [
        0xe002_0090u32,
        0xe202_2003,
        0xe352_0003,
        0x012f_ff1e,
        0xe581_2000,
        0xe12f_ff1e,
    ];
    let mut f = code(&[0x4778, 0x46c0]);
    f.extend(arm.iter().flat_map(|&w| [H(w as u16), H((w >> 16) as u16)]));
    let (g, k) = cartridge(&[main(), f]);
    // The ARM code is a function of its own.
    let at = k[1] - 1 + 4;
    let v = agrees(&g, &values(&g, at));
    assert_eq!(v.unreached, BTreeSet::new());
    assert_eq!(v.untaken, BTreeSet::from([(at + 12, OUT)]));
}

/// `if (p[1] != 0x12345678) p[0] = 7;`: all of it runs at once, and only who
/// looks for the way past the store finds it gone.
#[test]
fn a_rare_way_past_an_if_is_taken() {
    // As `rare`, but beq out.
    let f = code(&[
        0x6841, 0x4a03, 0x4291, 0xd001, 0x2107, 0x6001, 0x4770, 0, 0x5678, 0x1234,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    let mut f = values(&g, k[1]);
    assert!(agrees(&g, &f).whole());
    let (b, x, y) = (f.live_blocks())
        .find_map(|b| match f.blocks[b].term {
            Term::Br(_, x, y) => Some((b, x, y)),
            _ => None,
        })
        .unwrap();
    let stores = (f.blocks[x].effs.iter()).any(|e| matches!(f.ops[*e], Op::Store(..)));
    f.blocks[b].term = Term::Jump(if stores { x } else { y });
    caught(&g, &f, "0x");
}

/// What a function leaves in r0 is its result unless every caller is known
/// and none reads it, or its way out shows there is none.
#[test]
fn a_result_only_a_pointers_caller_can_read_is_kept() {
    // push {lr}; ldr r3, =f; r0 = 1; bl (bx r3); b .; f's address
    let main = || {
        let mut m = code(&[0xb500, 0x4b02, 0x2001]);
        m.extend([Bl(2), H(0xe7fe), Word(1)]);
        m
    };
    // r0 += 5; bx lr
    let (g, k) = cartridge(&[main(), code(&[0x3005, 0x4770]), code(&[0x4718])]);
    let f = values(&g, k[1]);
    assert_eq!((f.sig.params.len(), f.sig.gives.len()), (1, 1));
    agrees(&g, &f);
    let mut cut = f.clone();
    cut.sig.gives.clear();
    for b in &mut cut.blocks {
        if let Term::Ret(v) = &mut b.term {
            v.clear();
        }
    }
    caught(&g, &cut, "returns nothing");
    let main_to = |n| vec![H(0xb500), Bl(n), H(0xe7fe)];
    // The same called by name, and nobody reads it: nothing.
    let (g, k) = cartridge(&[main_to(1), code(&[0x3005, 0x4770])]);
    assert_eq!(values(&g, k[1]).sig.gives.len(), 0);
    fine(&g, k[1]);
    // push {lr}; r0 += 5; pop {rN}; bx rN: over the result, or past it.
    for (r, ret) in [(0, 0), (1, 1)] {
        let out = [0xb500, 0x3005, 0xbc00 | 1 << r, 0x4700 | r << 3];
        let (g, k) = cartridge(&[main_to(1), code(&out)]);
        assert_eq!(values(&g, k[1]).sig.gives.len(), ret);
        fine(&g, k[1]);
    }
}

/// Memory doesn't start as zeros, or a store of 0 could go unmissed.
#[test]
fn a_dropped_store_of_zero_is_caught() {
    // r1 = 0; str r1, [r0]; bx lr
    let (g, k) = cartridge(&[main(), code(&[0x2100, 0x6001, 0x4770])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    let mut cut = f.clone();
    for b in &mut cut.blocks {
        b.effs.clear();
    }
    caught(&g, &cut, "0x");
}

/// `if (p[1] == 0x12345678) p[0] = 7;`, which no made up input is likely to
/// meet.
fn rare() -> (Game, u32) {
    // ldr r1, [r0, #4]; ldr r2, =0x12345678; cmp r1, r2; bne out; r1 = 7;
    // str r1, [r0]; out: bx lr
    let f = code(&[
        0x6841, 0x4a03, 0x4291, 0xd101, 0x2107, 0x6001, 0x4770, 0, 0x5678, 0x1234,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    (g, k[1])
}

#[test]
fn a_rare_condition_is_met() {
    let (g, k) = rare();
    let v = agrees(&g, &values(&g, k));
    assert_eq!(v.unreached, BTreeSet::new());
}

/// The values no longer show the condition; the code they came from does.
#[test]
fn a_dropped_rare_side_is_caught() {
    let (g, k) = rare();
    let mut f = values(&g, k);
    let (b, x, y) = (f.live_blocks())
        .find_map(|b| match f.blocks[b].term {
            Term::Br(_, x, y) => Some((b, x, y)),
            _ => None,
        })
        .unwrap();
    let stores = f.blocks[x]
        .effs
        .iter()
        .any(|e| matches!(f.ops[*e], Op::Store(..)));
    f.blocks[b].term = Term::Jump(if stores { y } else { x });
    caught(&g, &f, "0x");
}

/// A loop as long as a word of memory says, which starts as anything.
#[test]
fn a_loop_counted_by_memory_ends() {
    // ldr r1, [r0]; r2 = 0; l: add r2, #1; cmp r2, r1; blo l;
    // str r2, [r0]; bx lr
    let f = code(&[0x6801, 0x2200, 0x3201, 0x428a, 0xd3fc, 0x6002, 0x4770]);
    let (g, k) = cartridge(&[main(), f]);
    let v = checked(&g, &values(&g, k[1]));
    assert_eq!(v.wrong, None);
    assert!(v.runs > 10, "{} {:?}", v.runs, v.skips);
}

/// The line never says more than was seen.
#[test]
fn a_verdict_says_what_it_rests_on() {
    let line = |g: &Game, k| said(g, k).line(&|k| format!("f_{k:x}"));
    let (g, k) = rare();
    let all = line(&g, k);
    assert!(all.starts_with("agrees: "), "{all}");
    assert!(all.ends_with(" runs, in all its code"), "{all}");

    // A square is never 2 more than a multiple of 4. ldr r1, [r0];
    // mul r1, r1; r2 = 3; and r1, r2; cmp r1, #2; beq never; bx lr;
    // never: str r1, [r0]; bx lr
    let f = code(&[
        0x6801, 0x4349, 0x2203, 0x4011, 0x2902, 0xd000, 0x4770, 0x6001, 0x4770,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    let part = line(&g, k[1]);
    assert!(part.starts_with("agrees where it ran: "), "{part}");
    assert!(part.contains("none in 1 of its"), "{part}");

    // A function that calls one with a hole: swi 0x30; bx lr.
    let f = vec![H(0xb500), Bl(2), H(0xbc02), H(0x4708)];
    let (g, k) = cartridge(&[main(), f, code(&[0xdf30, 0x4770])]);
    let rests = line(&g, k[1]);
    let on = format!("; calls f_{:x}, which isn't converted", k[2]);
    assert!(rests.ends_with(&on), "{rests}");
}

/// A run that is cut short is compared up to its last call, and what it was
/// in after that counts as code no run was in.
#[test]
fn what_follows_the_last_compared_call_is_not_reached() {
    // push {lr}; bl f; r1 = 1 << 20; r2 = 0x02000000; l: sub r1, #1;
    // str r1, [r2]; bne l; pop {r0}; bx r0: more steps than a run may have
    let mut f = vec![H(0xb500), Bl(2)];
    f.extend(code(&[
        0x2101, 0x0509, 0x2202, 0x0612, 0x3901, 0x6011, 0xd1fc, 0xbc01, 0x4700,
    ]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4770])]);
    let side: Side = &mut |c, m, i| c.values(m, i);
    let v = check(&g, &values(&g, k[1]), &mut Mem::new(g.rom), 4, 1, side);
    assert_eq!((v.wrong, v.runs), (None, 0));
    assert!(v.parts > 3, "{:?}", v.skips);
    let at = k[1] & !1;
    assert_eq!(v.unreached, BTreeSet::from([at + 6, at + 14, at + 20]));
}

/// Runs end when there has been as much work as there may be, which is no
/// difference, and the verdict says so.
#[test]
fn the_work_for_a_function_is_bounded() {
    let (g, k) = rare();
    let f = values(&g, k);
    let some = |most: u64| {
        let mut m = Mem::new(g.rom);
        m.most = most;
        let side: Side = &mut |c, m, i| c.values(m, i);
        let w = whole(&g);
        let of = (&World::new(&w, &g.devices.words), &view(&g, &f, None));
        let v = compare(of, &mut m, (100, 1), false, &BTreeSet::new(), side);
        assert_eq!(v.wrong, None);
        // And one run more.
        assert!(m.work < most.saturating_add(3000), "{}", m.work);
        v
    };
    let v = some(5000);
    assert!(v.spent && v.runs > 0 && v.runs < 100, "{}", v.runs);
    let line = Said::Agrees(v).line(&|_| String::new());
    assert!(line.contains("; stopped early"), "{line}");
    assert!(!some(u64::MAX).spent);
}

/// A local is as long as what the callee does with its address.
#[test]
fn a_local_reaches_as_far_as_its_callee() {
    // push {lr}; sub sp, #16; r1 = 1; str r1, [sp]; str r1, [sp, #8];
    // ldr r2, [sp, #8]; str r2, [sp, #4]; r0 = sp; bl g; add sp, #16;
    // pop {r0}; bx r0: its third word looks like a variable of its own
    let mut f = code(&[
        0xb500, 0xb084, 0x2101, 0x9100, 0x9102, 0x9a02, 0x9201, 0x4668,
    ]);
    f.push(Bl(2));
    f.extend(code(&[0xb004, 0xbc01, 0x4700]));
    // g: ldr r1, [r0, #8]; str r1, [r0]; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x6881, 0x6001, 0x4770])]);
    let f = values(&g, k[1]);
    assert!(f.objs[0].size >= 12, "{:?}", f.objs);
    agrees(&g, &f);
}

/// An address kept in a word of the frame is still that local's.
#[test]
fn a_local_whose_address_is_kept_is_as_long() {
    // push {lr}; sub sp, #12; r0 = sp; str r0, [sp, #8]; r1 = 1;
    // str r1, [sp, #4]; ldr r0, [sp, #8]; bl g; ldr r0, [sp, #4];
    // r1 = 0x02000000; str r0, [r1]; add sp, #12; pop {r0}; bx r0
    let mut f = code(&[0xb500, 0xb083, 0x4668, 0x9002, 0x2101, 0x9101, 0x9802]);
    f.push(Bl(2));
    f.extend(code(&[
        0x9801, 0x2102, 0x0609, 0x6008, 0xb003, 0xbc01, 0x4700,
    ]));
    // g: r1 = 7; str r1, [r0]; str r1, [r0, #4]; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x2107, 0x6001, 0x6041, 0x4770])]);
    let f = values(&g, k[1]);
    let sizes: Vec<u32> = f.objs.iter().map(|o| o.size).collect();
    assert_eq!(sizes, [8]);
    agrees(&g, &f);
}

/// Code put in RAM is called, not an end.
#[test]
fn a_jump_to_ram_is_a_call() {
    // r1 = 0x02000000; bx r1
    let (g, k) = cartridge(&[main(), code(&[0x2102, 0x0609, 0x4708])]);
    let f = values(&g, k[1]);
    let calls = f.ops.iter().any(|o| matches!(o, Op::Call(To::Ptr(_), _)));
    assert!(calls, "{}", f.text(&|_| None));
    agrees(&g, &f);
}

/// `a[i - 1]` is in `a`, though what is indexed starts before it.
#[test]
fn an_address_before_an_array_is_in_it() {
    // f(i): push {lr}; sub sp, #8; r1 = sp; r2 = 0; strb r2, [r1, #4]; ..
    // the bytes at sp+4 set by g(&sp[4]); r0 = sp + 3 + i; ldrb r0, [r0]
    let mut f = code(&[0xb510, 0xb082, 0x1c04, 0xa801]);
    f.push(Bl(2));
    f.extend(code(&[
        // r0 = sp; add r0, #3; add r0, r4; ldrb r0, [r0]
        0x4668, 0x3003, 0x1900, 0x7800, // add sp, #8; pop {r4}; pop {r1}; bx r1
        0xb002, 0xbc10, 0xbc02, 0x4708,
    ]));
    // g: r1 = 7; str r1, [r0]; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x2107, 0x6001, 0x4770])]);
    let f = values(&g, k[1]);
    let objs: Vec<(i32, u32)> = f.objs.iter().map(|o| (o.off, o.size)).collect();
    assert_eq!(objs, [(-12, 4)], "{}", f.text(&|_| None));
    agrees(&g, &f);
}

/// An argument that only an end the first round can't come to gives back is
/// none.
#[test]
fn what_no_path_reads_is_no_argument() {
    // f(a, b): push {lr}; r3 = 0; l: cmp r3, #2; bhi out; r1 = [r0];
    // r3 += 1; b l; out: r0 = r1; pop {r1}; bx r1
    let (g, k) = cartridge(&[
        main(),
        code(&[
            0xb500, 0x2300, 0x2b02, 0xd802, 0x6801, 0x3301, 0xe7fa, 0x1c08, 0xbc02, 0x4708,
        ]),
    ]);
    let f = values(&g, k[1]);
    assert!(
        f.sig.params.len() < 2 || !f.sig.params[1].read(),
        "{}",
        f.text(&|_| None)
    );
    agrees(&g, &f);
}

/// How far into its argument a function can get, and when nothing says.
#[test]
fn what_a_callee_can_get_at() {
    let (g, k) = cartridge(&[
        main(),
        // ldr r1, [r0, #8]; str r1, [r0]; bx lr
        code(&[0x6881, 0x6001, 0x4770]),
        // str r0, [r1]; bx lr: it keeps the address
        code(&[0x6008, 0x4770]),
        // add r0, r1; ldrb r0, [r0]; bx lr: anywhere
        code(&[0x1840, 0x7800, 0x4770]),
    ]);
    for (k, far) in [(k[1], Some(12)), (k[2], None), (k[3], None)] {
        assert_eq!(crate::frame::within(&g, k, 0, 8), far);
    }
}

/// A wait that is lost before there are values to compare is one the code
/// still has.
#[test]
fn a_wait_lost_early_is_caught() {
    // back: ldr r1, [r0]; cmp r1, #0; beq back; bx lr
    let looks = code(&[0x6801, 0x2900, 0xd0fc, 0x4770]);
    let (g, k) = cartridge(&[main(), looks]);
    let mut f = values(&g, k[1]);
    agrees(&g, &f);
    let is = |f: &Fun, e: usize| matches!(f.ops[e], Op::Call(To::Wait(..), _));
    for b in 0..f.blocks.len() {
        let mut effs = std::mem::take(&mut f.blocks[b].effs);
        effs.retain(|&e| !is(&f, e));
        f.blocks[b].effs = effs;
    }
    caught(&g, &f, "wait");
}

/// f(): `a[1] = g(a[0]); return a[0]`, of `a` at 0x02000000, and what `g` is.
fn keeps(g: &[u16]) -> (Game, Vec<u32>) {
    // push {r4, lr}; r4 = 0x02000000; ldr r0, [r4]; bl g; str r0, [r4, #4];
    // ldr r0, [r4]; pop {r4}; pop {r1}; bx r1
    let mut f = code(&[0xb510, 0x2402, 0x0624, 0x6820]);
    f.push(Bl(2));
    f.extend(code(&[0x6060, 0x6820, 0xbc10, 0xbc02, 0x4708]));
    cartridge(&[main(), f, code(g)])
}

/// Every run gets the answers that the ARM code's made up, whatever it has
/// read until then. (If not, the ARM code's second run doesn't either, and
/// what comes of it passes for junk: no verdict would show it.)
#[test]
fn an_answer_is_the_same_for_every_run() {
    // g: ldr r1, [r0]; adds r0, r1, #1; bx lr
    let (g, k) = keeps(&[0x6801, 0x1c48, 0x4770]);
    let mut f = values(&g, k[1]);
    // One that reads more than the code does before it calls.
    for o in (0..32).step_by(4) {
        let a = f.add(Op::Const(0x0200_0000 + o));
        let l = f.add(Op::Load(W::W, a));
        f.blocks[0].effs.insert(0, l);
    }
    agrees(&g, &f);
    let mut wrote = 0;
    let v = check(&g, &f, &mut Mem::new(g.rom), 40, 1, &mut |c, m, i| {
        let r = c.values(m, i)?;
        if !i.real {
            let all = |g: &[Gave]| -> Vec<_> {
                let one = |g: &Gave| (g.to, g.gives.clone(), g.puts.clone());
                g.iter().map(one).collect()
            };
            assert_eq!(all(&r.0.gave), all(&i.gave));
            wrote += !i.gave[0].puts.is_empty() as usize;
        }
        Ok(r)
    });
    assert_eq!(v.wrong, None);
    assert!(wrote > 0);
}

/// On another way through the function the same call may be another
/// function's, and what the first gave is not for that.
#[test]
fn an_answer_is_for_who_gave_it() {
    let (g, k) = keeps(&[0x2001, 0x4770]);
    let f = values(&g, k[1]);
    let mut seen = 0;
    check(&g, &f, &mut Mem::new(g.rom), 8, 1, &mut |c, m, i| {
        let mut gave = |to: u32| {
            let given = Gave {
                to,
                gives: vec![0x1234_5678],
                puts: vec![(0x0200_0100, 0x5a)],
            };
            let i = Input {
                gave: vec![given],
                real: false,
                ..i.clone()
            };
            let t = c.values(m, &i).unwrap().0;
            m.reset();
            (t.gave[0].to, t.gave[0].gives[0], t.gave[0].puts.len())
        };
        let to = k[2] | 1;
        assert_eq!(gave(to), (to, 0x1234_5678, 1));
        let other = gave(k[1] | 1);
        assert_eq!(other.0, to);
        assert_ne!(other.1, 0x1234_5678);
        seen += 1;
        c.values(m, i)
    });
    assert!(seen > 0);
}

/// A callee that writes past the local it is given, over what its caller
/// saved, leaves nothing to compare.
#[test]
fn a_run_past_a_local_is_not_compared() {
    // f(i): push {r4, lr}; sub sp, #8; r4 = r0; r1 = r0; r0 = sp; bl g;
    // ldr r0, [sp]; r0 += r4; add sp, #8; pop {r4}; pop {r1}; bx r1
    let mut f = code(&[0xb510, 0xb082, 0x1c04, 0x1c01, 0x4668]);
    f.push(Bl(2));
    f.extend(code(&[0x9800, 0x1900, 0xb002, 0xbc10, 0xbc02, 0x4708]));
    // g(p, i): strb r1, [r0, r1]; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x5441, 0x4770])]);
    let v = agrees(&g, &values(&g, k[1]));
    let past = v.skips.keys().filter(|s| s.contains("goes past a local"));
    assert_eq!(past.count(), 1, "{:?}", v.skips);
}

/// What only ever is what a call left is nothing, also round a loop with two
/// ways through it.
#[test]
fn a_loop_variable_nothing_sets_is_undefined() {
    // push {r4, r5, lr}; r4 = r0; bl g; r5 = 3; l: cmp r5, #1; beq skip;
    // bl g; skip: r5 -= 1; bne l; r3 = [r4]; r0 = r4; bl (bx r3);
    // pop {r4, r5}; pop {r0}; bx r0
    let mut f = vec![H(0xb530), H(0x1c04), Bl(2), H(0x2503), H(0x2d01)];
    f.extend([H(0xd001), Bl(2), H(0x3d01), H(0xd1f9), H(0x6823)]);
    f.extend([H(0x1c20), Bl(3), H(0xbc30), H(0xbc01), H(0x4700)]);
    let (g, k) = cartridge(&[main(), f, code(&[0x4770]), code(&[0x4718])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    // Else it would pass r1, too.
    assert_eq!(by_pointer(&f).map(|c| c.1).collect::<Vec<_>>(), [1]);
}

/// `<` is `<=` of two values that an earlier branch told apart: no fault.
#[test]
fn no_fault_where_two_values_are_told_apart() {
    use crate::faults::Fault;
    // cmp r0, r1; (beq e); blt y; r0 = 1; bx lr; .; y: r0 = 2; bx lr;
    // e: r0 = 3; bx lr
    let places = |first: u16| {
        let f = [
            0x4288, first, 0xdb02, 0x2001, 0x4770, 0x46c0, 0x2002, 0x4770, 0x2003, 0x4770,
        ];
        let (g, k) = cartridge(&[main(), code(&f)]);
        let f = values(&g, k[1]);
        agrees(&g, &f);
        Fault::LessOrEqual.places(&g, &f).len()
    };
    assert_eq!((places(0x46c0), places(0xd005)), (1, 0));
}

/// What every caller gives a function needs nobody's word.
#[test]
fn what_all_callers_give_is_so() {
    // f: push {lr}; r0 = 0x02000000; r1 = 1; r1 = -r1; bl g; r0 = ..;
    // r1 = `n`; bl g; pop {r0}; bx r0
    let game = |n: u16, kept: bool| {
        let mut f = code(&[0xb500, 0x2002, 0x0600, 0x2101, 0x4249]);
        f.push(Bl(2));
        f.extend(code(&[0x2002, 0x0600, 0x2100 | n]));
        f.push(Bl(2));
        f.extend(code(&[0xbc01, 0x4700]));
        // g(p, n): str r1, [r0]; bx lr
        let mut g = code(&[0x6001, 0x4770]);
        if kept {
            g.push(Word(2));
        }
        told(&[main(), f, g], |at| {
            let g = at[2];
            format!(
                "[function.0x{g:08x}]\nparam.1.type = {{ is = \"s8\", by = \"decompilation\" }}\n"
            )
        })
    };
    let (g, k) = game(127, false);
    fine(&g, k[2]);
    for (n, kept) in [(128, false), (127, true)] {
        let (g, k) = game(n, kept);
        let fact = format!("function 0x{:08x} param.1 is s8", k[2] & !1);
        only_if(&g, k[2], &fact);
    }
}

/// A function's address is one at every byte, also in what could be packed
/// (LZ77): a struct or a script can look so.
#[test]
fn an_address_at_any_byte_is_one() {
    let (g, k) = cartridge(&[main(), code(&[0x4770])]);
    let holds = |before: usize, at: u32| {
        let mut rom = g.rom.to_vec();
        rom.resize(rom.len().next_multiple_of(4), 0);
        let from = 0x0800_0004 + rom.len() as u32;
        rom.extend(from.to_le_bytes());
        // 32 bytes unpacked: 8 as they are, then 24 that are those again.
        rom.extend([0x10, 32, 0, 0, 0]);
        rom.extend(&[1, 2, 3][..before]);
        rom.extend(at.to_le_bytes());
        rom.extend(&[4, 5, 6][..4 - before.max(1)]);
        rom.extend([0xff, 0xf0, 7, 0x30, 7]);
        rom.resize(rom.len() + 32, 0);
        crate::callers::held(&rom, g.blocks).contains(&k[1])
    };
    for before in 0..4 {
        assert!(holds(before, k[1]), "{before}");
    }
    assert!(!holds(0, k[1] + 2));
}

/// A load or store off its alignment does in every level what the CPU does,
/// which the interpreter has from hardware tests.
#[test]
fn off_its_alignment_is_as_the_cpu_has_it() {
    // f(i): r1 = =0x02000010; r0 <<= 0; r2 = [r1, r0]; ..: each access with
    // `i` as it comes, so at every alignment.
    for (op, w, sign) in [
        (0x5808u16, W::W, false), // ldr r0, [r1, r0]
        (0x5a08, W::H, false),    // ldrh
        (0x5e08, W::H, true),     // ldrsh
        (0x5c08, W::B, false),    // ldrb
    ] {
        let mut mem = Mem::new(&[]);
        for a in 0x0200_0010..0x0200_0018 {
            mem.put(a, 0x80 + (a as u8 & 15));
        }
        for i in 0..4 {
            let mut cpu = armv4t::interp::Cpu {
                cpsr: 0x3f,
                ..Default::default()
            };
            (cpu.r[0], cpu.r[1], cpu.pc) = (i, 0x0200_0010, 0x0300_0000);
            mem.store(W::H, cpu.pc, op as u32);
            cpu.step(&mut mem);
            let ours = mem.register(w, 0x0200_0010 + i, sign);
            // The values widen it by themselves.
            let ours = if sign { ours as i16 as u32 } else { ours };
            assert_eq!(cpu.r[0], ours, "{op:#x} at {i}");
        }
    }
}

/// f(n, p): over `p`, which is in words, in steps of 2 bytes: `op` is a load
/// into r3 or a store of r3 at r1.
fn steps(op: u16) -> (Game, u32) {
    // push {lr}; r2 = 0; l: op; r2 += r3; r1 += 2; r0 -= 1; bgt l;
    // r0 = r2; pop {r1}; bx r1
    let f = [
        0xb500, 0x2200, op, 0x18d2, 0x3102, 0x3801, 0xdcfa, 0x1c10, 0xbc02, 0x4708,
    ];
    let (g, k) = told(&[main(), code(&f)], |at| {
        format!(
            "[function.0x{:08x}]\nparam.1.type = {{ is = \"u32 *\", by = \"person\" }}\n",
            at[1]
        )
    });
    (g, k[1])
}

/// Runs in which the function itself goes off the alignment are compared
/// like any other, and none is left out.
#[test]
fn a_run_off_its_alignment_is_compared() {
    // ldr r3, [r1]; ldrh; ldrb; str r2, [r1]; strh
    for op in [0x680bu16, 0x880b, 0x780b, 0x600a, 0x800a] {
        let (g, k) = steps(op);
        let f = values(&g, k);
        let mut off = 0;
        for level in [Level::Values, Level::Tree] {
            let v = match all(&g, &[k], level, 24).remove(0).1 {
                Said::Agrees(v) => v,
                s => panic!("{op:#x}: {s:?}"),
            };
            assert!(v.off.is_empty(), "{op:#x}: {:?}", v.off);
        }
        let v = check(&g, &f, &mut Mem::new(g.rom), 24, 1, &mut |c, m, i| {
            off += c.values(m, i)?.0.events.len();
            c.values(m, i)
        });
        assert_eq!(v.wrong, None);
    }
}

/// Halves read at every byte: one with its sign is the byte there with its,
/// and of one without the low bits of what the CPU has are the print's. For a
/// function that looks at the others it is turned.
#[test]
fn a_half_at_an_odd_address_is_a_byte() {
    // f(n, p): push {r4, lr}; r4 = r2 = 0; l: load r3 from r1; cut; r2 += r3;
    // r1 += 1; r0 -= 1; bgt l; r0 = r2; pop {r4}; pop {r1}; bx r1
    let f = |op: u16, cut: [u16; 2], t: &str| {
        let f = [
            0xb510, 0x2400, 0x2200, op, cut[0], cut[1], 0x18d2, 0x3101, 0x3801, 0xdcf8, 0x1c10,
            0xbc10, 0xbc02, 0x4708,
        ];
        let (g, k) = told(&[main(), code(&f)], |at| {
            format!(
                "[function.0x{:08x}]\nparam.1.type = {{ is = \"{t} *\", by = \"person\" }}\n",
                at[1]
            )
        });
        all(&g, &[k[1]], Level::Tree, 24).remove(0).1
    };
    const NOP: u16 = 0x46c0;
    // ldrsh r3, [r1, r4]; ldrh r3, [r1]; lsls r3, r3, #16; lsrs r3, r3, #16
    let (signed, plain, low) = (0x5f0b, 0x880b, [0x041b, 0x0c1b]);
    for (op, cut, t) in [(signed, [NOP; 2], "s16"), (plain, low, "u16")] {
        let said = f(op, cut, t);
        assert!(matches!(said, Said::Agrees(_)), "{op:#x}: {said:?}");
    }
    let said = f(plain, [NOP; 2], "u16");
    assert!(matches!(said, Said::Agrees(_)), "{said:?}");
}

/// A word that comes unturned is caught, and so is what refers to one.
#[test]
fn a_wrong_turn_is_caught() {
    let (g, k) = steps(0x680b);
    let f = values(&g, k);
    agrees(&g, &f);
    // The multiple below, as it is there.
    let mut cut = f.clone();
    let at = |f: &Fun| (0..f.ops.len()).find(|&v| matches!(f.ops[v], Op::Load(..)));
    let l = at(&cut).unwrap();
    let Op::Load(w, a) = cut.ops[l] else {
        unreachable!()
    };
    let m = cut.add(Op::Const(!3));
    let down = cut.add(Op::Bin(crate::value::Bin::And, a, m));
    cut.ops[l] = Op::Load(w, down);
    caught(&g, &cut, "");
    // A print that has a reference there: f(i, x) puts `x` `i` halves into a
    // table in RAM.
    // r2 = 0x03000000; lsls r0, r0, #1; str r1, [r2, r0]; bx lr
    let half = code(&[0x2203, 0x0612, 0x0040, 0x5011, 0x4770]);
    let (g, k) = told(&[main(), half], |_| {
        "[global.0x03000000]\ntype = { is = \"u16 [8]\", by = \"person\" }\n".into()
    });
    fine(&g, k[1]);
    let mut l = crate::lift::lift(&g, k[1]).unwrap();
    let [S::Store(p, _)] = &mut l.tree.body[..] else {
        unreachable!()
    };
    let to = Place {
        root: Root::Global(0x0300_0000),
        steps: std::mem::take(&mut p.steps),
        ty: Ty::U32,
        bits: None,
        load: Default::default(),
    };
    p.root = Root::Raw(Box::new(X {
        k: K::Addr(Box::new(to)),
        t: T::Ptr(Ty::U32),
    }));
    let v = check_tree(
        &g,
        (l.values, &l.tree),
        &mut Mem::new(g.rom),
        24,
        1,
        &mut |c, m, i| c.tree(m, i),
    );
    let d = v.wrong.expect("nothing caught");
    assert!(d.contains("off its alignment"), "{d}");
}

/// Starts two transfers from a word of RAM and reads their register back
/// after each, and again for as often as it is asked.
fn transfers() -> (Game, u32) {
    let (g, at) = cartridge(&[code(&[
        0xb510, // push {r4, lr}
        0x4c07, // ldr r4, =0x040000d4
        0x4b07, // ldr r3, =0x03000010
        0x2102, // again: movs r1, #2
        0x6018, // back: str r0, [r3]
        0x6023, // str r3, [r4]
        0x2201, // movs r2, #1
        0x60a2, // str r2, [r4, #8]
        0x68a2, // ldr r2, [r4, #8]
        0x3901, // subs r1, #1
        0xdcf8, // bgt back
        0x3801, // subs r0, #1
        0xdcf5, // bgt again
        0xbc10, // pop {r4}
        0xbc01, // pop {r0}
        0x4700, // bx r0
        0x00d4, 0x0400, 0x0010, 0x0300,
    ])]);
    (g, at[0])
}

#[test]
fn a_register_read_back_stays() {
    let (g, k) = transfers();
    let f = values(&g, k);
    agrees(&g, &f);
    let l = crate::lift::lift(&g, k).unwrap();
    let v = check_tree(
        &g,
        (l.values, &l.tree),
        &mut Mem::new(g.rom),
        40,
        1,
        &mut |c, m, i| c.tree(m, i),
    );
    assert_eq!(v.wrong, None);
}

/// What is done with a device is done as often and in the same order, and
/// with memory as it was then.
#[test]
fn what_a_device_sees_is_compared() {
    let (g, k) = transfers();
    let f = values(&g, k);
    let (b, effs) = f
        .live_blocks()
        .map(|b| (b, f.blocks[b].effs.clone()))
        .max_by_key(|b| b.1.len())
        .unwrap();
    // To RAM, the address, the start, the read.
    assert_eq!(effs.len(), 4, "{}", f.text(&|_| None));
    let [ram, from, start, read] = effs[..] else {
        unreachable!()
    };
    for (effs, why) in [
        (vec![ram, from, start], "a load"),
        (vec![ram, from, start, read, read], "a load"),
        (vec![ram, from, read, start], "access 1"),
        (vec![ram, start, from, read], "access 0"),
        (vec![from, start, ram, read], "memory at a store"),
    ] {
        let mut wrong = f.clone();
        wrong.blocks[b].effs = effs;
        let said = checked(&g, &wrong).wrong.expect(why);
        assert!(said.contains(why), "{said}, not {why}");
    }
}

/// Whoever says what a function returns is believed, though nobody reads it.
#[test]
fn a_result_someone_states_is_one() {
    // ldr r1, [r0]; adds r0, r1, #1; bx lr
    let of = |fact: &str| {
        told(&[main(), code(&[0x6801, 0x1c48, 0x4770])], |at| {
            format!("[function.0x{:08x}]\n{fact}", at[1])
        })
    };
    let (g, k) = of("");
    assert_eq!(g.sigs[&k[1]].gives.len(), 0);
    for by in [
        "u32\", by = \"person\"",
        "u8\", by = \"decompilation\"",
        "u32\", by = \"agents\", sure = 90, why = \"w\"",
    ] {
        let (g, k) = of(&format!("returns = {{ is = \"{by} }}\n"));
        assert_eq!(g.sigs[&k[1]].gives.len(), 1, "{by}");
        let said = all(&g, &k[1..], Level::Tree, 24);
        assert!(matches!(said[0].1, Said::Agrees(_) | Said::AgreesIf(_)));
    }
}

/// A device's address may come in an argument, or from memory: what is read
/// through one that nobody knows to be in RAM is read for what reading does.
#[test]
fn a_read_through_an_argument_stays() {
    // main: r0 = 0x04000006; bl f; stays. f: ldrh r1, [r0]; bx lr
    let m = [H(0xb500), H(0x2004), H(0x0600), H(0x3006), Bl(1), H(0xe7fe)];
    let (g, k) = cartridge(&[m.into(), code(&[0x8801, 0x4770])]);
    let given = BTreeSet::from([0x0400_0006]);
    assert_eq!(g.devices.params.get(&(k[1], 0)), Some(&given));
    // f: r0 = [0x03000000]; ldrh r1, [r0]; ldrh r1, [r0]; bx lr
    let by_ram = code(&[0x2003, 0x0600, 0x6800, 0x8801, 0x8801, 0x4770]);
    let (ram, at) = cartridge(&[main(), by_ram]);
    for (g, k, reads) in [(&g, k[1], 1), (&ram, at[1], 2)] {
        let f = values(g, k);
        let load = |f: &Fun, e: &V| matches!(f.ops[*e], Op::Load(W::H, _));
        let kept = f.blocks.iter().flat_map(|b| &b.effs);
        assert_eq!(kept.filter(|e| load(&f, e)).count(), reads);
        fine(g, k);
    }
    // Dropped where a caller passes one.
    let mut cut = values(&g, k[1]);
    cut.blocks.iter_mut().for_each(|b| b.effs.clear());
    caught(&g, &cut, "a device is none");
}

/// A register read in a loop without end.
#[test]
fn a_read_dropped_from_an_endless_loop_is_caught() {
    // r1 = 0x04000000; l: adds r2, r3, #0; ldrh r3, [r1, #6]; b l
    let (g, k) = cartridge(&[main(), code(&[0x2104, 0x0609, 0x1c1a, 0x88cb, 0xe7fc])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    let mut cut = f.clone();
    cut.blocks.iter_mut().for_each(|b| b.effs.clear());
    caught(&g, &cut, "a device is none");
}

/// What is left on the stack in the half nothing wrote is told from what was
/// written in every run, whatever was there.
#[test]
fn what_nothing_set_never_looks_set() {
    // sub sp, #4; mov r1, sp; strh r0, [r1]; ldr r1, [sp]; r0 = 0x03000000;
    // str r1, [r0]; add sp, #4; bx lr
    let half = [
        0xb081, 0x4669, 0x8008, 0x9900, 0x2003, 0x0600, 0x6001, 0xb001, 0x4770,
    ];
    let (g, k) = cartridge(&[main(), code(&half)]);
    let f = values(&g, k[1]);
    let v = check(&g, &f, &mut Mem::new(g.rom), 2000, 1, &mut |c, m, i| {
        c.values(m, i)
    });
    assert_eq!(v.wrong, None);
}

/// Two reads of a register that changes by itself are two things.
#[test]
fn two_reads_that_change_places_are_caught() {
    // r1 = 0x04000000; r2 = 0x03000000; ldrh r0, [r1, #6]; ldrh r3, [r1, #6];
    // strh r0, [r2]; strh r3, [r2, #2]; bx lr
    let (g, k) = cartridge(&[
        main(),
        code(&[
            0x2104, 0x0609, 0x2203, 0x0612, 0x88c8, 0x88cb, 0x8010, 0x8053, 0x4770,
        ]),
    ]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    fine(&g, k[1]);
    let all = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    let loads = all.copied().filter(|&e| matches!(f.ops[e], Op::Load(..)));
    let [a, b] = loads.collect::<Vec<V>>()[..] else {
        unreachable!()
    };
    let mut wrong = f.clone();
    for op in &mut wrong.ops {
        if let Op::Store(_, _, x) = op {
            *x = if *x == a { b } else { a };
        }
    }
    caught(&g, &wrong, "memory at the end");
}

/// An access that is made before a wait instead of after it.
#[test]
fn a_store_moved_past_a_wait_is_caught() {
    // r2 = 0x04000000; l: ldrb r1, [r0]; cmp r1, #0; beq l; strh r1, [r2];
    // strh r1, [r2, #8]; bx lr
    let (g, k) = cartridge(&[
        main(),
        code(&[
            0x2204, 0x0612, 0x7801, 0x2900, 0xd0fc, 0x8011, 0x8111, 0x4770,
        ]),
    ]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    let mut wrong = f.clone();
    let after = wrong.blocks.iter_mut().find(|b| b.effs.len() == 3).unwrap();
    after.effs.rotate_left(1);
    caught(&g, &wrong, "waits at");
}

/// A wait that a loop without end has no more.
#[test]
fn a_wait_lost_from_an_endless_loop_is_caught() {
    // l: ldrb r1, [r0]; cmp r1, #0; beq l; m: b m
    let (g, k) = cartridge(&[main(), code(&[0x7801, 0x2900, 0xd0fc, 0xe7fe])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    let mut wrong = f.clone();
    let Fun { ops, blocks, .. } = &mut wrong;
    for b in blocks {
        b.effs.retain(|e| !matches!(ops[*e], Op::Call(..)));
    }
    caught(&g, &wrong, "waits at");
}

/// The line on `k`.
fn line(g: &Game, k: u32) -> String {
    said(g, k).line(&|k| format!("{k:x}"))
}

/// Every run that could not be compared is told, with why.
#[test]
fn what_is_left_out_is_told() {
    // f(i): a[i] of a local of 8 bytes beside a saved word, `i` any.
    // push {r4, lr}; sub sp, #8; r4 = r0; mov r0, sp; bl g; mov r0, sp;
    // adds r0, r4; ldrb r0, [r0]; add sp, #8; pop {r4}; pop {r1}; bx r1
    let mut f = code(&[0xb510, 0xb082, 0x1c04, 0x4668]);
    f.push(Bl(2));
    f.extend(code(&[
        0x4668, 0x1900, 0x7800, 0xb002, 0xbc10, 0xbc02, 0x4708,
    ]));
    // g(p): p[0] = p[1] = 7
    let (g, k) = cartridge(&[main(), f, code(&[0x2107, 0x6001, 0x6041, 0x4770])]);
    // An index below the local gets at what was on the stack before.
    let (Said::Agrees(v) | Said::AgreesIf(v)) = said(&g, k[1]) else {
        panic!("{}", line(&g, k[1]))
    };
    let n: usize = v.skips.values().sum();
    assert!(n > 0);
    let told = format!("; {n} more runs can't be compared: runs past an object of its frame (");
    assert!(line(&g, k[1]).contains(&told), "{}", line(&g, k[1]));
    // And one that gets out of the RAM it is in, where the print stops.
    assert!(v.astray > 0);
    let told = format!("; in {} of them an index goes out of", v.astray);
    assert!(line(&g, k[1]).contains(&told), "{}", line(&g, k[1]));
}

/// Where what callers pass is taken for all there is, a caller that nobody
/// saw pass it is named.
#[test]
fn a_caller_that_did_not_run_is_named() {
    // f(a): r0 *= r0; r2 = 3; r0 &= r2; cmp r0, #`n`; bne on; r0 = 0x02000000;
    // r1 = 1; bl g; on: pop {r0}; bx r0. No square is 3 more than a multiple
    // of 4.
    let game = |n: u16| {
        let mut f = code(&[
            0xb500,
            0x4340,
            0x2203,
            0x4010,
            0x2800 | n,
            0xd104,
            0x2002,
            0x0600,
            0x2101,
        ]);
        f.push(Bl(2));
        f.extend(code(&[0xbc01, 0x4700]));
        // g(p, n): str r1, [r0]; bx lr
        told(&[main(), f, code(&[0x6001, 0x4770])], |at| {
            let s8 = "param.1.type = { is = \"s8\", by = \"decompilation\" }";
            format!("[function.0x{:08x}]\n{s8}\n", at[2])
        })
    };
    for (n, seen) in [(1, true), (3, false)] {
        let (g, k) = game(n);
        assert!(g.borne.contains(&(k[2], 1)));
        let l = line(&g, k[2]);
        let told = format!("takes what {:x} passes, which no compared run got to", k[1]);
        assert_eq!(l.contains(&told), !seen, "{l}");
    }
}

/// What a verdict rests on goes as deep as the calls a local is lent
/// through: a kept one is no good where the last of them does otherwise.
#[test]
fn what_a_verdict_goes_by_is_as_deep_as_a_local_is_lent() {
    // f: a local of 8 bytes lent to b, which hands it to c, which hands it to
    // d, which loads one of its words.
    let game = |n: u16| {
        let mut f = code(&[0xb500, 0xb082, 0x2107, 0x9101, 0x4668]);
        f.push(Bl(2));
        f.extend(code(&[0xb002, 0xbc01, 0x4700]));
        let on = |to| vec![H(0xb500), Bl(to), H(0xbc01), H(0x4700)];
        let d = code(&[0x6801 | n << 6, 0x2002, 0x0600, 0x6001, 0x4770]);
        cartridge(&[main(), f, on(3), on(4), d])
    };
    let of = |n: u16| {
        let (g, k) = game(n);
        let lent = crate::frame::lent(&g, &values(&g, k[1]));
        let text = |k: u32| values(&g, k).text(&|_| None);
        let near: Vec<String> = k[1..4].iter().map(|&k| text(k)).collect();
        let goes_by = crate::verdicts::rests(&g, &[k[1]], Level::Tree).remove(&k[1]);
        (near, lent.unwrap(), goes_by.unwrap().key.unwrap())
    };
    let (one, two) = (of(0), of(1));
    assert_eq!(one.0, two.0);
    assert_ne!(one.1, two.1);
    assert_ne!(one.2, two.2);
    assert_eq!(one.2, of(0).2);
}

/// What sees every access, and what only halves go to.
#[test]
fn what_a_device_is() {
    for (at, w, is) in [
        (0x0400_0006, W::H, true),
        (0x0400_0800, W::W, true),
        (0x0400_0400, W::W, false),
        (0x0d00_0000, W::H, true),
        (0x0d00_0000, W::W, false),
        (0x0e00_0000, W::B, true),
        (0x0800_00c4, W::H, true),
        (0x0800_00c4, W::W, false),
    ] {
        assert_eq!(crate::mem::device(at, w), is, "{at:#x} {w:?}");
    }
}

/// q(c, p), with `more` first: loads two bytes of p, in an order that goes by
/// c, and passes p and both to the fourth function.
pub(crate) fn two_ways(more: Vec<I>) -> Vec<I> {
    // `more`; push {r4, r5, lr}; cmp r0, #0; beq other;
    // ldrb r4, [r1, #4]; ldrb r5, [r1, #5]; b both; other: ldrb r4, [r1, #5];
    // ldrb r5, [r1, #4]; both: r0 = r1; then g of r1, r4 and r5, until one
    // gives something but 0: r0 = 1, or else 0; pop {r4, r5}; pop {r1}; bx r1
    let mut f = code(&[0xb530]);
    f.extend(more);
    f.extend(code(&[0x2800, 0xd002, 0x790c, 0x794d, 0xe001]));
    f.extend(code(&[0x794c, 0x790d, 0x1c08]));
    f.push(Bl(3));
    f.extend(code(&[0x2800, 0xd10b, 0x1c20]));
    f.push(Bl(3));
    f.extend(code(&[0x2800, 0xd106, 0x1c28]));
    f.push(Bl(3));
    f.extend(code(&[0x2800, 0xd101, 0x2001, 0xe000, 0x2000]));
    f.extend(code(&[0xbc30, 0xbc02, 0x4708]));
    f
}

/// Two loads through a pointer come in the code's order on both ways, which
/// no tidier print changes: wherever the pointer is from, whatever the runs.
#[test]
fn loads_through_a_pointer_keep_their_order() {
    // r1 = 0x04000000; r0 = 0; bl q; b .
    let given = || {
        let mut f = code(&[0xb500, 0x2104, 0x0609, 0x2000]);
        f.extend([Bl(2), H(0xe7fe)]);
        f
    };
    // r1 = h(); r0 = 0; bl q; b .
    let returned = || vec![H(0xb500), Bl(4), H(0x1c01), H(0x2000), Bl(2), H(0xe7fe)];
    // [0x02000008] = 0x04000000; r1 = 0x02000000; r0 = 0; bl q; b .
    let field = || {
        let mut f = code(&[0xb500, 0x2102, 0x0609, 0x2204, 0x0612, 0x608a, 0x2000]);
        f.extend([Bl(2), H(0xe7fe)]);
        f
    };
    // r0 = 0; bl q; b .
    let asked = || vec![H(0xb500), H(0x2000), Bl(2), H(0xe7fe)];
    for pad in 0..8 {
        // Moves all after it, and so makes other runs.
        let pad = || code(&vec![0x4770; 1 + 2 * pad]);
        // g(n): r2 = 0x02000010; strb r0, [r2, #4]; strb r0, [r2, #5];
        // ldr r0, [r1]; bx lr
        let g = || code(&[0x4a02, 0x7110, 0x7150, 0x6810, 0x4770, 0, 0x0010, 0x0200]);
        // h: r0 = 0x04000000; bx lr
        let h = || code(&[0x2004, 0x0600, 0x4770]);
        for (main, more) in [
            (given(), vec![]),
            (returned(), vec![]),
            (field(), code(&[0x6889])),
            (asked(), vec![H(0x1c04), Bl(4), H(0x1c01), H(0x1c20)]),
        ] {
            let (g, k) = cartridge(&[main, pad(), two_ways(more), g(), h()]);
            let s = said(&g, k[2]);
            let text = crate::lift::text(&g, &crate::lift::lift(&g, k[2]).unwrap()).text;
            assert!(matches!(s, Said::Agrees(_)), "{s:?}\n{text}");
        }
    }
}

/// What is said to be a struct is in memory, by who says so; not where a
/// device's address is seen to get there, nor what only an index that may be 0
/// is added to.
#[test]
fn a_struct_is_in_memory_if_that_is_so() {
    let a = "[struct.A]\nsize = { is = 16, by = \"person\" }\n\
             field.4.type = { is = \"u8\", by = \"person\" }\n\
             field.5.type = { is = \"u8\", by = \"person\" }\n";
    let is = |at: String, by: &str| {
        format!("{at} = {{ is = \"struct A *\", by = \"{by}\", sure = 90, why = \"w\" }}\n{a}")
    };
    let param = |k: &[u32]| is(format!("[function.0x{:08x}]\nparam.1.type", k[1]), "person");
    let agents = |k: &[u32]| is(format!("[function.0x{:08x}]\nparam.1.type", k[1]), "agents");
    let gives = |k: &[u32]| is(format!("[function.0x{:08x}]\nreturns", k[4]), "person");
    let word = |_: &[u32]| is("[global.0x02000008]\ntype".into(), "person");
    let nobody = |_: &[u32]| String::new();
    // `how` r1 gets what q is called with; r0 = 0; bl q; b .
    let with = |how: &[u16]| {
        let mut f = code(&[0xb500]);
        f.extend(code(how));
        f.extend([H(0x2000), Bl(1), H(0xe7fe)]);
        f
    };
    // r1 = h(); then the same.
    let returned = |more: &[u16]| {
        let mut f = vec![H(0xb500), Bl(4), H(0x1c01)];
        f.extend(code(more));
        f.extend([H(0x2000), Bl(1), H(0xe7fe)]);
        f
    };
    // r1 = 0x04000000
    let device = [0x2104, 0x0609];
    // [0x02000008] = 0x04000000
    let put = [0x2102, 0x0609, 0x2204, 0x0612, 0x608a];
    // r1 = [0x02000008]
    let word_of = [0x2102, 0x0609, 0x6889];
    // if r0 isn't 0 r1 is one further
    let on = code(&[0x2800, 0xd000, 0x3110]);
    let own = || vec![H(0x1c04), Bl(4), H(0x1c01), H(0x1c20)];
    type Facts<'a> = &'a dyn Fn(&[u32]) -> String;
    let all: [(Vec<I>, Vec<I>, Facts, bool); 9] = [
        (with(&device), vec![], &param, true),
        (returned(&[]), vec![], &param, true),
        (with(&put), code(&word_of), &word, true),
        (with(&device), on, &param, true),
        (with(&[]), own(), &gives, true),
        // r2 = 0, and r1 is r1 + r2
        (returned(&[0x2200]), code(&[0x1889]), &nobody, true),
        (
            with(&[0x2104, 0x0609, 0x2200]),
            code(&[0x1889]),
            &nobody,
            true,
        ),
        // Nobody knows what is in that word.
        (with(&word_of), vec![], &agents, true),
        (with(&word_of), vec![], &param, false),
    ];
    for (n, (main, more, facts, plain)) in all.into_iter().enumerate() {
        // g(n): r2 = 0x02000010; strb r0, [r2, #4]; strb r0, [r2, #5];
        // ldr r0, [r2]; bx lr
        let g = code(&[0x4a02, 0x7110, 0x7150, 0x6810, 0x4770, 0, 0x0010, 0x0200]);
        // h: r0 = 0x04000000; bx lr
        let h = code(&[0x2004, 0x0600, 0x4770]);
        let (g, k) = told(&[main, two_ways(more), code(&[0x4770]), g, h], facts);
        let f = values(&g, k[1]);
        let order = crate::order::Order::of(&g, &f);
        assert_eq!(order.asked.len() >= 4, plain, "{n}");
        match said(&g, k[1]) {
            Said::Agrees(_) if plain => {}
            Said::AgreesIf(v) if !plain => {
                let at = format!("function 0x{:08x} param.1", k[1] & !1);
                assert_eq!(v.trusts, [format!("{at} is struct A *, in memory")]);
                assert!(v.sure);
            }
            s => panic!("{n}: {s:?}"),
        }
    }
}

/// The same of a pointer loaded from a table or a field: each that says what
/// it is to is named, and where nobody does, or one only guesses, or the
/// code puts a device's address there, the loads keep their order.
#[test]
fn a_struct_from_a_table_is_in_memory_if_that_is_so() {
    let is = |t: &str, by: &str| {
        format!("type = {{ is = \"{t}\", by = \"{by}\", sure = 90, why = \"w\" }}\n")
    };
    let a = "[struct.A]\nsize = { is = 16, by = \"person\" }\nfield.4.".to_string()
        + &is("u8", "person")
        + "field.5."
        + &is("u8", "person");
    let table = |t: &str, by: &str| "[global.0x02000010]\n".to_string() + &is(t, by) + &a;
    let b = "[struct.B]\nsize = { is = 8, by = \"person\" }\nfield.4.".to_string()
        + &is("struct A *", "person");
    let param = |k: u32, by: &str| {
        format!("[function.0x{k:08x}]\nparam.1.") + &is("struct B *", by) + &b + &a
    };
    // q(0, 1); b .; the same with 0x04000000 put in the table's third first.
    let plain = || {
        vec![
            H(0xb500),
            H(0x2102),
            H(0x0609),
            H(0x6809),
            H(0x2000),
            H(0x2201),
            Bl(1),
            H(0xe7fe),
        ]
    };
    let put = || {
        let mut f = code(&[0xb500, 0x2102, 0x0609, 0x3118, 0x2204, 0x0612, 0x600a]);
        f.extend([H(0x2000), H(0x2202), Bl(1), H(0xe7fe)]);
        f
    };
    // r3 = 0x02000010; r1 = [r3, r2 * 4]
    let entry = || code(&[0x2302, 0x061b, 0x3310, 0x0092, 0x5899]);
    // The same of 8 bytes each, and 4 on.
    let inside = || code(&[0x2302, 0x061b, 0x3310, 0x00d2, 0x189b, 0x6859]);
    // r1 = [r1, #4]
    let field = || code(&[0x6849]);
    // Where r0 isn't 0, r1 = r2; r1 = [0x02000020]; r1 = r2 & !3.
    let other = || code(&[0x2800, 0xd000, 0x1c11]);
    let word = || code(&[0x2302, 0x061b, 0x3320, 0x2800, 0xd000, 0x6819]);
    let masked = || code(&[0x2303, 0x2800, 0xd001, 0x439a, 0x1c11]);
    let args = |k: u32, all: &[(usize, &str)]| {
        let one = |(n, by): &(usize, &str)| format!("param.{n}.") + &is("struct A *", by);
        let all: String = all.iter().map(one).collect();
        format!("[function.0x{k:08x}]\n") + &all + &a
    };
    let ap = |n: usize| format!("param.{n} is struct A *, in memory");
    let t = "global 0x02000010 is";
    let bp = "struct B field.0x4 is struct A *, in memory";
    type Facts<'a> = &'a dyn Fn(u32) -> String;
    type Row<'a> = (Vec<I>, Vec<I>, Facts<'a>, Vec<String>);
    let all: [Row; 16] = [
        (
            plain(),
            entry(),
            &|_| table("struct A *[4]", "person"),
            vec![format!("{t} struct A *[4], in memory")],
        ),
        (
            plain(),
            entry(),
            &|_| table("struct A *[4]", "guess"),
            vec![],
        ),
        (
            put(),
            entry(),
            &|_| table("struct A *[4]", "person"),
            vec![],
        ),
        (
            plain(),
            inside(),
            &|_| table("struct B[4]", "person") + &b,
            vec![format!("{t} struct B[4], in memory"), bp.to_string()],
        ),
        (
            put(),
            inside(),
            &|_| table("struct B[4]", "person") + &b,
            vec![],
        ),
        (
            plain(),
            field(),
            &|k| param(k, "person"),
            vec![
                "param.1 is struct B *, in memory".to_string(),
                bp.to_string(),
            ],
        ),
        // Given 0x02000000, which is in memory: what is in it is still by what
        // the argument is said to be to.
        (
            vec![
                H(0xb500),
                H(0x2102),
                H(0x0609),
                H(0x2000),
                H(0x2201),
                Bl(1),
                H(0xe7fe),
            ],
            field(),
            &|k| param(k, "person"),
            vec![
                "param.1 is struct B *, in memory".to_string(),
                bp.to_string(),
            ],
        ),
        (plain(), field(), &|k| param(k, "agents"), vec![]),
        // (r0 ? r1 : 0) + r2 * 16 may be anywhere; + 16 isn't a device's.
        (
            plain(),
            code(&[0x2800, 0xd100, 0x2100, 0x0113, 0x18c9]),
            &|k| args(k, &[(1, "person")]),
            vec![],
        ),
        (
            plain(),
            code(&[0x2800, 0xd100, 0x2100, 0x3110]),
            &|k| args(k, &[(1, "person")]),
            vec![ap(1)],
        ),
        // The same of the first field: what it is at is p itself.
        (
            plain(),
            code(&[0x6809]),
            &|k| {
                param(k, "person").replace(
                    "field.4.type = { is = \"struct",
                    "field.0.type = { is = \"struct",
                )
            },
            vec![
                "param.1 is struct B *, in memory".to_string(),
                bp.replace("0x4", "0x0"),
            ],
        ),
        // One of two, and nobody says what the other is.
        (plain(), other(), &|k| args(k, &[(1, "person")]), vec![]),
        (plain(), word(), &|k| args(k, &[(1, "person")]), vec![]),
        (
            plain(),
            masked(),
            &|k| args(k, &[(1, "person"), (2, "person")]),
            vec![],
        ),
        (
            plain(),
            other(),
            &|k| args(k, &[(1, "person"), (2, "guess")]),
            vec![],
        ),
        (
            plain(),
            other(),
            &|k| args(k, &[(1, "person"), (2, "person")]),
            vec![ap(1), ap(2)],
        ),
    ];
    for (n, (main, more, facts, trusts)) in all.into_iter().enumerate() {
        let g = code(&[0x4a02, 0x7110, 0x7150, 0x6810, 0x4770, 0, 0x0010, 0x0200]);
        let q = two_ways(more);
        let (g, k) = told(&[main, q, code(&[0x4770]), g], |k| facts(k[1]));
        let v = match said(&g, k[1]) {
            Said::Agrees(_) => vec![],
            Said::AgreesIf(v) => v.trusts,
            s => panic!("{n}: {s:?}"),
        };
        assert_eq!(v.len(), trusts.len(), "{n}: {v:?}");
        for t in &trusts {
            assert!(v.iter().any(|v| v.ends_with(t.as_str())), "{n}: {v:?}");
        }
    }
}

/// A tree that loads through some pointer in another order than the code, or
/// not as often, says so whatever its runs show.
#[test]
fn a_load_moved_is_told_from_the_tree() {
    // f(p): ldrb r1, [r0]; ldrb r2, [r0, #1]; r3 = 0x03000000;
    // strb r1, [r3]; strb r2, [r3, #1]; bx lr
    let f = code(&[0x7801, 0x7842, 0x2303, 0x061b, 0x7019, 0x705a, 0x4770]);
    let (g, k) = cartridge(&[vec![H(0xb500), H(0x6800), Bl(1), H(0xe7fe)], f]);
    let l = crate::lift::lift(&g, k[1]).unwrap();
    assert!(!l.tree.moved.any());
    let moved = |p: &Prog| crate::order::Order::of(&g, l.values).moved(p).loads;
    assert!(!moved(&l.tree));
    let loads = |s: &S| matches!(s, S::Let(_, x) | S::Store(_, x) if !matches!(x.k, K::Var(_)));
    let at: Vec<usize> = (0..l.tree.body.len())
        .filter(|&i| loads(&l.tree.body[i]))
        .collect();
    let (a, b) = (at[0], at[1]);
    let changed = |how: &dyn Fn(&mut Vec<S>)| {
        let mut p = l.tree.clone();
        how(&mut p.body);
        p
    };
    let swapped = changed(&|s| s.swap(a, b));
    for p in [
        &swapped,
        &changed(&|s| drop(s.remove(a))),
        &changed(&|s| s.insert(a, s[a].clone())),
        // Perhaps not at all.
        &changed(&|s| {
            let one = s.remove(a);
            s.insert(a, S::Block(9, vec![one]));
            s.insert(a, S::Loop(8, vec![S::Break(8)]));
            let two = s.remove(b + 1);
            let c = X {
                k: K::Var(0),
                t: T::U32,
            };
            s.insert(b + 1, S::If(c, vec![two], vec![]));
        }),
    ] {
        assert!(moved(p), "{:?}", p.body);
    }
    // f(p, n): r3 = 0x03000000; l: ldrb r2, [r0]; strb r2, [r3]; sub r1, #1;
    // cmp r1, #0; bne l; if r2 is 0 ldrb r2, [r0, #1] for nobody; bx lr
    let f = code(&[
        0x2303, 0x061b, 0x7802, 0x701a, 0x3901, 0x2900, 0xd1fa, 0x2a00, 0xd100, 0x7842, 0x4770,
    ]);
    let (g2, k) = cartridge(&[vec![H(0xb500), H(0x6800), Bl(1), H(0xe7fe)], f]);
    let l2 = crate::lift::lift(&g2, k[1]).unwrap();
    assert!(!l2.tree.moved.any());
    // Once more in each round, and not at all where the code only may.
    fn round(s: &mut [S]) -> Option<&mut Vec<S>> {
        s.iter_mut().find_map(|s| match s {
            S::Loop(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => Some(a),
            _ => None,
        })
    }
    let read = |s: &S| {
        let mut any = false;
        let mut is = |x: &X| any |= matches!(x.k, K::Read(_));
        if let S::Let(_, x) | S::Set(_, x) = s {
            crate::prog::walk(x, &mut is);
        }
        any
    };
    let mut twice = l2.tree.clone();
    let a = round(&mut twice.body).unwrap();
    let at = a.iter().position(read).unwrap();
    a.insert(at, a[at].clone());
    let mut gone = l2.tree.clone();
    let at = gone.body.iter().position(|s| matches!(s, S::If(..)));
    gone.body.remove(at.unwrap());
    for p in [&twice, &gone] {
        let m = crate::order::Order::of(&g2, l2.values).moved(p);
        assert!(m.loads && !m.calls && !m.past, "{m:?} {:?}", p.body);
    }
    // Once more in front of its loop, which makes one more than the code has.
    let mut before = l2.tree.clone();
    let one = round(&mut before.body).unwrap();
    let one = one[one.iter().position(read).unwrap()].clone();
    let at = before
        .body
        .iter()
        .position(|s| round(&mut [s.clone()]).is_some());
    before.body.insert(at.unwrap(), one.clone());
    // f(p, n): the same loop, then m: sub r2, #1; cmp r2, #0; bne m; bx lr
    let f = code(&[
        0x2303, 0x061b, 0x7802, 0x701a, 0x3901, 0x2900, 0xd1fa, 0x3a01, 0x2a00, 0xd1fc, 0x4770,
    ]);
    let (g3, k) = cartridge(&[vec![H(0xb500), H(0x6800), Bl(1), H(0xe7fe)], f]);
    let l3 = crate::lift::lift(&g3, k[1]).unwrap();
    assert!(!l3.tree.moved.any());
    // What is loaded in one loop, in each round of the next.
    let mut next = l3.tree.clone();
    let one = round(&mut next.body).unwrap();
    let one = one[one.iter().position(read).unwrap()].clone();
    let last = next.body.iter_mut().rev();
    let mut last = last.filter_map(|s| round(std::slice::from_mut(s)));
    last.next().unwrap().insert(0, one);
    for (g, l, p) in [(&g2, &l2, &before), (&g3, &l3, &next)] {
        let m = crate::order::Order::of(g, l.values).moved(p);
        assert!(m.loads && !m.calls && !m.past, "{m:?} {:?}", p.body);
    }
    let p = Prog {
        moved: crate::order::Moved {
            loads: true,
            ..Default::default()
        },
        ..swapped
    };
    let v = check_tree(
        &g,
        (l.values, &p),
        &mut Mem::new(g.rom),
        24,
        1,
        &mut |c, m, i| c.tree(m, i),
    );
    assert_eq!(v.wrong, None);
    assert_eq!(v.trusts, ["no pointer it loads through is to a device"]);
    assert!(!v.sure);
}

/// What a call leaves in r2, or as it was there, is what the machine has: who
/// reads it on some way is given it.
#[test]
fn what_a_call_left_on_some_way_is_given() {
    // f(a): push {r4, lr}; r4 = r0; h(); if r4 isn't 0, r2 = 1;
    // [0x03000000] = r2; pop {r4}; pop {r0}; bx r0
    let mut f = vec![H(0xb510), H(0x1c04), Bl(2)];
    let then = [
        0x2c00, 0xd000, 0x2201, 0x2303, 0x061b, 0x601a, 0xbc10, 0xbc01, 0x4700,
    ];
    f.extend(code(&then));
    let (g, k) = cartridge(&[main(), f, code(&[0x4770])]);
    fine(&g, k[1]);
    assert!(!printed(&g, k[1]).contains("uninit()"));
    // f(a, b, c): push {lr}; if b isn't 0, h(); [0x03000000] = r2: c, or what
    // h left, which is c too.
    let mut f = vec![H(0xb500), H(0x2900), H(0xd001), Bl(2)];
    f.extend(code(&[0x2303, 0x061b, 0x601a, 0xbc01, 0x4700]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4770])]);
    fine(&g, k[1]);
    let t = printed(&g, k[1]);
    assert!(!t.contains("uninit()"), "{t}");
}

/// A register that only some ways set, last before a call through a pointer,
/// may be an argument: only who knows how many that passes knows.
#[test]
fn an_argument_set_on_some_ways_is_told() {
    // f(a): push {r4, r5, lr}; r4 = r0; h(); r5 = [0x02000000]; if r4 isn't
    // 0, r1 = 7; r0 = 1; lr = pc + 1 or so; r5(..); pop {r4, r5}; pop {r0};
    // bx r0. And v: bx r5.
    let mut f = vec![H(0xb530), H(0x1c04), Bl(2)];
    f.extend(code(&[
        0x2502, 0x062d, 0x682d, 0x2c00, 0xd000, 0x2107, 0x2001,
    ]));
    f.push(Bl(3));
    f.extend(code(&[0xbc30, 0xbc01, 0x4700]));
    let all = [main(), f, code(&[0x4770]), code(&[0x4728])];
    let at = |k: &[u32]| (k[1] & !1) + 22;
    let passes = |n: usize, by: &str| {
        let (n, by) = (n, by.to_string());
        move |k: &[u32]| {
            format!(
                "[function.0x{:08x}]\ncall.0x{:08x}.passes = {{ is = {n}, by = \"{by}\" }}\n",
                k[1] & !1,
                at(k)
            )
        }
    };
    let (g, k) = told(&all, |_| String::new());
    let Said::AgreesIf(v) = said(&g, k[1]) else {
        panic!("a plain yes, or no");
    };
    let what = format!("call.0x{:08x} passes no more than 1", at(&k));
    assert_eq!((v.trusts, v.sure), (vec![what], false));
    let (g, k) = told(&all, passes(1, "person"));
    let Said::AgreesIf(v) = said(&g, k[1]) else {
        panic!("a plain yes, or no");
    };
    let what = format!("call.0x{:08x} passes 1", at(&k));
    assert_eq!((v.trusts, v.sure), (vec![what], true));
    // It is passed where someone says so.
    let (g, k) = told(&all, passes(2, "person"));
    let t = printed(&g, k[1]);
    assert!(t.contains("&[1, v"), "{t}");
}

/// Where the pointer is from a table in the cartridge, all it may call is
/// known, and so is whether any of it takes that argument.
#[test]
fn an_argument_is_what_a_table_has_take_it() {
    // one(a), two(a, b) and one that goes who knows where.
    let one = || code(&[0x2303, 0x061b, 0x6018, 0x4770]);
    let two = || code(&[0x2303, 0x061b, 0x1840, 0x6018, 0x4770]);
    // A table of `own`, then something else, which g mentions: `next`.
    let game = |own: Vec<I>, next: Vec<I>, mentioned: bool| {
        let n = own.len() as u32;
        let make = |at: u32| {
            // f(a, i): push {r4, r5, lr}; r4 = r0; r5 = r1; h(); r3 = table;
            // r5 = [r3, r5 * 4]; if r4 isn't 0, r1 = 7; r0 = 1; r5(..);
            // pop {r4, r5}; pop {r0}; bx r0. v: bx r5
            let mut f = vec![H(0xb530), H(0x1c04), H(0x1c0d), Bl(2)];
            f.extend(code(&[
                0x4b06, 0x00ad, 0x595d, 0x2c00, 0xd000, 0x2107, 0x2001,
            ]));
            f.push(Bl(3));
            f.extend(code(&[0xbc30, 0xbc01, 0x4700, 0]));
            f.extend(code(&[at as u16, (at >> 16) as u16]));
            // g(): r0 = `next`; bx lr
            let to = at + 4 * n * mentioned as u32;
            let g = code(&[0x4800, 0x4770, to as u16, (to >> 16) as u16]);
            let table = own.iter().chain(&next).copied().collect();
            // puts(): [0x03000000] = r4
            let puts = code(&[0x2303, 0x061b, 0x601c, 0x4770]);
            let v = code(&[0x4728]);
            // sets(): r4 = 1; bx lr
            let sets = code(&[0x2401, 0x4770]);
            let all = [main(), f, code(&[0x4770]), v, one(), two(), g, puts, sets];
            cartridge(&[&all[..], &[table]].concat())
        };
        let at = make(0x0800_0000).1[9] & !1;
        make(at)
    };
    const ONE: I = Word(4);
    const TWO: I = Word(5);
    const PUTS: I = Word(7);
    const SETS: I = Word(8);
    let none = || vec![H(1), H(0)];
    let cut = |(g, k): (Game, Vec<u32>)| {
        let t = printed(&g, k[1]);
        match said(&g, k[1]) {
            Said::Agrees(_) => (false, t),
            Said::AgreesIf(v) => {
                assert!(!v.sure, "{v:?}");
                let all = v.trusts.iter();
                (all.clone().any(|t| t.ends_with("passes no more than 1")), t)
            }
            s => panic!("{s:?}\n{t}"),
        }
    };
    // None takes it: it is nobody's.
    let (named, t) = cut(game(vec![ONE, ONE], none(), true));
    assert!(!named && t.contains("&[1]") && !t.contains("= 7"), "{t}");
    // One does, and it is passed.
    let (named, t) = cut(game(vec![ONE, TWO], none(), true));
    assert!(!named && t.contains("&[1, "), "{t}");
    // Where it ends isn't told: another table of functions may be more of it,
    // and what is no function isn't called.
    let (named, t) = cut(game(vec![ONE, ONE], vec![TWO, H(1), H(0)], true));
    assert!(named && t.contains("&[1]"), "{t}");
    let (named, t) = cut(game(vec![ONE, ONE], vec![ONE, H(1), H(0)], true));
    assert!(!named && t.contains("&[1]"), "{t}");
    let (named, t) = cut(game(vec![ONE, ONE], none(), false));
    assert!(named && t.contains("&[1]"), "{t}");
    // What takes r4 isn't called so: nobody passes that.
    let (g, k) = game(vec![ONE, PUTS], none(), true);
    let Said::AgreesIf(v) = said(&g, k[1]) else {
        panic!("{:?}", said(&g, k[1]));
    };
    let call = format!("isn't to {:#010x}, which takes r4", k[7]);
    assert!(v.trusts[0].ends_with(&call), "{v:?}");
    // Nor what changes r4, which nobody expects.
    let (g, k) = game(vec![ONE, SETS], none(), true);
    let Said::AgreesIf(v) = said(&g, k[1]) else {
        panic!("{:?}", said(&g, k[1]));
    };
    let call = format!("isn't to {:#010x}, which changes r4", k[8]);
    assert!(v.trusts[0].ends_with(&call), "{v:?}");
}

/// f(a), which fills an array on one way only, lends it to h and stores what
/// is there, after `more` has r0 = that: h is `h`.
fn lends(more: &[u16], h: &[u16]) -> (Game, u32) {
    // f(a): push {lr}; sub sp, #8; if a is odd, [sp] = a; r0 = sp; h(r0);
    // r0 = [sp]; `more`; [0x03000000] = r0; add sp, #8; pop {r0}; bx r0.
    let mut f = code(&[0xb500, 0xb082, 0x2101, 0x4208, 0xd000, 0x9000, 0x4668]);
    f.extend([Bl(2), H(0x9800)]);
    f.extend(code(more));
    f.extend(code(&[0x2303, 0x061b, 0x6018, 0xb002, 0xbc01, 0x4700]));
    let (g, k) = cartridge(&[main(), f, code(h)]);
    (g, k[1])
}

/// h(p): r1 = 5; [p, #4] = r1; bx lr
const LEAVES: &[u16] = &[0x2105, 0x6041, 0x4770];

/// What is in an array on the stack that not every way fills gets out too,
/// and no variable says so. That something goes by it is told.
#[test]
fn what_was_on_the_stack_before_is_told() {
    let all: [(&str, &[u16], &[u16]); 8] = [
        ("added to", &[0x3001], LEAVES),
        // movs r1, #15; ands r0, r1
        ("masked", &[0x210f, 0x4008], LEAVES),
        // lsls r0, r0, #4
        ("shifted by half a byte", &[0x0100], LEAVES),
        // cmp r0, #5; bne to the next: nothing it does shows that.
        ("compared", &[0x2805, 0xd1ff], LEAVES),
        // r1 = 0x04000000; strh r0, [r1]
        ("given to a device", &[0x2104, 0x0609, 0x8008], LEAVES),
        // ldrb r1, [p]; lsls r1, #24; lsrs r1, #24; cmp r1, #7; bne to the
        // next; and the rest
        (
            "compared by its callee",
            &[],
            &[
                0x7801, 0x0609, 0x0e09, 0x2907, 0xd1ff, 0x2105, 0x6041, 0x4770,
            ],
        ),
        // ldr r1, [p]; lsrs r1, #31; str r1, [p, #4]
        ("cut by its callee", &[], &[0x6801, 0x0fc9, 0x6041, 0x4770]),
        // ldr r1, [p]; lsls r1, #2; cpsr's carry: bcs to the next
        (
            "turned by its callee",
            &[],
            &[0x6801, 0x0089, 0xd2ff, 0x4770],
        ),
    ];
    for (what, more, h) in all {
        let (g, k) = lends(more, h);
        let Said::AgreesIf(v) = said(&g, k) else {
            panic!("{what}: a plain yes, or no: {:?}", said(&g, k));
        };
        let why = ["nothing goes by what was on the stack before"];
        assert_eq!(v.trusts, why, "{what}");
        assert!(v.not_set.is_some_and(|n| n > 0) && !v.sure, "{what} {v:?}");
    }
}

/// What is only carried along from there is the game's own doing: it is said,
/// with how many bytes, and a build may have it.
#[test]
fn what_is_only_carried_is_told_and_no_more() {
    let all: [(&str, &[u16], &[u16], usize); 4] = [
        ("as it is", &[], LEAVES, 4),
        // lsls r0, r0, #16; lsrs r0, r0, #16
        ("half of it", &[0x0400, 0x0c00], LEAVES, 2),
        // ldr r1, [p]; str r1, [p, #4]
        ("by its callee", &[], &[0x6801, 0x6041, 0x4770], 4),
        // ldrb r1, [p]; r2 = 0x02000000; strb r1, [r2]
        (
            "out by its callee",
            &[0x2000],
            &[0x7801, 0x2202, 0x0612, 0x7011, 0x4770],
            1,
        ),
    ];
    for (what, more, h, n) in all {
        let (g, k) = lends(more, h);
        let Said::Agrees(v) = said(&g, k) else {
            panic!("{what}: {:?}", said(&g, k));
        };
        assert_eq!((v.carries, v.not_set), (n, None), "{what}");
        let told = format!("; carries {n} bytes nobody set, as the code does");
        assert!(line(&g, k).contains(&told), "{what} {}", line(&g, k));
    }
    // A print that brings out something else there than the code.
    let (g, k) = lends(&[], LEAVES);
    let mut f = values(&g, k);
    assert!(agrees(&g, &f).carries > 0);
    let (at, to, x) = (0..f.ops.len())
        .find_map(|v| match f.ops[v] {
            Op::Store(W::W, a, x) if f.konst(a) == Some(0x0300_0000) => Some((v, a, x)),
            _ => None,
        })
        .unwrap();
    let one = f.add(Op::Const(1));
    let more = f.add(Op::Bin(crate::value::Bin::Add, x, one));
    f.ops[at] = Op::Store(W::W, to, more);
    let v = checked(&g, &f);
    assert!(v.wrong.is_some() || v.not_set.is_some(), "{v:?}");
}

/// So it does whatever the callees made up do with it: the game's own show it,
/// through a pointer too, and what those store or give back of it is the
/// caller's. What only decides a branch counts.
#[test]
fn what_real_callees_leave_unset_is_told() {
    // f(a): push {lr}; sub sp, #8; if a isn't 0, [sp] = a; r0 = sp; h(r0);
    // `then`; add sp, #8; pop {r0}; bx r0. `more`: with a call in front of the
    // end through a pointer in RAM, which is lent nothing: r3 = [0x03000004];
    // r0 = 1; bl (bx r3)
    let f = |then: &[u16], more: bool| {
        let mut f = vec![H(0xb500), H(0xb082), H(0x2800), H(0xd000), H(0x9000)];
        f.extend([H(0x4668), Bl(2)]);
        f.extend(code(then));
        if more {
            f.extend(code(&[0x2303, 0x061b, 0x685b, 0x2001]));
            f.push(Bl(3));
        }
        f.extend(code(&[0xb002, 0xbc01, 0x4700]));
        f
    };
    // r1 = [p]; and [p] = 5
    let (reads, fills) = (&[0x6801, 0x4770][..], &[0x2105, 0x6001, 0x4770][..]);
    // r1 = [p]; [0x03000000] = r1; and r0 = [p]
    let (stores, gives) = (
        &[0x6801, 0x2203, 0x0612, 0x6011, 0x4770][..],
        &[0x6800, 0x4770][..],
    );
    // [0x03000000] = [sp]; the same of what h gives
    let out = &[0x9800, 0x2303, 0x061b, 0x6018][..];
    let given = &[0x2303, 0x061b, 0x6018][..];
    // if [sp] is 5, or is below it, [0x03000000] = 1
    let is = &[0x9800, 0x2303, 0x061b, 0x2101, 0x2805, 0xd100, 0x6019][..];
    let below = &[0x9800, 0x2303, 0x061b, 0x2101, 0x2805, 0xd200, 0x6019][..];
    let all = [
        ("only read", out, reads, false, true),
        ("is 5", is, reads, true, false),
        ("is below 5", below, reads, true, false),
        ("stored", &[], stores, false, true),
        ("given back", given, gives, false, true),
        ("filled", out, fills, false, false),
        ("filled and is 5", is, fills, false, false),
        ("read for nothing", &[], reads, false, false),
    ];
    let mut wrong = String::new();
    for (what, then, h, told, carried) in all {
        for more in [false, true] {
            let fs = [main(), f(then, more), code(h), code(&[0x4718])];
            let (g, k) = cartridge(&fs);
            let s = said(&g, k[1]);
            let is = match &s {
                Said::AgreesIf(v) if v.not_set.is_some() => Some((true, false)),
                Said::AgreesIf(v) | Said::Agrees(v) => Some((false, v.carries > 0)),
                _ => None,
            };
            if is != Some((told, carried)) {
                wrong += &format!("{what}, {more}: {}\n", s.line(&|_| String::new()));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// What is lent through a pointer is followed where the ROM has it; else the
/// verdict says that nothing shows it is filled.
#[test]
fn what_is_lent_through_a_pointer_is_followed_or_told() {
    // f: push {lr}; sub sp, #8; `r3`; r0 = sp; bl (bx r3);
    // [0x03000000] = [sp]; add sp, #8; pop {r0}; bx r0; h's address
    let f = |r3: &[u16]| {
        let mut f = vec![H(0xb500), H(0xb082)];
        f.extend(code(r3));
        f.extend([H(0x4668), Bl(3)]);
        f.extend(code(&[
            0x9800, 0x2303, 0x061b, 0x6018, 0xb002, 0xbc01, 0x4700,
        ]));
        if f.len() % 2 == 0 {
            f.push(H(0));
        }
        f.push(Word(2));
        f
    };
    // r3 = [pc, #24]; nop; nop
    let (known, ram) = ([0x4b06, 0x46c0, 0x46c0], [0x2303, 0x061b, 0x685b]);
    let (fills, reads) = ([0x2105, 0x6001, 0x4770], [0x6801, 0x4770]);
    // Whether it agrees with all that is lent filled, as far as anyone sees.
    let filled = |r3: &[u16], h: &[u16]| {
        let (g, k) = cartridge(&[main(), f(r3), code(h), code(&[0x4718])]);
        let s = said(&g, k[1]);
        let (Said::Agrees(v) | Said::AgreesIf(v)) = &s else {
            panic!("{s:?}");
        };
        (v.unfilled.is_empty(), s.line(&|_| String::new()))
    };
    assert!(filled(&known, &fills).0);
    let (all, line) = filled(&known, &reads);
    assert!(
        all && line.contains("; carries 4 bytes nobody set"),
        "{line}"
    );
    let (all, line) = filled(&ram, &fills);
    assert!(
        !all && line.contains(" is lent is filled there: "),
        "{line}"
    );
}

/// A tree that loads more at once than the code does rests on that being
/// memory, and is run on no other: what it is given by a callee that says
/// otherwise is left out, and counted.
#[test]
fn a_wider_load_is_told_from_the_tree() {
    // f: push {lr}; bl h; ldrb r1, [r0]; r3 = 0x03000000; strb r1, [r3];
    // pop {r0}; bx r0
    let mut f = vec![H(0xb500), Bl(2)];
    f.extend(code(&[0x7801, 0x2303, 0x061b, 0x7019, 0xbc01, 0x4700]));
    // h: r0 = 0x0d000000; bx lr
    let h = code(&[0x200d, 0x0600, 0x4770]);
    let (g, k) = cartridge(&[main(), f, h]);
    let l = crate::lift::lift(&g, k[1]).unwrap();
    assert!(!l.tree.moved.any());
    fn read(x: &mut X) -> Option<&mut Place> {
        match &mut x.k {
            K::Read(p) => Some(p),
            K::Cast(a) => read(a),
            _ => None,
        }
    }
    let mut p = l.tree.clone();
    let mut all = p.body.iter_mut().filter_map(|s| match s {
        S::Let(_, x) | S::Store(_, x) => read(x),
        _ => None,
    });
    all.next().unwrap().ty = Ty::U16;
    p.moved = crate::order::Order::of(&g, l.values).moved(&p);
    let m = &p.moved;
    assert!(m.loads && !m.calls && !m.past, "{m:?}");
    let mut base = Mem::new(g.rom);
    let side: Side = &mut |c, m, i| c.tree(m, i);
    let v = check_tree(&g, (l.values, &p), &mut base, 24, 1, side);
    assert_eq!(v.wrong, None);
    assert_eq!(v.trusts, ["no pointer it loads through is to a device"]);
    assert!(
        v.skips.keys().any(|s| s.contains("a pointer to a device")),
        "{v:?}"
    );
}

/// Code that stops at what is no instruction shows nothing but the calls it
/// makes before.
#[test]
fn what_only_stops_is_not_checked() {
    let none = [
        // udf
        code(&[0xde00]),
        // cmp r0, #0; beq on; on: udf
        code(&[0x2800, 0xd0ff, 0xde00]),
        // str r1, [r0]; udf
        code(&[0x6001, 0xde00]),
    ];
    for f in none {
        let (g, k) = cartridge(&[main(), f]);
        let s = said(&g, k[1]);
        assert!(matches!(s, Said::NoRun(_)), "{s:?}");
    }
    // push {lr}; bl f; udf
    let calls = vec![H(0xb500), Bl(2), H(0xde00)];
    let (g, k) = cartridge(&[main(), calls, code(&[0x4770])]);
    let line = said(&g, k[1]).line(&|_| String::new());
    assert!(line.starts_with("agrees where it ran: "), "{line}");
}

/// What a loop did last may be done once more right after it, or not at all:
/// either may come after the other in the code too, but not as often.
#[test]
fn a_load_made_again_after_its_loop_is_told() {
    // f(p, q): l: ldrb r2, [r0]; cmp r2, #0; beq end; ldrb r3, [r1];
    // adds r0, #1; cmp r3, #0; bne l; end: bx lr
    let f = code(&[
        0x7802, 0x2a00, 0xd003, 0x780b, 0x3001, 0x2b00, 0xd1f8, 0x4770,
    ]);
    let (g, k) = cartridge(&[vec![H(0xb500), H(0x6800), Bl(1), H(0xe7fe)], f]);
    let l = crate::lift::lift(&g, k[1]).unwrap();
    let [S::While(at, c, a), S::Return(None)] = &l.tree.body[..] else {
        panic!("{:?}", l.tree.body)
    };
    let K::And(one, two) = &c.k else {
        panic!("{c:?}")
    };
    let made = |again: bool| {
        let asks = |no| S::If((**two).clone(), vec![], no);
        let mut round = vec![asks(vec![S::Break(9)])];
        round.extend(a.clone());
        let n = X {
            k: K::Var(1),
            t: T::U32,
        };
        let more = if again { vec![asks(vec![])] } else { vec![] };
        let all = vec![
            S::While(*at, (**one).clone(), round),
            S::If(n, more, vec![]),
        ];
        let mut p = l.tree.clone();
        p.body = vec![S::Block(9, all), S::Return(None)];
        p
    };
    let order = crate::order::Order::of(&g, l.values);
    assert!(!order.moved(&made(false)).any());
    assert!(order.moved(&made(true)).loads);
}

/// A call that a way out of a loop makes before it returns isn't made before
/// the same call after that loop.
#[test]
fn a_call_on_each_way_out_is_made_once() {
    // f(p, n): push {lr}; l: ldrb r2, [r0]; adds r0, #1; cmp r2, #0; beq end;
    // subs r1, #1; bne l; movs r2, #1; end: h(r2); pop {r1}; bx r1
    let mut f = code(&[
        0xb500, 0x7802, 0x3001, 0x2a00, 0xd002, 0x3901, 0xd1f9, 0x2201, 0x1c10,
    ]);
    f.extend([Bl(2), H(0xbc02), H(0x4708)]);
    // h(n): [0x03000000] = n
    let h = code(&[0x2103, 0x0609, 0x6008, 0x4770]);
    let (g, k) = cartridge(&[vec![H(0xb500), H(0x6800), Bl(1), H(0xe7fe)], f, h]);
    let l = crate::lift::lift(&g, k[1]).unwrap();
    let mut p = l.tree.clone();
    let [S::Loop(at, a)] = &mut p.body[..] else {
        panic!("{:?}", p.body)
    };
    let (at, last) = (*at, a.split_off(a.len() - 2));
    assert!(matches!(last[..], [S::Do(_), S::Return(_)]), "{last:?}");
    let n = X {
        k: K::Var(1),
        t: T::U32,
    };
    a.push(S::If(n, last.clone(), vec![S::Break(at)]));
    p.body.extend(last);
    let order = crate::order::Order::of(&g, l.values);
    assert!(!order.moved(&p).any(), "{:?}", p.body);
}

/// What C has no place for: registers and flags that a function reads as they
/// came, more than one that it leaves, and one that it changes and a caller
/// goes by. Each is in the signature, and is passed.
#[test]
fn what_c_has_no_place_for_is_passed() {
    use At::{Flag, Reg};
    // Called by main, what it calls, and what that takes and gives.
    type Case = (Vec<I>, &'static [u16], &'static [At], &'static [At]);
    let all: [Case; 8] = [
        // push {r4, lr}; r4 = 5; bl f; pop {r4}; pop {r1}; bx r1.
        // f: r0 += r4; bx lr
        (
            vec![H(0xb510), H(0x2405), Bl(2), H(0xbc10), H(0xbc02), H(0x4708)],
            &[0x1900, 0x4770],
            &[Reg(0), Reg(4)],
            &[Reg(0)],
        ),
        // push {r4, lr}; bl f; r0 = r4; pop {r4}; pop {r1}; bx r1.
        // f: r4 = r0 + 1; bx lr
        (
            vec![H(0xb510), Bl(2), H(0x1c20), H(0xbc10), H(0xbc02), H(0x4708)],
            &[0x1c44, 0x4770],
            &[Reg(0)],
            &[Reg(4)],
        ),
        // push {lr}; bl f; r0 += r2; r0 += r3; pop {r1}; bx r1.
        // f: r2 = r0 + 1; r3 = r0 + 2; bx lr
        (
            vec![H(0xb500), Bl(2), H(0x1880), H(0x18c0), H(0xbc02), H(0x4708)],
            &[0x1c42, 0x1c83, 0x4770],
            &[Reg(0)],
            &[Reg(2), Reg(3)],
        ),
        // push {lr}; bl f; bcs x; r0 = 7; x: pop {r1}; bx r1.
        // f: cmp r0, #9; bx lr. What it gives back is still in r0 for one way.
        (
            vec![H(0xb500), Bl(2), H(0xd200), H(0x2007), H(0xbc02), H(0x4708)],
            &[0x2809, 0x4770],
            &[Reg(0)],
            &[Reg(0), Flag(2)],
        ),
        // push {lr}; cmp r0, #9; bl f; pop {r1}; bx r1.
        // f: bcs x; r0 += 7; x: bx lr
        (
            vec![H(0xb500), H(0x2809), Bl(2), H(0xbc02), H(0x4708)],
            &[0xd200, 0x3007, 0x4770],
            &[Reg(0), Flag(2)],
            &[Reg(0)],
        ),
        // push {lr}; r12 = r0; bl f; pop {r1}; bx r1. f: r0 = r12; bx lr
        (
            vec![H(0xb500), H(0x4684), Bl(2), H(0xbc02), H(0x4708)],
            &[0x4660, 0x4770],
            &[Reg(12)],
            &[Reg(0)],
        ),
        // push {r4, lr}; r4 = 5; bl f; r0 = r4; pop {r4}; pop {r1}; bx r1.
        // f: cmp r0, #0; bne x; r4 = 3; x: bx lr
        (
            vec![
                H(0xb510),
                H(0x2405),
                Bl(2),
                H(0x1c20),
                H(0xbc10),
                H(0xbc02),
                H(0x4708),
            ],
            &[0x2800, 0xd100, 0x2403, 0x4770],
            &[Reg(0), Reg(4)],
            &[Reg(4)],
        ),
        // push {r4, lr}; r4 = 5; bl f; pop {r4}; pop {r1}; bx r1.
        // f: push {r4, lr}; r0 += r4; pop {r4}; pop {r1}; bx r1
        (
            vec![H(0xb510), H(0x2405), Bl(2), H(0xbc10), H(0xbc02), H(0x4708)],
            &[0xb510, 0x1900, 0xbc10, 0xbc02, 0x4708],
            &[Reg(0), Reg(4)],
            &[Reg(0)],
        ),
    ];
    for (n, (f, callee, takes, gives)) in all.into_iter().enumerate() {
        let (g, k) = cartridge(&[main(), f, code(callee)]);
        let s = &g.sigs[&k[2]];
        let at: Vec<At> = s.params.iter().filter(|p| p.read()).map(|p| p.at).collect();
        assert_eq!((&at[..], &s.gives[..]), (takes, gives), "{n}: {s:?}");
        for &k in &k[1..] {
            let s = said(&g, k);
            let t = values(&g, k).text(&|_| None);
            assert!(
                matches!(s, Said::Agrees(_) | Said::AgreesIf(_)),
                "{n}: {s:?} {t}"
            );
            agrees(&g, &values(&g, k));
        }
        // One of them not passed on, or not given back, is seen.
        let mut cut = values(&g, k[1]);
        for op in &mut cut.ops {
            if let Op::Call(_, a) = op {
                a.pop();
            }
        }
        let wrong = checked(&g, &cut).wrong;
        assert!(
            wrong.as_ref().is_some_and(|w| w.contains("isn't passed")),
            "{n} {wrong:?}"
        );
        let mut cut = values(&g, k[2]);
        for b in &mut cut.blocks {
            if let Term::Ret(r) = &mut b.term
                && let Some(last) = r.last_mut()
            {
                cut.ops.push(Op::Const(0x1234));
                *last = cut.ops.len() - 1;
            }
        }
        assert!(checked(&g, &cut).wrong.is_some(), "{n}");
    }
}

/// An ARM instruction that loads or stores only on a condition, moves its
/// base on by it, or returns by what it loads.
#[test]
fn a_conditional_load_or_store_is_converted() {
    let all: [&[u32]; 7] = [
        // cmp r0, #9; ldrhisb r0, [r1]; ldr r2, [r1, #4]; add r2, r2, r0;
        // mul r0, r2, r0; bx lr
        &[
            0xe350_0009,
            0x81d1_00d0,
            0xe591_2004,
            0xe082_2000,
            0xe000_0092,
            0xe12f_ff1e,
        ],
        // mov ip, sp; push {fp, ip, lr, pc}; cmp r0, #9; sub fp, ip, #4;
        // ldmdbeq fp, {fp, sp, lr}; bxeq lr; mov r0, #5;
        // ldmdb fp, {fp, sp, lr}; bx lr
        &[
            0xe1a0_c00d,
            0xe92d_d800,
            0xe350_0009,
            0xe24c_b004,
            0x091b_6800,
            0x012f_ff1e,
            0xe3a0_0005,
            0xe91b_6800,
            0xe12f_ff1e,
        ],
        // cmp r0, #9; ldrhi r0, [r1]; bx lr
        &[0xe350_0009, 0x8591_0000, 0xe12f_ff1e],
        // cmp r0, #9; strhi r0, [r1], #4; strls r1, [r1, #8]; mov r0, r1;
        // bx lr
        &[
            0xe350_0009,
            0x8481_0004,
            0x9581_1008,
            0xe1a0_0001,
            0xe12f_ff1e,
        ],
        // cmp r0, #9; ldmhi r1, {r0, r1}; add r0, r0, r1; bx lr
        &[0xe350_0009, 0x8891_0003, 0xe080_0001, 0xe12f_ff1e],
        // cmp r0, #9; ldrhi r0, [r1]; bxhi lr; ldr r0, [r1, #4]; bx lr
        &[
            0xe350_0009,
            0x8591_0000,
            0x812f_ff1e,
            0xe591_0004,
            0xe12f_ff1e,
        ],
        // cmp r0, #9; ldrhih r0, [r1]; ldrlssb r0, [r1]; bx lr
        &[0xe350_0009, 0x81d1_00b0, 0x91d1_00d0, 0xe12f_ff1e],
    ];
    for (n, arm) in all.into_iter().enumerate() {
        // bx pc; nop; the code
        let mut f = code(&[0x4778, 0x46c0]);
        f.extend(arm.iter().flat_map(|&w| [H(w as u16), H((w >> 16) as u16)]));
        // push {lr}; r1 = 0x02000000; r0 = [r1]; bl; [0x02000000] = r0; stays
        let mut main = code(&[0xb500, 0x2102, 0x0609, 0x6808]);
        main.extend([Bl(1), H(0x2102), H(0x0609), H(0x6008), H(0xe7fe)]);
        let (g, k) = cartridge(&[main, f]);
        // The code in ARM is a function of its own.
        let k = (k[1] & !1) + 4;
        fine(&g, k);
        let f = values(&g, k);
        let v = agrees(&g, &f);
        assert!(v.unreached.is_empty() && v.untaken.is_empty(), "{n} {v:?}");
        for b in f.live_blocks() {
            for &p in &f.blocks[b].phis {
                let Op::Phi(a) = &f.ops[p] else { continue };
                let from: BTreeSet<usize> = a.iter().map(|a| a.0).collect();
                let preds: BTreeSet<usize> = f.preds()[b].iter().copied().collect();
                assert_eq!(from, preds, "{n} {}", f.text(&|_| None));
            }
        }
    }
}

/// A load on a condition is a way like a branch's: where no run took it, or
/// each did, that is told.
#[test]
fn a_conditional_load_no_run_did_is_told() {
    // bx pc; nop; mul r2, r0, r0; and r2, r2, #3: 0 or 1; cmp r2, `n`;
    // ldreq r0, [r1]; bx lr
    let of = |n: u32| {
        let arm = [
            0xe002_0090,
            0xe202_2003,
            0xe352_0000 | n,
            0x0591_0000,
            0xe12f_ff1e,
        ];
        let mut f = code(&[0x4778, 0x46c0]);
        f.extend(
            arm.iter()
                .flat_map(|&w: &u32| [H(w as u16), H((w >> 16) as u16)]),
        );
        let (g, k) = cartridge(&[main(), f]);
        // The code in ARM is a function of its own.
        let k = (k[1] & !1) + 4;
        fine(&g, k);
        (agrees(&g, &values(&g, k)), k + 12)
    };
    let (v, at) = of(2);
    assert_eq!(v.untaken, BTreeSet::from([(at, DONE)]));
    let line = Said::Agrees(v).line(&|_| String::new());
    assert!(line.contains(&format!("{at:#010x}-done")), "{line}");
    assert!(of(1).0.untaken.is_empty());
}

/// bx pc; nop; `arm`, as far as `end`: what it loads. The code in ARM is the
/// function 4 bytes on.
fn in_arm(arm: &[u32], end: &[I]) -> Vec<I> {
    let mut f = code(&[0x4778, 0x46c0]);
    f.extend(arm.iter().flat_map(|&w| [H(w as u16), H((w >> 16) as u16)]));
    f.extend(end);
    f
}

/// Two stacks, and on to `main`, whose call is the one in ARM at `last`.
fn starts(last: u32) -> (Game, u32) {
    let arm = [
        0xe3a0_0012, // mov r0, #0x12
        0xe129_f000, // msr cpsr_fc, r0
        0xe59f_d018, // ldr sp, =0x03007f40
        0xe3a0_001f, // mov r0, #0x1f
        0xe129_f000, // msr cpsr_fc, r0
        0xe59f_d010, // ldr sp, =0x03007e00
        0xe59f_1010, // ldr r1, =f
        last,
        0xe12f_ff11, // bx r1
        0xeaff_fff5, // b to the start
    ];
    let end = [H(0x7f40), H(0x0300), H(0x7e00), H(0x0300), Word(2)];
    let (g, k) = cartridge(&[main(), in_arm(&arm, &end), code(&[0x4770])]);
    (g, (k[1] & !1) + 4)
}

/// Code that a game starts with goes into two modes for their stacks. It
/// comes back from no call, or calls and starts again.
#[test]
fn a_start_of_two_stacks_is_converted() {
    // mov lr, pc; or nothing.
    for last in [0xe1a0_e00f, 0xe1a0_0000] {
        let (g, k) = starts(last);
        fine(&g, k);
        let f = values(&g, k);
        agrees(&g, &f);
        let cpu: Vec<Cpu> = cpus(&f).collect();
        use Cpu::{SetCpsr, SetSp};
        assert_eq!(cpu, [SetCpsr, SetSp, SetCpsr, SetSp]);
        for n in 0..4 {
            let mut f = f.clone();
            lose(&mut f, n);
            assert!(checked(&g, &f).wrong.is_some(), "{n}");
        }
    }
}

/// What `f` has to do with the CPU, in the order of its blocks.
fn cpus(f: &Fun) -> impl Iterator<Item = Cpu> + '_ {
    let live = f.live();
    let all = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    all.filter(move |e| live[**e])
        .filter_map(|e| match f.ops[*e] {
            Op::Call(To::Cpu(c), _) => Some(c),
            _ => None,
        })
}

/// Takes the `n`th of those out that do something.
fn lose(f: &mut Fun, n: usize) {
    let does = |f: &Fun, e: V| matches!(f.ops[e], Op::Call(To::Cpu(c), _) if !c.asks());
    let all: Vec<V> = (f.live_blocks())
        .flat_map(|b| f.blocks[b].effs.clone())
        .filter(|e| does(f, *e))
        .collect();
    (f.blocks.iter_mut()).for_each(|b| b.effs.retain(|e| *e != all[n]));
}

/// An interrupt handler that goes into system mode, calls there on that
/// mode's stack, and comes back. Its own r14 is its caller's place again, and
/// whom it interrupted has his status.
#[test]
fn a_handler_that_calls_in_another_mode_is_converted() {
    let arm = [
        0xe14f_0000, // mrs r0, spsr
        0xe92d_4001, // push {r0, lr}
        0xe10f_3000, // mrs r3, cpsr
        0xe3c3_30df, // bic r3, r3, #0xdf
        0xe383_301f, // orr r3, r3, #0x1f
        0xe129_f003, // msr cpsr_fc, r3
        0xe92d_4000, // push {lr}
        0xe59f_1024, // ldr r1, =f
        0xe1a0_e00f, // mov lr, pc
        0xe12f_ff11, // bx r1
        0xe8bd_4000, // pop {lr}
        0xe10f_3000, // mrs r3, cpsr
        0xe3c3_30df, // bic r3, r3, #0xdf
        0xe383_3092, // orr r3, r3, #0x92
        0xe129_f003, // msr cpsr_fc, r3
        0xe8bd_4001, // pop {r0, lr}
        0xe169_f000, // msr spsr_fc, r0
        0xe12f_ff1e, // bx lr
    ];
    // f(): [0x03000000] = 5
    let f = code(&[0x2303, 0x061b, 0x2005, 0x6018, 0x4770]);
    let (g, k) = cartridge(&[main(), in_arm(&arm, &[Word(2)]), f]);
    let k = (k[1] & !1) + 4;
    let f = values(&g, k);
    agrees(&g, &f);
    fine(&g, k);
    let text = crate::lift::text(&g, &crate::lift::lift(&g, k).unwrap()).text;
    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.split(" //").next().unwrap())
        .collect();
    let is = [
        "    let v1: u32 = spsr(g);",
        "    set_cpsr(0x1f, g);",
        "    let v2: u32 = g.sp;",
        "    g.sp = v2 - 4;",
        &format!("    f_{:08x}(g);", g.sigs.keys().last().unwrap() & !1),
        "    g.sp = v2;",
        "    set_cpsr(0x92, g);",
        "    set_spsr(v1, g);",
        "}",
    ];
    assert!(lines.ends_with(&is), "{text}");
    for n in 0..5 {
        let mut f = f.clone();
        lose(&mut f, n);
        assert!(checked(&g, &f).wrong.is_some(), "{n}");
    }
}

/// What there is no rule for is refused by its name.
#[test]
fn what_else_is_done_with_the_mode_is_refused() {
    let all: [(&[u32], &str); 13] = [
        // mov r1, #0x12; msr cpsr_c, r1; msr cpsr_c, r0
        (
            &[0xe3a0_1012, 0xe121_f001, 0xe121_f000],
            "a CPU mode that isn't a constant",
        ),
        // mov r0, #0x11; msr cpsr_c, r0; or #0x10
        (&[0xe3a0_0011, 0xe121_f000], "fast interrupts"),
        (&[0xe3a0_0010, 0xe121_f000], "user mode"),
        // mov r0, #0x3f; msr cpsr_c, r0
        (&[0xe3a0_003f, 0xe121_f000], "Thumb's bit"),
        // mov r0, #0x12; cmp r1, #0; msreq cpsr_c, r0
        (&[0xe3a0_0012, 0xe351_0000, 0x0121_f000], "on a condition"),
        // cmp r1, #0; msreq cpsr_f, r0
        (&[0xe351_0000, 0x0128_f000], "on a condition"),
        // mrs r0, spsr; cmp r1, #0; msreq spsr_fc, r0
        (&[0xe14f_0000, 0xe351_0000, 0x0169_f000], "on a condition"),
        // mrs r0, spsr; mov r2, #0x1f; msr cpsr_c, r2; str lr, [r1];
        // mov r2, #0x12; msr cpsr_c, r2; msr spsr_fc, r0
        (
            &[
                0xe14f_0000,
                0xe3a0_201f,
                0xe121_f002,
                0xe581_e000,
                0xe3a0_2012,
                0xe121_f002,
                0xe169_f000,
            ],
            "another mode's r14",
        ),
        // mrs r0, spsr; mov r2, #0x1f; msr cpsr_c, r2; mov r1, #0x03000000;
        // add r1, r1, #0x7f00; mov sp, r1; str lr, [r1, #-0x80];
        // mov r2, #0x12; msr cpsr_c, r2; msr spsr_fc, r0
        (
            &[
                0xe14f_0000,
                0xe3a0_201f,
                0xe121_f002,
                0xe3a0_1403,
                0xe281_1c7f,
                0xe1a0_d001,
                0xe501_e080,
                0xe3a0_2012,
                0xe121_f002,
                0xe169_f000,
            ],
            "another mode's r14",
        ),
        // mov r0, #0x12; msr cpsr_c, r0; cmp r1, #0; beq past the next two;
        // mov r0, #0x13; msr cpsr_c, r0
        (
            &[
                0xe3a0_0012,
                0xe121_f000,
                0xe351_0000,
                0x0a00_0001,
                0xe3a0_0013,
                0xe121_f000,
            ],
            "more than one CPU mode",
        ),
        // mov r0, #0x1f; msr cpsr_c, r0; mrs r0, spsr
        (&[0xe3a0_001f, 0xe121_f000, 0xe14f_0000], "where nobody was"),
        // movs pc, lr
        (&[0xe1b0_f00e], "returns from an exception"),
        // mov r0, #0x12; msr cpsr_c, r0; mrs r0, spsr; str r0, [r1]
        (
            &[0xe3a0_0012, 0xe121_f000, 0xe14f_0000, 0xe581_0000],
            "the flags of who was interrupted",
        ),
    ];
    for (arm, why) in all {
        let arm = [arm, &[0xe12f_ff1e]].concat();
        let (g, k) = cartridge(&[main(), in_arm(&arm, &[])]);
        let said = said(&g, (k[1] & !1) + 4);
        assert!(
            matches!(&said, Said::NotConverted(w) if w.contains(why)),
            "{why}: {said:?}"
        );
    }
}

/// The flags go through a status with the rest of it.
#[test]
fn flags_in_a_status_are_kept() {
    // mrs r2, cpsr; orr r3, r2, #0x80; msr cpsr_c, r3; cmp r0, #9;
    // str r0, [r1]; msr cpsr_cf, r2; movcs r0, #1; movcc r0, #2; bx lr;
    // and cmp r0, r1 first of all
    let arm = [
        0xe150_0001,
        0xe10f_2000,
        0xe382_3080,
        0xe121_f003,
        0xe350_0009,
        0xe581_0000,
        0xe129_f002,
        0x23a0_0001,
        0x33a0_0002,
        0xe12f_ff1e,
    ];
    let (g, k) = cartridge(&[main(), in_arm(&arm, &[])]);
    let k = (k[1] & !1) + 4;
    fine(&g, k);
    let f = values(&g, k);
    agrees(&g, &f);
    use Cpu::{Cpsr, SetCpsr};
    assert_eq!(cpus(&f).collect::<Vec<_>>(), [Cpsr, SetCpsr, SetCpsr]);
}

/// A jump to what a register has is a call, if the function it goes to
/// returns to who called this one.
#[test]
fn a_jump_through_a_pointer_is_a_call() {
    // push {r4, lr}; r4 = [r0]; r0 = 5; r3 = r4; pop {r4}; pop {r1}; lr = r1;
    // bx r3
    let f = code(&[
        0xb510, 0x6804, 0x2005, 0x1c23, 0xbc10, 0xbc02, 0x468e, 0x4718,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    fine(&g, k[1]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    assert_eq!(by_pointer(&f).count(), 1);
}

/// `mov pc` goes on in the kind of code it is in, whatever the number's
/// lowest bit.
#[test]
fn a_jump_without_exchange_stays_in_thumb() {
    // r1 = [r0]; mov pc, r1
    let (g, k) = cartridge(&[main(), code(&[0x6801, 0x468f])]);
    fine(&g, k[1]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    assert_eq!(by_pointer(&f).count(), 1);
}

/// An array filled through a pointer that is itself on the stack is as long
/// as what is read of it: a word that is only read is no variable.
#[test]
fn an_array_filled_by_a_pointer_has_all_its_words() {
    // push {r4, lr}; sub sp, #16; r2 = sp; [sp, #8] = r2; [sp, #12] = r2;
    // r4 = 0; do { r1 = [sp, #12]; *r1++ = r0; [sp, #12] = r1; r0 += 7;
    // r4++ } while r4 <= 1; r2 = [sp, #8]; r0 = [sp] * 2 + [r2, #4];
    // add sp, #16; pop {r4}; pop {r1}; bx r1
    let f = code(&[
        0xb510, 0xb084, 0xaa00, 0x9202, 0x9203, 0x2400, 0x9903, 0xc101, 0x9103, 0x3007, 0x3401,
        0x2c01, 0xd9f8, 0x9a02, 0x9800, 0x6851, 0x0040, 0x1840, 0xb004, 0xbc10, 0xbc02, 0x4708,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    fine(&g, k[1]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    assert_eq!(f.objs.iter().map(|o| o.size).collect::<Vec<_>>(), [8]);
}

/// Where one of two results is what nothing set, the other is still held to
/// the code's.
#[test]
fn a_result_beside_one_nothing_set_is_compared() {
    // push {lr}; bl f; r0 += r3; pop {r1}; bx r1
    let caller = vec![H(0xb500), Bl(2), H(0x18c0), H(0xbc02), H(0x4708)];
    // push {lr}; r1 = [r0]; bl (bx r1); r0 = 7; pop {r1}; bx r1
    let f = vec![H(0xb500), H(0x6801), Bl(3), H(0x2007), H(0xbc02), H(0x4708)];
    let (g, k) = cartridge(&[main(), caller, f, code(&[0x4708])]);
    assert_eq!(g.sigs[&k[2]].gives, [At::Reg(0), At::Reg(3)]);
    let mut f = values(&g, k[2]);
    agrees(&g, &f);
    for op in &mut f.ops {
        if *op == Op::Const(7) {
            *op = Op::Const(8);
        }
    }
    caught(&g, &f, "returns");
}

/// What a call left where nobody says that it gives anything is told, though
/// every way comes from that call; and a callee's own return address is no
/// result of it, whoever reads it.
#[test]
fn what_a_call_left_is_told() {
    // push {r4, lr}; r4 = r0; r1 = [r0]; bl (bx r1); [r4] = r1; pop {r4};
    // pop {r0}; bx r0
    let by_pointer = vec![
        H(0xb510),
        H(0x1c04),
        H(0x6801),
        Bl(3),
        H(0x6021),
        H(0xbc10),
        H(0xbc01),
        H(0x4700),
    ];
    // The same by `bl f`. f: push {lr}; [r0] = r0; pop {r1}; bx r1
    let by_name = vec![
        H(0xb510),
        H(0x1c04),
        Bl(2),
        H(0x6021),
        H(0xbc10),
        H(0xbc01),
        H(0x4700),
    ];
    let back = code(&[0xb500, 0x6000, 0xbc02, 0x4708]);
    let (g, k) = cartridge(&[main(), by_pointer, back.clone(), code(&[0x4708])]);
    only_if(
        &g,
        k[1],
        "r1, as a call left it, is set wherever it is used",
    );
    let (g, k) = cartridge(&[main(), by_name, back]);
    assert!(!g.sigs[&k[2]].gives.contains(&At::Reg(1)));
    only_if(
        &g,
        k[1],
        "r1, as a call left it, is set wherever it is used",
    );
    fine(&g, k[2]);
}

/// A local that not every way sets is asked of the callers only where one of
/// them has something to pass: not up to who is called through a pointer.
#[test]
fn what_nobody_can_pass_is_not_asked_for() {
    use At::Reg;
    // h, called through a pointer: push {lr}; bl c; pop {r1}; bx r1
    let on = |to| vec![H(0xb500), Bl(to), H(0xbc02), H(0x4708)];
    // f: push {r4, lr}; r0 += r4; pop {r4}; pop {r1}; bx r1
    let f = || code(&[0xb510, 0x1900, 0xbc10, 0xbc02, 0x4708]);
    let takes = |g: &Game, k: u32| g.sigs[&k].params.iter().map(|p| p.at).collect::<Vec<_>>();
    // main: push {lr}; r0 = [r0]; bl d; b .; .; .word h
    let main = |d| vec![H(0xb500), H(0x6800), Bl(d), H(0xe7fe), H(0x46c0), Word(1)];
    let (g, k) = cartridge(&[main(4), on(2), on(3), f(), code(&[0x4770])]);
    assert!(g.held.contains(&k[1]));
    for &k in &k[1..4] {
        assert_eq!(takes(&g, k), [Reg(0)]);
        let s = said(&g, k);
        assert!(matches!(s, Said::Agrees(_) | Said::AgreesIf(_)), "{s:?}");
    }
    let s = said(&g, k[3]).line(&|_| String::new());
    assert!(s.contains("where nothing had set it"), "{s}");
    // d: push {r4, lr}; r4 = 5; bl c; pop {r4}; pop {r1}; bx r1
    let d = |to| {
        let mut d = vec![H(0xb510), H(0x2405), Bl(to)];
        d.extend(code(&[0xbc10, 0xbc02, 0x4708]));
        d
    };
    // One that passes it has f take it; h still can't.
    let (g, k) = cartridge(&[main(4), on(2), on(3), f(), d(2)]);
    let all: Vec<_> = k[1..].iter().map(|&k| takes(&g, k)).collect();
    let both = vec![Reg(0), Reg(4)];
    assert_eq!(all, [vec![Reg(0)], both.clone(), both, vec![Reg(0)]]);
    for &k in &k[1..] {
        let s = said(&g, k);
        assert!(matches!(s, Said::Agrees(_) | Said::AgreesIf(_)), "{s:?}");
    }
}

/// One that puts r4 by and then stores what came in it, called by name with
/// 5 there, takes it. Where it may be called through a pointer, too, it takes
/// nothing there, and that nobody set what it stores is told.
#[test]
fn what_a_second_way_in_cannot_pass_is_told() {
    // main: push {lr}; r0 = [r0]; bl d; b .; .; .word f, or none
    let main = |held: bool| {
        let end = if held { Word(2) } else { Word(0) };
        vec![H(0xb500), H(0x6800), Bl(1), H(0xe7fe), H(0x46c0), end]
    };
    // d: push {r4, lr}; r4 = 5; bl f; pop {r4}; pop {r1}; bx r1
    let mut d = vec![H(0xb510), H(0x2405), Bl(2)];
    d.extend(code(&[0xbc10, 0xbc02, 0x4708]));
    // f: push {r4, lr}; r1 = 0x02000000; [r1] = r4; pop {r4}; pop {r1}; bx r1
    let f = code(&[0xb510, 0x2102, 0x0609, 0x600c, 0xbc10, 0xbc02, 0x4708]);
    for held in [false, true] {
        let (g, k) = cartridge(&[main(held), d.clone(), f.clone()]);
        assert_eq!(g.held.contains(&k[2]), held);
        let takes = g.sigs[&k[2]].takes(At::Reg(4)).is_some();
        let s = said(&g, k[2]);
        assert!(matches!(s, Said::Agrees(_) | Said::AgreesIf(_)), "{s:?}");
        let line = s.line(&|_| String::new());
        let told = line.contains("where nothing had set it");
        assert_eq!((takes, told), (!held, held), "{line}");
    }
}

/// A call through a pointer that is always one function is a call of that
/// one, as its code takes and gives.
#[test]
fn a_pointer_to_one_function_is_its_name() {
    use At::Reg;
    // f: push {r4, lr}; r4 = 5; r3 = =g; bl (bx r3); r0 = r1; pop {r4};
    // pop {r1}; bx r1; .; .word g
    let mut f = vec![H(0xb510), H(0x2405), H(0x4b03), Bl(3), H(0x1c08)];
    f.extend([H(0xbc10), H(0xbc02), H(0x4708), H(0x46c0), Word(2)]);
    // g: r1 = r0 + r4; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x1901, 0x4770]), code(&[0x4718])]);
    let s = &g.sigs[&k[2]];
    let at: Vec<At> = s.params.iter().map(|p| p.at).collect();
    let f = values(&g, k[1]);
    let text = f.text(&|_| None);
    assert_eq!(
        (&at[..], &s.gives[..]),
        (&[Reg(0), Reg(4)][..], &[Reg(1)][..]),
        "{text}"
    );
    agrees(&g, &f);
    assert!(
        f.ops
            .iter()
            .any(|o| matches!(o, Op::Call(To::Fn(t), a) if *t == k[2] && a.len() == 2)),
        "{text}"
    );
}

/// Who only holds interrupts back asks for no flags, which are in the half of
/// the status that it leaves alone.
#[test]
fn flags_it_leaves_alone_are_not_asked_for() {
    // mrs r0, cpsr; orr r0, r0, #0x80; msr cpsr_c, r0; bx lr
    let hold = in_arm(&[0xe10f_0000, 0xe380_0080, 0xe121_f000, 0xe12f_ff1e], &[]);
    let (g, k) = cartridge(&[main(), hold]);
    let all: Vec<At> = g.sigs[&k[1]].params.iter().map(|p| p.at).collect();
    assert!(!all.iter().any(|a| matches!(a, At::Flag(_))), "{all:?}");
    agrees(&g, &values(&g, k[1]));
}

/// A half at an odd address comes turned, its low byte on top: so where a
/// caller adds a byte's index, and nowhere else.
#[test]
fn a_half_at_an_odd_address_comes_turned() {
    // d(n): push {lr}; r0 = (n & `mask`) + 0x02000000; bl rd; pop {r1}; bx r1
    let d = |mask: u16| {
        let mut d = code(&[0xb500, 0x2100 | mask, 0x4008, 0x2102, 0x0609, 0x1840]);
        d.extend([Bl(2), H(0xbc02), H(0x4708)]);
        d
    };
    for (mask, turned) in [(3, true), (6, false)] {
        // rd: ldrh r0, [r0]; bx lr
        let (g, k) = cartridge(&[main(), d(mask), code(&[0x8800, 0x4770])]);
        let f = values(&g, k[2]);
        assert_eq!(!f.seen.odd.is_empty(), turned);
        fine(&g, k[2]);
        fine(&g, k[1]);
        if turned {
            // One that comes as it is is caught.
            let mut plain = f;
            for o in &mut plain.ops {
                if let Op::Bin(crate::value::Bin::Ror, a, _) = *o {
                    *o = Op::Copy(a);
                }
            }
            assert!(checked(&g, &plain).wrong.is_some());
        }
    }
}

/// Who puts back the status it is given is taken to be given the mode it is
/// in, which is told.
#[test]
fn a_status_it_is_given_is_put_back() {
    // msr cpsr_c, r0; bx lr
    let back = in_arm(&[0xe121_f000, 0xe12f_ff1e], &[]);
    let (g, k) = cartridge(&[main(), back]);
    let k = (k[1] & !1) + 4;
    only_if(
        &g,
        k,
        "what it is given to put back in the CPU's status has the mode it is in",
    );
    let mut f = values(&g, k);
    agrees(&g, &f);
    assert_eq!(cpus(&f).collect::<Vec<_>>(), [Cpu::SetCpsr]);
    lose(&mut f, 0);
    assert!(checked(&g, &f).wrong.is_some());
}

/// A word at the bottom of the frame is passed to a call through a pointer
/// also from before a branch, and a register put by there to make room isn't,
/// if nothing set it.
#[test]
fn a_word_for_a_call_after_a_branch_is_passed() {
    // f(p): push {r4, lr}; sp -= 4; r4 = r0; r0 = 7; [sp] = r0; r3 = [r4];
    // cmp r3, #0; beq e; r0 = 1; bl (bx r3); e: sp += 4; pop {r4}; pop {r0};
    // bx r0
    let mut f = code(&[0xb510, 0xb081, 0x1c04, 0x2007, 0x9000, 0x6823, 0x2b00]);
    f.extend([H(0xd002), H(0x2001), Bl(2)]);
    f.extend(code(&[0xb001, 0xbc10, 0xbc01, 0x4700]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4718])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    assert_eq!(by_pointer(&f).map(|c| c.1).collect::<Vec<_>>(), [5]);
    // push {r3, r4, r5, lr}; r4 = r0; r3 = [r0]; r0 = 1; bl (bx r3);
    // [r4, #4] = r0; sp += 4; pop {r4, r5}; pop {r0}; bx r0
    let mut f = code(&[0xb538, 0x1c04, 0x6803, 0x2001]);
    f.push(Bl(2));
    f.extend(code(&[0x6060, 0xb001, 0xbc30, 0xbc01, 0x4700]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4718])]);
    let f = values(&g, k[1]);
    agrees(&g, &f);
    assert!(by_pointer(&f).all(|c| c.1 <= 4));
    only_if(&g, k[1], crate::frame::ROOM);
}

/// But one stored there on its own is an argument: who calls it is asked for it
/// as for any.
#[test]
fn an_argument_put_on_the_stack_for_a_pointer_is_one() {
    // f(a, x, y): push {lr}; sp -= 4; [sp] = r2; r1 = 1; r2 = 5; r3 = [r0];
    // bl (bx r3); sp += 4; pop {r1}; bx r1
    let mut f = code(&[0xb500, 0xb081, 0x9200, 0x2101, 0x2205, 0x6803]);
    f.push(Bl(4));
    f.extend(code(&[0xb001, 0xbc02, 0x4708]));
    // g(a): push {lr}; r1 = 1; r2 = 2; bl f; pop {r1}; bx r1
    let mut g = code(&[0xb500, 0x2101, 0x2202]);
    g.extend([Bl(1), H(0xbc02), H(0x4708)]);
    for from in [1, 2] {
        // Also where nobody is seen to call it.
        let g = if from == 1 { g.clone() } else { main() };
        let (g, k) = cartridge(&[main(), f.clone(), g, main(), code(&[0x4718])]);
        assert!(g.sigs[&k[1]].takes(At::Reg(2)).is_some());
        let f = values(&g, k[1]);
        agrees(&g, &f);
        assert_eq!(by_pointer(&f).map(|c| c.1).collect::<Vec<_>>(), [5]);
        let Said::Agrees(v) = said(&g, k[1]) else {
            panic!("{:?}", said(&g, k[1]));
        };
        assert_eq!(v.blind, 1);
        let line = Said::Agrees(v).line(&|_| String::new());
        assert!(
            line.contains("1 of its calls go through a pointer"),
            "{line}"
        );
    }
}

/// A handler that puts the status back that it came with is in its own mode
/// again.
#[test]
fn a_status_put_back_is_of_the_mode_it_came_in() {
    // mrs r0, spsr; mrs r3, cpsr; mov r2, #0x1f; msr cpsr_c, r2;
    // msr cpsr_c, r3; msr spsr_fc, r0; bx lr
    let arm = [
        0xe14f_0000,
        0xe10f_3000,
        0xe3a0_201f,
        0xe121_f002,
        0xe121_f003,
        0xe169_f000,
        0xe12f_ff1e,
    ];
    let (g, k) = cartridge(&[main(), in_arm(&arm, &[])]);
    let k = (k[1] & !1) + 4;
    agrees(&g, &values(&g, k));
    fine(&g, k);
}

/// The mode it came in is never a constant: who calls it from a handler is in
/// another.
#[test]
fn the_mode_it_came_in_is_no_constant() {
    // mrs r0, cpsr; orr r0, r0, #0xc0; msr cpsr_c, r0; bx lr
    let arm = [0xe10f_0000, 0xe380_00c0, 0xe121_f000, 0xe12f_ff1e];
    let (g, k) = cartridge(&[main(), in_arm(&arm, &[])]);
    let k = (k[1] & !1) + 4;
    agrees(&g, &values(&g, k));
    let text = crate::lift::text(&g, &crate::lift::lift(&g, k).unwrap()).text;
    assert!(text.contains("set_cpsr(cpsr(g) | 0xc0, g)"), "{text}");
}

/// Another handler gives who it calls a stack of its own in that mode, which
/// doesn't make it a start; and that it asks who was interrupted shows what
/// mode it came in.
#[test]
fn a_handler_with_a_stack_for_others_is_converted() {
    let arm = [
        0xe14f_0000, // mrs r0, spsr
        0xe92d_4001, // push {r0, lr}
        0xe10f_3000, // mrs r3, cpsr
        0xe3c3_30df, // bic r3, r3, #0xdf
        0xe383_301f, // orr r3, r3, #0x1f
        0xe129_f003, // msr cpsr_fc, r3
        0xe1a0_000d, // mov r0, sp
        0xe3a0_1403, // mov r1, #0x03000000
        0xe281_1c7b, // add r1, r1, #0x7b00
        0xe1a0_d001, // mov sp, r1
        0xe92d_4001, // push {r0, lr}
        0xe59f_1028, // ldr r1, =f
        0xe1a0_e00f, // mov lr, pc
        0xe12f_ff11, // bx r1
        0xe8bd_4001, // pop {r0, lr}
        0xe1a0_d000, // mov sp, r0
        0xe10f_3000, // mrs r3, cpsr
        0xe3c3_30df, // bic r3, r3, #0xdf
        0xe383_3092, // orr r3, r3, #0x92
        0xe129_f003, // msr cpsr_fc, r3
        0xe8bd_4001, // pop {r0, lr}
        0xe169_f000, // msr spsr_fc, r0
        0xe12f_ff1e, // bx lr
    ];
    // f(): [0x03000000] = 5
    let f = code(&[0x2303, 0x061b, 0x2005, 0x6018, 0x4770]);
    let (g, k) = cartridge(&[main(), in_arm(&arm, &[Word(2)]), f]);
    let k = (k[1] & !1) + 4;
    let f = values(&g, k);
    agrees(&g, &f);
    fine(&g, k);
    for n in 0..cpus(&f).filter(|c| !c.asks()).count() {
        let mut f = f.clone();
        lose(&mut f, n);
        assert!(checked(&g, &f).wrong.is_some(), "{n}");
    }
    // mrs r0, spsr; and r0, r0, #0x1f; bx lr
    let asks = in_arm(&[0xe14f_0000, 0xe200_001f, 0xe12f_ff1e], &[]);
    let (g, k) = cartridge(&[main(), asks]);
    fine(&g, (k[1] & !1) + 4);
}

/// A register that is set bit by bit, and read nowhere before all of it is, is
/// no argument, though one set of it is on one way only: whoever calls it has
/// nothing to say of it.
#[test]
fn what_is_set_bit_by_bit_is_no_argument() {
    // g(p, a, b): push {r4, lr}; r4 >>= 16; r4 <<= 16; cmp r1, #0; beq e;
    // r4 |= 1, by r3; e: r4 <<= 16; r4 >>= 16; r2 <<= 16; r4 |= r2; [r0] = r4;
    // pop {r4}; pop {r1}; bx r1
    let g = code(&[
        0xb510, 0x0c24, 0x0424, 0x2301, 0x2900, 0xd000, 0x431c, 0x0424, 0x0c24, 0x0412, 0x4314,
        0x6004, 0xbc10, 0xbc02, 0x4708,
    ]);
    // f: push {lr}; bl g; pop {r1}; bx r1
    let f = vec![H(0xb500), Bl(2), H(0xbc02), H(0x4708)];
    let (g, k) = cartridge(&[main(), f, g]);
    for &k in &k[1..] {
        assert!(g.sigs[&k].takes(At::Reg(4)).is_none());
        let f = values(&g, k);
        assert!(
            !f.ops
                .iter()
                .zip(f.live())
                .any(|(o, l)| l && matches!(o, Op::Entry(4)))
        );
        agrees(&g, &f);
        let s = said(&g, k);
        assert!(matches!(s, Said::Agrees(_) | Said::AgreesIf(_)), "{s:?}");
    }
}

/// An array on the stack that is as long as an argument says: who is called
/// has its own below the longest it can be.
#[test]
fn an_array_as_long_as_an_argument_says_is_converted() {
    // f(n): push {r4, r5, lr}; r5 = sp; r0 = ((u8) n + 4) / 4 * 4;
    // sp -= r0, by r1; r4 = sp; strb r0, [r4]; bl g; ldrb r0, [r4]; sp = r5;
    // pop {r4, r5}; pop {r1}; bx r1
    let mut f = code(&[
        0xb530, 0x466d, 0x0600, 0x0e00, 0x3004, 0x0880, 0x0080, 0x4669, 0x1a09, 0x468d, 0x466c,
        0x7020,
    ]);
    f.push(Bl(2));
    f.extend(code(&[0x7820, 0x46ad, 0xbc30, 0xbc02, 0x4708]));
    // g: push {lr}; sp -= 4; r0 = sp; bl h; sp += 4; pop {r1}; bx r1
    let mut g = code(&[0xb500, 0xb081, 0x4668]);
    g.extend([Bl(3), H(0xb001), H(0xbc02), H(0x4708)]);
    // h(p): [p] = p; bx lr
    let (g, k) = cartridge(&[main(), f, g, code(&[0x6000, 0x4770])]);
    let f = values(&g, k[1]);
    assert_eq!(f.frame, Some(12 + 0x1fc));
    agrees(&g, &f);
    let s = said(&g, k[1]);
    assert!(matches!(s, Said::Agrees(_) | Said::AgreesIf(_)), "{s:?}");
}

/// A jump into a table of bytes past itself: `mov pc` takes no Thumb bit, and
/// the cases are told by it.
#[test]
fn a_jump_by_bytes_finds_its_cases() {
    // r1 = 3; r0 &= r1; add r0, pc; ldrb r0, [r0, #4]; r0 <<= 1; add pc, r0;
    // .byte (each case past there, halved); r0 = 1..4; bx lr
    let f = code(&[
        0x2103, 0x4008, 0x4478, 0x7900, 0x0040, 0x4487, 0x0301, 0x0705, 0x2001, 0x4770, 0x2002,
        0x4770, 0x2003, 0x4770, 0x2004, 0x4770,
    ]);
    let (g, k) = cartridge(&[main(), f]);
    let f = values(&g, k[1]);
    let of = |f: &Fun| {
        f.live_blocks()
            .any(|b| matches!(f.blocks[b].term, Term::Switch(..)))
    };
    assert!(of(&f), "{:?}", f.blocks);
    let l = line(&g, k[1]);
    assert!(l.starts_with("agrees"), "{l}");
}

/// What holds interrupts back gives what there was, to who puts that back,
/// though nobody but its caller, by a number, says that it gives anything.
#[test]
fn a_status_kept_is_put_back() {
    // f: push {r4, lr}; ldr r3, =hold; bl via; ldr r3, =put; bl via;
    // pop {r4}; pop {r0}; bx r0; via: bx r3
    let made = |hold: u32, put: u32| {
        let word = |a: u32| code(&[a as u16, (a >> 16) as u16]);
        let mut f = code(&[0xb510, 0x4b05]);
        f.push(Bl(2));
        f.extend(code(&[0x4b04, 0x46c0]));
        f.push(Bl(2));
        f.extend(code(&[0xbc10, 0xbc01, 0x4700, 0x46c0]));
        f.extend(word(hold));
        f.extend(word(put));
        // mrs r0, cpsr; orr r1, r0, #0x80; msr cpsr_c, r1; bx lr
        let hold = in_arm(&[0xe10f_0000, 0xe380_1080, 0xe121_f001, 0xe12f_ff1e], &[]);
        // msr cpsr_c, r0; bx lr
        let put = in_arm(&[0xe121_f000, 0xe12f_ff1e], &[]);
        cartridge(&[main(), f, code(&[0x4718]), hold, put])
    };
    let (_, k) = made(0, 0);
    let arm = |k: u32| (k & !1) + 4;
    let (g, k) = made(arm(k[3]), arm(k[4]));
    let l = line(&g, k[1]);
    assert!(l.starts_with("agrees"), "{l}");
    let p = printed(&g, k[1]);
    assert!(!p.contains("uninit"), "{p}");
    let f = values(&g, k[1]);
    let puts = f.ops.iter().find_map(|o| match o {
        Op::Call(To::Fn(to), args) if *to == arm(k[4]) => Some(args.clone()),
        _ => None,
    });
    assert_eq!(puts.map_or(0, |a| a.len()), 1, "{p}");
}

/// What a call through a pointer left in r1 is nobody's to pass, but a callee
/// that takes it reads it: the verdict says so.
#[test]
fn an_argument_nobody_sets_is_said() {
    // f: push {lr}; ldr r3, =0x03000000; ldr r3, [r3]; bl via; bl h;
    // pop {r0}; bx r0; via: bx r3
    let mut f = code(&[0xb500, 0x4b04, 0x681b]);
    f.extend([Bl(2), Bl(3)]);
    f.extend(code(&[0xbc01, 0x4700, 0x46c0, 0x0000, 0x0300]));
    // h(a, b): r2 = 2; r2 <<= 24; [r2] = r0; [r2, 4] = r1; bx lr
    let h = code(&[0x2202, 0x0612, 0x6010, 0x6051, 0x4770]);
    let (g, k) = cartridge(&[main(), f, code(&[0x4718]), h]);
    let l = line(&g, k[1]);
    let at = (k[1] & !1) + 12;
    let says = format!("argument 1 of the call at 0x{at:08x} is set wherever it is used");
    assert!(l.contains(&says), "{l}\n{}", printed(&g, k[1]));
}

/// Who is called through a pointer may take what the call before left there.
#[test]
fn what_a_call_left_may_be_a_pointer_calls() {
    // f(p, q): push {r4, lr}; r4 = r0; r0 = r1; bl g; r3 = [r4]; bl (bx r3);
    // pop {r4}; pop {r0}; bx r0; g: [r0] = r0; r1 = 6; bx lr
    let mut f = code(&[0xb510, 0x1c04, 0x1c08]);
    f.extend([Bl(2), H(0x6823), Bl(3)]);
    f.extend(code(&[0xbc10, 0xbc01, 0x4700]));
    let g = code(&[0x6000, 0x2106, 0x4770]);
    let (g, k) = cartridge(&[main(), f, g, code(&[0x4718])]);
    let l = line(&g, k[1]);
    let at = (k[1] & !1) + 12;
    let says = format!("call.0x{at:08x} passes no more than 0");
    assert!(l.contains(&says), "{l}\n{}", printed(&g, k[1]));
}

/// A loop without end that goes more rounds in the tree does no more in them
/// with devices than the code's.
#[test]
fn a_late_use_of_a_device_in_an_endless_loop_is_caught() {
    let reg = |at: u32, put: Option<u32>| Reg {
        touch: crate::mem::Touch {
            at,
            w: W::H,
            put,
            undo: 0,
        },
        mem: BTreeMap::new(),
        junk: false,
        junk_mem: BTreeSet::new(),
    };
    let looks = || reg(0x0400_0006, None);
    let code = [looks(), looks()];
    let more = [looks(), looks(), looks(), looks()];
    assert_eq!(touched(&code, &more, false), None);
    let late = [looks(), looks(), looks(), reg(0x0400_0004, Some(8))];
    let d = touched(&code, &late, false).expect("it stores");
    assert!(d.contains("a store of 0x8"), "{d}");
    assert!(touched(&code, &more, true).is_some());
}

/// A loop that goes on with what code written by hand left in a register has
/// it from there, though its first round has it from elsewhere.
#[test]
fn what_hand_written_code_leaves_goes_round_a_loop() {
    // f(n): push {r4, r5, lr}; r4 = r0; r2 = 7; l: r3 = 2; r3 <<= 24;
    // [r3] = r2; bl g; r3 = 2; r3 <<= 24; [r3, 4] = r5; r4 -= 1; bne l;
    // pop {r4, r5}; pop {r0}; bx r0
    let mut f = code(&[0xb530, 0x1c04, 0x2207, 0x2302, 0x061b, 0x601a]);
    f.push(Bl(2));
    f.extend(code(&[
        0x2302, 0x061b, 0x605d, 0x3c01, 0xd1f5, 0xbc30, 0xbc01, 0x4700,
    ]));
    // g: r5 = 3; r2 = 9; bx lr
    let (g, k) = cartridge(&[main(), f, code(&[0x2503, 0x2209, 0x4770])]);
    let l = line(&g, k[1]);
    let p = printed(&g, k[1]);
    assert!(l.starts_with("agrees: "), "{l}\n{p}");
    assert!(!p.contains("uninit"), "{p}");
}

/// What a call leaves in a register and its caller only hands on is passed
/// where the one it goes to makes something of it, and nobody asks for it
/// where that one doesn't, with the numbers it is given.
#[test]
fn a_leftover_is_passed_to_who_reads_it() {
    // f(): push {lr}; bl g; r0 = `n`; bl h; pop {r0}; bx r0
    let f = |n: u16| {
        let mut f = code(&[0xb500]);
        f.push(Bl(2));
        f.extend(code(&[0x2000 | n]));
        f.push(Bl(3));
        f.extend(code(&[0xbc01, 0x4700]));
        f
    };
    // g: r1 = 9; r0 = 2; r0 <<= 24; [r0] = r1; bx lr
    let g = code(&[0x2109, 0x2002, 0x0600, 0x6001, 0x4770]);
    // h(a, b): cmp r0, #3; bne x; r2 = 2; r2 <<= 24; [r2, 4] = r1; x: bx lr
    let h = code(&[0x2803, 0xd102, 0x2202, 0x0612, 0x6051, 0x4770]);
    for (n, gives) in [(3, vec![At::Reg(1)]), (4, vec![])] {
        let (w, k) = cartridge(&[main(), f(n), g.clone(), h.clone()]);
        assert_eq!(w.sigs[&k[2]].gives, gives, "{n}");
        let (l, p) = (line(&w, k[1]), printed(&w, k[1]));
        assert!(l.starts_with("agrees: "), "{l}\n{p}");
    }
}

/// Who calls a function through a pointer may read what it leaves in r0,
/// though it was there for something else too.
#[test]
fn a_held_function_gives_what_it_leaves() {
    // f(p): push {lr}; r1 = [r0]; bl (bx r1); r1 = 2; r1 <<= 24;
    // [r1, 4] = r0; pop {r0}; bx r0
    let mut f = code(&[0xb500, 0x6801]);
    f.push(Bl(2));
    f.extend(code(&[0x2102, 0x0609, 0x6048, 0xbc01, 0x4700]));
    // g: r1 = 2; r1 <<= 24; r0 = 0; [r1] = r0; bx lr
    let g = code(&[0x2102, 0x0609, 0x2000, 0x6008, 0x4770]);
    // main: push {lr}; r0 = 2; r0 <<= 24; bl f; bl g; b .; .word g
    let mut m = code(&[0xb500, 0x2002, 0x0600]);
    m.extend([Bl(1), Bl(3), H(0xe7fe), Word(3)]);
    let game = [m, f, code(&[0x4708]), g];
    let (w, k) = cartridge(&game);
    assert!(w.held.contains(&k[3]));
    assert_eq!(w.sigs[&k[3]].gives, [At::Reg(0)]);
    assert!(!line(&w, k[1]).contains("said to give nothing"));
    // Said to give none, it may be who is called there all the same.
    let (w, k) = told(&game, |k| {
        format!(
            "[function.0x{:08x}]\nreturns = {{ is = \"void\", {SURE}",
            k[3]
        )
    });
    let l = line(&w, k[1]);
    let of = format!("isn't to 0x{:08x}, said to give nothing", k[3] & !1);
    assert!(l.starts_with("agrees if ") && l.contains(&of), "{l}");
}

/// What becomes of what nothing set is told, place by place.
#[test]
fn a_stored_leftover_is_named() {
    // f: push {lr}; ldr r3, =0x03000000; ldr r3, [r3]; bl via; r2 = 2;
    // r2 <<= 24; [r2] = r1; pop {r0}; bx r0; via: bx r3
    let mut f = code(&[0xb500, 0x4b04, 0x681b]);
    f.push(Bl(2));
    f.extend(code(&[
        0x2202, 0x0612, 0x6011, 0xbc01, 0x4700, 0x0000, 0x0300,
    ]));
    let (w, k) = cartridge(&[main(), f, code(&[0x4718])]);
    let l = line(&w, k[1]);
    assert!(l.contains("stores r1 as a call left it"), "{l}");
}

/// Code written by hand that keeps where it returns to in r12 makes nothing
/// for r0 either.
#[test]
fn a_held_function_that_returns_by_r12_gives_nothing() {
    // f: push {lr}; r0 = 5; ldr r3, =g; bl via; pop {r0}; bx r0; via: bx r3
    let mut f = code(&[0xb500, 0x2005, 0x4b02]);
    f.push(Bl(2));
    f.extend(code(&[0xbc01, 0x4700, 0x46c0]));
    f.push(Word(3));
    // g(a, b): r12 = lr; bl h; [b] = r3; bx r12; h: r3 = [r1]; bx lr
    let mut g = code(&[0x46f4]);
    g.push(Bl(4));
    g.extend(code(&[0x600b, 0x4760]));
    let h = code(&[0x680b, 0x4770]);
    let (w, k) = cartridge(&[main(), f, code(&[0x4718]), g, h]);
    assert!(w.sigs[&k[3]].gives.is_empty());
    fine(&w, k[3]);
}

/// What goes round a loop through a callee that only hands it on through a
/// pointer starts as it came: the verdict says that, and nothing differs.
#[test]
fn what_a_callee_may_not_read_goes_round_a_loop() {
    // f(a): push {r4, r5, lr}; r5 = r0; r4 = [r5]; cmp r4, #0; ble end;
    // on: r0 = r5; r1 = r5; bl g; r4 -= 1; cmp r4, #0; bgt on;
    // end: pop {r4, r5}; pop {r0}; bx r0
    let mut f = code(&[0xb530, 0x1c05, 0x682c, 0x2c00, 0xdd06, 0x1c28, 0x1c29]);
    f.push(Bl(2));
    f.extend(code(&[0x3c01, 0x2c00, 0xdcf8, 0xbc30, 0xbc01, 0x4700]));
    // g(a, b, c): push {lr}; r3 = [r0]; cmp r3, #0; beq end; bl (bx r3);
    // end: pop {r0}; bx r0
    let mut g = code(&[0xb500, 0x6803, 0x2b00, 0xd001]);
    g.push(Bl(3));
    g.extend(code(&[0xbc01, 0x4700]));
    let (w, k) = cartridge(&[main(), f, g, code(&[0x4718])]);
    let l = line(&w, k[1]);
    assert!(l.starts_with("agrees"), "{l} {}", printed(&w, k[1]));
}

/// What a function leaves as it came on some way is nobody's to pass: it isn't
/// asked for from caller to caller, and the verdict says where it is given.
#[test]
fn what_is_only_given_back_as_it_came_is_named() {
    // g(a): r0 += 1; cmp r0, #9; bne end; r2 = 7; end: bx lr
    let g = code(&[0x3001, 0x2809, 0xd100, 0x2207, 0x4770]);
    // f(a): push {lr}; bl g; r1 = 2; r1 <<= 24; [r1] = r2; pop {r0}; bx r0
    let mut f = code(&[0xb500]);
    f.push(Bl(3));
    f.extend(code(&[0x2102, 0x0609, 0x600a, 0xbc01, 0x4700]));
    // h(a): push {lr}; bl g; r1 = 2; r1 <<= 24; [r1] = r0; pop {r0}; bx r0
    let mut h = code(&[0xb500]);
    h.push(Bl(3));
    h.extend(code(&[0x2102, 0x0609, 0x6008, 0xbc01, 0x4700]));
    let main = vec![H(0xb500), H(0x2002), Bl(1), H(0x2002), Bl(2), H(0xe7fe)];
    let (w, k) = cartridge(&[main, f, h, g]);
    for &k in &k[1..] {
        assert!(w.sigs[&k].takes(At::Reg(2)).is_none(), "{k:#x}");
    }
    // What g does make for r2 gets to who reads it.
    assert_eq!(w.sigs[&k[3]].gives, [At::Reg(0), At::Reg(2)]);
    let l = line(&w, k[3]);
    assert!(
        l.starts_with("agrees") && l.contains("gives back r2 as it came"),
        "{l}"
    );
    assert!(line(&w, k[1]).starts_with("agrees"), "{}", line(&w, k[1]));
    fine(&w, k[2]);
}

/// The same is seen by the ROM's code alone, though our own rules find nothing.
#[test]
fn a_leftover_that_our_rules_miss_makes_it_differ() {
    // f: push {lr}; ldr r3, =0x03000000; ldr r3, [r3]; bl via; r2 = 2;
    // r2 <<= 24; [r2] = r1; pop {r0}; bx r0; via: bx r3
    let mut f = code(&[0xb500, 0x4b04, 0x681b]);
    f.push(Bl(2));
    f.extend(code(&[
        0x2202, 0x0612, 0x6011, 0xbc01, 0x4700, 0x0000, 0x0300,
    ]));
    let (g, k) = cartridge(&[main(), f, code(&[0x4718])]);
    let (w, f) = (whole(&g), values(&g, k[1]));
    let w = World::new(&w, &g.devices.words);
    let mut v = view(&g, &f, None);
    v.junk.clear();
    v.not_set.clear();
    let mut mem = Mem::new(g.rom);
    let side: Side = &mut |c, m, i| c.values(m, i);
    let wrong = crate::check::check((&w, &v), &mut mem, 40, 1, side).wrong;
    assert!(
        wrong
            .as_ref()
            .is_some_and(|w| w.starts_with("goes by a register that nothing set")),
        "{wrong:?}"
    );
}

/// A function that only callers by name go to, and leaves in r0 what none of
/// them reads, gives nothing, whoever says so or not.
#[test]
fn what_no_caller_reads_is_not_given() {
    // ldr r0, =0x03000010; r1 = 0; [r0] = r1; bx lr
    let f = code(&[0x4801, 0x2100, 0x6001, 0x4770, 0x0010, 0x0300]);
    let (g, k) = cartridge(&[main(), f]);
    assert!(!g.held.contains(&k[1]) && g.sigs[&k[1]].gives.is_empty());
    fine(&g, k[1]);
}

/// What came in a register that C passes nothing in, and is stored on some way,
/// is taken from who calls.
#[test]
fn a_stored_register_is_passed() {
    // f(a): cmp r0, #0; beq x; r2 = 1; x: r1 = 2; r1 <<= 24; [r1] = r2; bx lr
    let f = code(&[0x2800, 0xd000, 0x2201, 0x2102, 0x0609, 0x600a, 0x4770]);
    let (w, k) = cartridge(&[main(), f]);
    assert!(w.sigs[&k[1]].takes(At::Reg(2)).is_some());
    fine(&w, k[1]);
}

/// Who says that a function gives nothing is held to it: a caller that goes by
/// what it leaves doesn't do as the code does.
#[test]
fn what_nobody_may_give_makes_it_differ() {
    // f(a): push {lr}; cmp r0, #0; bne c; r0 = 1; b s; c: bl g;
    // s: r1 = 2; r1 <<= 24; [r1] = r0; pop {r0}; bx r0
    let mut f = code(&[0xb500, 0x2800, 0xd101, 0x2001, 0xe001]);
    f.push(Bl(2));
    f.extend(code(&[0x2102, 0x0609, 0x6008, 0xbc01, 0x4700]));
    // g: r0 = 5; bx lr
    let g = code(&[0x2005, 0x4770]);
    let of = |facts: bool| {
        let (w, k) = told(&[main(), f.clone(), g.clone()], |k| match facts {
            true => format!(
                "[function.0x{:08x}]\nreturns = {{ is = \"void\", by = \"person\" }}\n",
                k[2] & !1
            ),
            false => String::new(),
        });
        line(&w, k[1])
    };
    assert!(of(false).starts_with("agrees: "), "{}", of(false));
    assert!(of(true).starts_with("differs: stores "), "{}", of(true));
}

/// A function that does nothing leaves what was in r0 there. That is nothing it
/// gives, and who reads it after a call through a pointer says so.
#[test]
fn a_held_function_that_does_nothing_gives_nothing() {
    // f(p): push {lr}; r1 = [r0]; bl (bx r1); r1 = 2; r1 <<= 24;
    // [r1, 4] = r0; pop {r0}; bx r0; .word g
    let mut f = code(&[0xb500, 0x6801]);
    f.push(Bl(2));
    f.extend(code(&[0x2102, 0x0609, 0x6048, 0xbc01, 0x4700, 0x46c0]));
    f.push(Word(3));
    // g: bx lr
    // main: push {lr}; r0 = 2; r0 <<= 24; bl f; bl g; b .
    let mut m = code(&[0xb500, 0x2002, 0x0600]);
    m.extend([Bl(1), Bl(3), H(0xe7fe)]);
    let fs = [m, f, code(&[0x4708]), code(&[0x4770])];
    let (w, k) = cartridge(&fs);
    assert!(w.held.contains(&k[3]));
    let s = &w.sigs[&k[3]];
    assert!(s.params.is_empty() && s.gives.is_empty());
    fine(&w, k[3]);
    let l = line(&w, k[1]);
    let of = format!("isn't to 0x{:08x}, said to give nothing", k[3] & !1);
    assert!(l.starts_with("agrees if ") && l.contains(&of), "{l}");
    let void = |k: u32| {
        let k = k & !1;
        format!("[function.0x{k:08x}]\nreturns = {{ is = \"void\", by = \"person\" }}\n")
    };
    let (w, k) = told(&fs, |k| void(k[3]));
    let l = line(&w, k[3]);
    assert!(l.starts_with("agrees if ") && l.contains("void"), "{l}");
}

/// What a function that may be called through a pointer does make for r0 is
/// never passed over, though our own rules lose it.
#[test]
fn a_lost_result_of_a_held_function_makes_it_differ() {
    // f: push {lr}; ldr r3, =g; bl via; pop {r0}; bx r0; via: bx r3
    let mut f = code(&[0xb500, 0x4b02]);
    f.push(Bl(2));
    f.extend(code(&[0xbc01, 0x4700]));
    f.push(Word(3));
    // g: r0 = 5; bx lr
    let fs = [main(), f, code(&[0x4718]), code(&[0x2005, 0x4770])];
    let (mut w, k) = cartridge(&fs);
    assert_eq!(w.sigs[&k[3]].gives, [At::Reg(0)]);
    w.sigs.get_mut(&k[3]).unwrap().gives.clear();
    let mut f = values(&w, k[3]);
    f.sig.gives.clear();
    for b in &mut f.blocks {
        if let Term::Ret(all) = &mut b.term {
            all.clear();
        }
    }
    caught(&w, &f, "leaves something in r0");
}

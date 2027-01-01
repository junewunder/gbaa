//! What a person writes in the facts holds or is listed, kind by kind.

use crate::check::tests::{Bl, H, I, code, tried};
use crate::game::Game;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The functions, by their place in [`game`].
const F: usize = 1;
const G: usize = 2;
const Q: usize = 4;
const A: usize = 5;
const J: usize = 6;

fn game(facts: &str) -> Game {
    let g = with(facts);
    assert_eq!(g.wrong, Vec::<String>::new());
    g
}

/// The same, where some of the facts may be none.
pub(crate) fn with(facts: &str) -> Game {
    // a(n): r1 = 0x02000000; r0 = [r1, n]; bx lr
    with_a(facts, &[0x2102, 0x0609, 0x5808, 0x4770])
}

/// The same with another function for `a`.
fn with_a(facts: &str, a: &[u16]) -> Game {
    // main: r4 = 0x02000000; f(r4); [r4, #12] = q(r4, 5); [r4, #4] = a(5);
    // j(7, 9); stays
    let mut main = code(&[0xb500, 0x2402, 0x0624, 0x1c20]);
    main.extend([
        Bl(F),
        H(0x1c20),
        H(0x2105),
        Bl(Q),
        H(0x60e0),
        H(0x2005),
        Bl(A),
    ]);
    main.extend([H(0x6060), H(0x2007), H(0x2109), Bl(J), H(0xe7fe)]);
    // f(p): push {r4, lr}; sub sp, #8; r4 = [p, #4]; [sp] = r4;
    // (*[0x03000010])(sp, 5); r0 = g() + [sp, #4] + r4; add sp, #8;
    // pop {r4}; pop {r1}; bx r1
    let mut f = code(&[
        0xb510, 0xb082, 0x6844, 0x9400, 0x4668, 0x2105, 0x2303, 0x061b, 0x691b,
    ]);
    f.extend([Bl(3), Bl(G)]);
    f.extend(code(&[
        0x9901, 0x1840, 0x1900, 0xb002, 0xbc10, 0xbc02, 0x4708,
    ]));
    // g(): r1 = 0x02000000; r0 = [r1]; bx lr
    let g = code(&[0x2102, 0x0609, 0x6808, 0x4770]);
    // q(p, n): r2 = [p, #8] & 0x18; 1 where that isn't 0 and n is 5, or else 0
    let q = code(&[
        0x6882, 0x2318, 0x401a, 0x2a00, 0xd001, 0x2905, 0xd001, 0x2000, 0x4770, 0x2001, 0x4770,
    ]);
    // j(a, b): the larger; r2 = 0x03000000; [r2] = it; [r2, #4] = it; bx lr
    let mut j = code(&[
        0x4288, 0xda00, 0x1c08, 0x2203, 0x0612, 0x6010, 0x6050, 0x4770,
    ]);
    // Data: 0x02000200.
    j.extend([H(0x0200), H(0x0200)]);
    let by_r3: Vec<I> = code(&[0x4718]);
    let fs = [main, f, g, by_r3, q, code(a), j];
    tried(&fs, |at| {
        let mut t = facts.to_string();
        for (n, a) in "MFGPQAJ".chars().zip(at) {
            t = t.replace(&format!("@{n}"), &format!("function.{a:#010x}"));
        }
        t
    })
    .0
}

/// What `of` makes of the game with each of these facts, which are made once
/// however often they are there.
fn each<'a, T: Send>(
    facts: impl Iterator<Item = &'a str>,
    of: impl Fn(Game) -> T + Sync,
) -> BTreeMap<&'a str, T> {
    let facts: BTreeSet<&str> = facts.collect();
    (facts.into_par_iter().map(|t| (t, of(game(t))))).collect()
}

/// The lines of everything that is printed.
fn print(mut g: Game) -> Vec<String> {
    let mut out = files(&mut g);
    out.extend(uses(&g));
    out
}

/// What the things that are printed are for, and why what isn't is not.
fn uses(g: &Game) -> Vec<String> {
    let mut out = vec![];
    for &k in g.blocks.keys() {
        match crate::lift::lift(g, k) {
            Ok(l) => out.extend(crate::lift::text(g, &l).uses),
            Err(e) => out.push(e),
        }
    }
    out
}

/// The lines of the crate that is printed.
fn files(g: &mut Game) -> Vec<String> {
    let ks: Vec<u32> = g.blocks.keys().copied().collect();
    let mut out = vec![];
    let all = crate::whole::whole(g, &ks, Path::new("guest")).unwrap();
    for (_, t) in all.files {
        out.extend(t.lines().map(|l| l.trim().to_string()));
    }
    out
}

fn listed(g: &Game) -> BTreeSet<String> {
    let clashes = g.facts.clashes().map(|c| c.to_string());
    let theirs = crate::astray::theirs(g);
    (clashes.chain(crate::astray::astray(g)).chain(theirs)).collect()
}

/// Every kind of fact there is, each other than what the code or the print
/// has it without: a line of the print goes by it, or it is listed just so,
/// and nothing else is. A person's, and then the same by agents.
#[test]
fn what_a_person_says_holds_or_is_listed() {
    // `what = is` in a file, after the table it is in.
    let fact = |what: &str, is: &str| format!("{what} = {{ is = {is}, by = \"person\" }}\n");
    let typed = |f: &str, t: &str, size: &str| {
        let (kind, name) = t.split_once(' ').unwrap();
        let of = fact(f, &format!("\"{t} *\""));
        of + &format!("[{kind}.{name}]\n") + &fact("size", size)
    };
    let (f, q) = ("[@F]\nparam.0.type", "[@Q]\nparam.0.type");
    let (a, aq) = (typed(f, "struct A", "16"), typed(q, "struct A", "16"));
    let af = a.clone() + &fact("field.4.type", "\"u32\"");
    let ab = aq.clone() + &fact("field.8-3-2.type", "\"u32\"");
    let next =
        fact("field.4.type", "\"struct A *\"") + "[@F]\n" + &fact("param.0.type", "\"struct A *\"");
    let next = "[struct.A]\n".to_string() + &fact("size", "16") + &next;
    let u = typed(f, "union U", "16");
    let um = u.clone() + &fact("member.m.type", "\"u32[4]\"");
    let b = "[struct.B]\n".to_string() + &fact("size", "12") + "[@G]\n";
    // What `g` gives is a pointer by what it is loaded from.
    let given = typed("[global.0x02000000]\ntype", "struct A", "16") + "[@G]\n";
    let e = "[@Q]\n".to_string() + &fact("param.1.type", "\"enum E\"") + "[enum.E]\n";
    let eu = e.clone() + &fact("type", "\"u32\"");
    let eg = eu.clone() + &fact("value.5.name", "\"GO\"");
    let (f, g, q, a_, j) = ("[@F]\n", "[@G]\n", "[@Q]\n", "[@A]\n", "[@J]\n");
    let d = "[global.0x02000000]\n";
    // Where, what, a line that only then is printed, and what is listed.
    let all: [(&str, &str, &str, &str, &str); 92] = [
        (f, "name", "\"jump\"", "jump(D_02000000, a1, a2, g)?;", ""),
        (f, "about", "\"Jumps.\"", "/// Jumps.", ""),
        (f, "module", "\"jumps.c\"", "// in jumps.c", ""),
        // It hands on two more as they came.
        (
            f,
            "takes",
            "1",
            "pub fn f_08000034(a0: Ptr<u32>, g: &mut Game) -> Result<u32, Exit> {",
            "",
        ),
        (
            f,
            "takes",
            "0",
            "",
            "function 0x08000034 takes: the code uses more registers as they came",
        ),
        (
            j,
            "takes",
            "1",
            "",
            "function 0x08000088 takes: the code uses more registers as they came",
        ),
        (
            q,
            "takes",
            "3",
            "pub fn f_08000068(a0: Ptr<u32>, a1: u32, a2: u32, g: &mut Game) -> bool {",
            "",
        ),
        // Nobody reads the one, and the other is read.
        (
            j,
            "returns",
            "\"u32\"",
            "pub fn f_08000088(a0: u32, mut a1: u32, g: &mut Game) -> u32 {",
            "",
        ),
        (
            g,
            "returns",
            "\"void\"",
            "",
            "function 0x0800005c returns: function 0x08000034 uses what it gives",
        ),
        (g, "returns", "\"s8\"", "g[D_02000000] as i8", ""),
        (
            &b,
            "returns",
            "\"struct B\"",
            "",
            "function 0x0800005c returns: function 0x08000034 uses what it gives\n\
            function 0x0800005c returns: struct B is given in memory, whose address the function takes: param.0",
        ),
        (
            g,
            "returns",
            "\"void *\"",
            "",
            "function 0x0800005c returns: the print has a number, for nobody says what void * is to",
        ),
        (
            g,
            "returns",
            "\"struct No *\"",
            "",
            "function 0x0800005c returns: the print has a number, for nobody says what struct No * is to",
        ),
        (
            &given,
            "returns",
            "\"not known\"",
            "g[D_02000000].addr()",
            "function 0x0800005c returns type: not known (a person), \
            but a rule says struct A *: what flows in and out of it",
        ),
        (
            f,
            "param.0.type",
            "\"u8\"",
            "f_08000034(D_02000000.addr() as u8, a1, a2, g)?;",
            "function 0x08000034 param.0 type: u8 (a person), \
            but a rule says u32 *: what flows in and out of it\nfunction 0x08000034 param.0: the code uses it as an address",
        ),
        (
            f,
            "param.0.type",
            "\"s16 *\"",
            "pub fn f_08000034(a0: Ptr<i16>, a1: u32, a2: u32, g: &mut Game) -> Result<u32, Exit> {",
            "",
        ),
        (
            f,
            "param.0.type",
            "\"not known\"",
            "let v1: u32 = a0.u32(4).load(g); // 0x08000038-r4",
            "function 0x08000034 param.0 type: \
            not known (a person), but a rule says u32 *: what flows in and out of it",
        ),
        (
            f,
            "param.0.name",
            "\"from\"",
            "let v1: u32 = from.add(1).load(g); // 0x08000038-r4",
            "",
        ),
        (f, "param.0.about", "\"Where.\"", "a0: Where.", ""),
        (
            a_,
            "case.0.5.returns",
            "\"u16 *\"",
            "pub const D_02000004: Ptr<Ptr<u16>> = Ptr::at(0x02000004);",
            "",
        ),
        (
            a_,
            "case.0.6.returns",
            "\"u16 *\"",
            "",
            "function 0x08000080 case.0.0x6: no call passes that",
        ),
        (
            a_,
            "case.0.5.returns",
            "\"u8\"",
            "",
            "function 0x08000080 case.0.0x5: u8 says nothing there, only a pointer to what is described does",
        ),
        (
            a_,
            "case.0.5.returns",
            "\"s16\"",
            "",
            "function 0x08000080 case.0.0x5: s16 says nothing there, only a pointer to what is described does",
        ),
        (
            a_,
            "case.0.5.returns",
            "\"void\"",
            "",
            "function 0x08000080 case.0.0x5: void says nothing there, only a pointer to what is described does",
        ),
        (
            a_,
            "case.0.5.returns",
            "\"struct No *\"",
            "",
            "function 0x08000080 case.0.0x5: struct No * says nothing there, only a pointer to what is described does",
        ),
        (
            f,
            "local.0x08000038-r4.type",
            "\"s16\"",
            "",
            "function 0x08000034 local.0x08000038-r4 type: the code holds u32 there",
        ),
        (
            f,
            "local.0x08000038-r4.type",
            "\"s16 *\"",
            "let p1: Ptr<i16> = Ptr::at(a0.add(1).load(g)); // 0x08000038-r4",
            "",
        ),
        (
            &next,
            "local.0x08000038-r4.type",
            "\"not known\"",
            "let f4: u32 = g[a0].f4.addr(); // 0x08000038-r4",
            "",
        ),
        (
            f,
            "local.0x08000038-r4.name",
            "\"n\"",
            "let n: u32 = a0.add(1).load(g); // 0x08000038-r4",
            "",
        ),
        (
            f,
            "local.0x08000038-r4.about",
            "\"How many.\"",
            "v1: How many.",
            "",
        ),
        (
            f,
            "local.0x0800003a-r4.name",
            "\"n\"",
            "",
            "function 0x08000034 local.0x0800003a-r4: no variable is made there",
        ),
        // The larger of two arguments is in the second's variable.
        (
            j,
            "local.0x0800008e-join-r0.type",
            "\"s16\"",
            "",
            "function 0x08000088 local.0x0800008e-join-r0 type: the code holds u32 there",
        ),
        (
            j,
            "local.0x0800008e-join-r0.name",
            "\"most\"",
            "",
            "function 0x08000088 local.0x0800008e-join-r0 name: it is one variable with param.1 in the print",
        ),
        (
            j,
            "local.0x0800008e-join-r0.about",
            "\"Most.\"",
            "",
            "function 0x08000088 local.0x0800008e-join-r0 about: it is one variable with param.1 in the print",
        ),
        (
            j,
            "local.0x0800008e-join-r1.type",
            "\"s16\"",
            "",
            "function 0x08000088 local.0x0800008e-join-r1 type: it has no variable of its own in the print",
        ),
        (
            j,
            "local.0x0800008e-join-r1.name",
            "\"n\"",
            "",
            "function 0x08000088 local.0x0800008e-join-r1 name: it has no variable of its own in the print",
        ),
        (
            j,
            "local.0x0800008e-join-r1.about",
            "\"Most.\"",
            "",
            "function 0x08000088 local.0x0800008e-join-r1 about: it has no variable of its own in the print",
        ),
        (
            f,
            "stack.0x10.type",
            "\"u16[4]\"",
            "let buf: Ptr<Arr<u16, 4>> = g.local(0); // stack.0x10",
            "",
        ),
        (
            f,
            "stack.0x10.type",
            "\"u32\"",
            "",
            "function 0x08000034 stack.0x10 type: u32 (a person), but a rule says u8 [8]: \
            given 4 bytes, but the code uses more from there",
        ),
        (
            f,
            "stack.0x10.type",
            "\"u32[8]\"",
            "",
            "function 0x08000034 stack.0x10 type: u32[8] (a person), but a rule says u8 [8]: \
            given 32 bytes, but the frame has no room for that there",
        ),
        (
            f,
            "stack.0xc.type",
            "\"u32\"",
            "",
            "function 0x08000034 stack.0xc: none starts there; these do: 0x10",
        ),
        (
            f,
            "stack.0x10.name",
            "\"pair\"",
            "let pair: Ptr<Arr<u32, 2>> = g.local(0); // stack.0x10",
            "",
        ),
        (f, "stack.0x10.about", "\"Both.\"", "buf: Both.", ""),
        (
            f,
            "call.0x08000046.passes",
            "1",
            "call(v2, &[buf.first().addr()], g)?;",
            "",
        ),
        (
            f,
            "call.0x08000046.passes",
            "6",
            "",
            "call.0x08000046 passes: the code shows 4",
        ),
        (
            f,
            "call.0x0800004a.passes",
            "1",
            "",
            "call.0x0800004a: no call through a pointer there",
        ),
        (d, "type", "\"u8\"", "g[D_02000000.u32(0)]", ""),
        (
            d,
            "type",
            "\"not known\"",
            "g[at(0x02000000).u32(0)]",
            "global 0x02000000 type: not known (a person), but an access says u32: accessed this wide",
        ),
        (
            d,
            "name",
            "\"gOne\"",
            "pub const gOne: Ptr<u32> = Ptr::at(0x02000000);",
            "",
        ),
        (d, "about", "\"One.\"", "D_02000000: One.", ""),
        (
            "[global.0x02000100]\n",
            "type",
            "\"u8\"",
            "",
            "global 0x02000100: nothing mentions that address",
        ),
        // The code loads 4 and 8 bytes in.
        (
            "[@Q]\nparam.0.type = { is = \"struct A *\", by = \"person\" }\n[struct.A]\n",
            "size",
            "4",
            "",
            "struct A size: function 0x08000034 uses 4 bytes at 0x4\n\
            struct A size: function 0x08000068 uses 4 bytes at 0x8",
        ),
        (
            "[struct.A]\n",
            "size",
            "4",
            "",
            "struct A: nothing is said to be one",
        ),
        (&a, "name", "\"Actor\"", "pub struct Actor {", ""),
        (&a, "about", "\"Acts.\"", "A: Acts.", ""),
        (
            &a,
            "field.4.type",
            "\"u8\"",
            "pub f4: u8,",
            "struct A field.0x4: function 0x08000034 uses 4 bytes there",
        ),
        (
            &a,
            "field.4.type",
            "\"s32\"",
            "let f4: u32 = g[a0].f4 as u32; // 0x08000038-r4",
            "",
        ),
        (
            &af,
            "field.4.name",
            "\"speed\"",
            "let speed: u32 = g[a0].speed; // 0x08000038-r4",
            "",
        ),
        (&af, "field.4.about", "\"Goes.\"", "A.f4: Goes.", ""),
        (
            &aq,
            "field.8-3-2.type",
            "\"u32\"",
            "g[a0].f8_3() != 0 && a1 == 5",
            "",
        ),
        (
            &ab,
            "field.8-3-2.name",
            "\"way\"",
            "g[a0].way() != 0 && a1 == 5",
            "",
        ),
        (&ab, "field.8-3-2.about", "\"Ways.\"", "A.f8_3: Ways.", ""),
        (
            &u,
            "member.m.type",
            "\"u32[4]\"",
            "let m: u32 = g[a0].m[1]; // 0x08000038-r4",
            "",
        ),
        (&u, "member.m.type", "\"u8\"", "pub m: Part<u8, 0x0>,", ""),
        (&um, "member.m.about", "\"Most.\"", "U.m: Most.", ""),
        (&um, "name", "\"Any\"", "pub struct Any {", ""),
        (&um, "about", "\"All.\"", "U: All.", ""),
        (
            &eg,
            "name",
            "\"Ways\"",
            "pub const GO: u32 = 0x5; // enum E, Ways",
            "",
        ),
        (
            &eg,
            "about",
            "\"Where to.\"",
            "pub const GO: u32 = 0x5; // enum E: Where to.",
            "",
        ),
        (
            &eu,
            "value.5.name",
            "\"GO\"",
            "a0.add(2).load(g) & 0x18 != 0 && a1 == GO",
            "",
        ),
        (&eg, "value.5.about", "\"Off.\"", "GO: Off.", ""),
        (
            &e,
            "type",
            "\"u8\"",
            "pub fn f_08000068(a0: Ptr<u32>, a1: u8, g: &mut Game) -> bool {",
            "",
        ),
        // What a function is passed is a number too, whatever it is called by.
        (
            g,
            "returns",
            "\"void (*)(u8)\"",
            "",
            "function 0x0800005c returns: the print has a number, and call.ADDR.passes says what calls through it pass",
        ),
        (
            d,
            "type",
            "\"void (*)(u8)\"",
            "",
            "global 0x02000000: the print has a number, and call.ADDR.passes says what calls through it pass",
        ),
        (
            f,
            "param.1.type",
            "\"void (*)(u8)\"",
            "",
            "function 0x08000034 param.1: the print has a number, and call.ADDR.passes says what calls through it pass",
        ),
        (
            f,
            "local.0x08000038-r4.type",
            "\"void (*)(u8)\"",
            "",
            "function 0x08000034 local.0x08000038-r4: the print has a number, and call.ADDR.passes says what calls through it pass",
        ),
        (
            &a,
            "field.4.type",
            "\"void (*)(u8)\"",
            "let f4: u32 = g[a0].f4; // 0x08000038-r4",
            "",
        ),
        // Only its bits are looked at.
        (
            q,
            "local.0x08000068-r2.type",
            "\"s16 *\"",
            "",
            "function 0x08000068 local.0x08000068-r2 type: it has no variable of its own in the print",
        ),
        // Nobody gave their types.
        (
            &a,
            "field.4.name",
            "\"speed\"",
            "let v1: u32 = a0.u32(4).load(g); // 0x08000038-r4; A.4: speed",
            "",
        ),
        (
            &a,
            "field.12.name",
            "\"far\"",
            "",
            "struct A field.0xc: nobody says what type it is, and without one the print has no such thing",
        ),
        (
            &a,
            "field.12.about",
            "\"Far.\"",
            "",
            "struct A field.0xc: nobody says what type it is, and without one the print has no such thing",
        ),
        (
            &aq,
            "field.8-3-2.name",
            "\"way\"",
            "",
            "struct A field.0x8-3-2: nobody says what type it is, and without one the print has no such thing",
        ),
        (
            &aq,
            "field.8-3-2.about",
            "\"Ways.\"",
            "",
            "struct A field.0x8-3-2: nobody says what type it is, and without one the print has no such thing",
        ),
        (
            &u,
            "member.m.about",
            "\"Most.\"",
            "",
            "union U member.m: nobody says what type it is, and without one the print has no such thing",
        ),
        (
            &eu,
            "value.9.about",
            "\"Nine.\"",
            "",
            "enum E value.9: nobody says what 9 of enum E is called",
        ),
        (
            &eu,
            "name",
            "\"Ways\"",
            "",
            "enum E: none of its values has a name, and only those are printed",
        ),
        (
            &eu,
            "about",
            "\"Ways.\"",
            "",
            "enum E: none of its values has a name, and only those are printed",
        ),
        (
            "[enum.Z]\n",
            "type",
            "\"u8\"",
            "",
            "enum Z: nothing is said to be one",
        ),
        (
            "[struct.Z]\n",
            "field.0.type",
            "\"u8\"",
            "pub struct Z {",
            "struct Z: nothing is said to be one",
        ),
        (
            "[global.0x02000100]\n",
            "about",
            "\"Far.\"",
            "",
            "global 0x02000100: nothing mentions that address",
        ),
        (
            "[global.0x02000200]\n",
            "name",
            "\"gData\"",
            "",
            "global 0x02000200: only data, or code that isn't converted, mentions that address",
        ),
        // Who calls it has pushed lr there.
        (
            f,
            "takes",
            "5",
            "/// reads r14 as it came, to pass it to 0x08000034 as argument 4",
            "function 0x08000034 takes: function 0x0800000c has no such argument for it",
        ),
    ];
    let agents = |what: &str, is: &str| {
        format!("{what} = {{ is = {is}, by = \"agents\", sure = 90, why = \"w\" }}\n")
    };
    // Without its type an enum is none, so there what is over it goes.
    let kept = |at: &str| at != e;
    let before = all.iter().map(|a| if kept(a.0) { a.0 } else { "" });
    let was = each(before, |g| (listed(&g), print(g)));
    let one = |&(at, what, is, line, list): &(&str, &str, &str, &str, &str)| {
        let mut wrong = String::new();
        assert!(!line.is_empty() || !list.is_empty());
        let (was, lines) = &was[if kept(at) { at } else { "" }];
        let has = |lines: &[String]| lines.iter().any(|l| l == line);
        let had = has(lines);
        for (who, fact) in [("a person", fact(what, is)), ("agents", agents(what, is))] {
            let after = game(&(at.to_string() + &fact));
            let now = listed(&after);
            let new: Vec<&str> = now.difference(was).map(String::as_str).collect();
            let shown = line.is_empty() || !had && has(&print(after));
            if !shown || new.join("\n") != list.replace("(a person)", &format!("({who})")) {
                wrong += &format!("{at}{fact}: {shown} {new:?}\n");
            }
        }
        wrong
    };
    let wrong: String = all.par_iter().map(one).collect();
    assert!(wrong.is_empty(), "{wrong}");
}

/// A name nobody is sure of is a remark, and nothing goes by it.
#[test]
fn an_unsure_name_is_a_remark() {
    let by = |what: &str, is: &str| {
        format!("{what} = {{ is = {is}, by = \"agents\", sure = 50, why = \"w\" }}\n")
    };
    let a = "[@F]\nparam.0.type = { is = \"struct A *\", by = \"person\" }\n\
             [struct.A]\nsize = { is = 16, by = \"person\" }\n";
    let e = "[@Q]\nparam.1.type = { is = \"enum E\", by = \"person\" }\n[enum.E]\n\
             type = { is = \"u32\", by = \"person\" }\n";
    let eg = e.to_string() + "value.5.name = { is = \"GO\", by = \"person\" }\n";
    let (f, d) = ("[@F]\n", "[global.0x02000000]\n");
    let all = [
        (f, "name", "hop", "// f_08000034: hop?"),
        (f, "module", "a.c", "a.c?"),
        (f, "param.0.name", "from", "// a0: from?"),
        (f, "local.0x08000038-r4.name", "n", "// 0x08000038-r4, n?"),
        (f, "stack.0x10.name", "pair", "// buf: pair?; stack.0x10"),
        (d, "name", "gOne", "// D_02000000: gOne?"),
        (a, "name", "Act", "// A: Act?"),
        (a, "field.4.name", "speed", "; A.4: speed?"),
        (e, "value.5.name", "GO", "a1 == 5 // 5: GO?"),
        (
            &eg,
            "name",
            "Ways",
            "pub const GO: u32 = 0x5; // enum E, Ways?",
        ),
    ];
    let was = each(all.iter().map(|a| a.0), |g| listed(&g));
    for (at, what, is, line) in all {
        let t = at.to_string() + &by(what, &format!("{is:?}"));
        let g = game(&t);
        assert!(listed(&g).is_subset(&was[at]), "{t}");
        let all = print(g);
        assert!(all.iter().any(|l| l.ends_with(line)), "{t}{all:#?}");
        assert!(
            !all.iter().any(|l| l.contains(&format!("const {is}"))),
            "{t}"
        );
    }
}

/// What someone looked for in vain nobody is asked for again, and no name
/// that is trusted less is used in its place.
#[test]
fn what_nobody_can_know_is_settled() {
    let asks = |g: &Game| -> BTreeSet<String> {
        let fs = g.values.values().flatten();
        let all = fs.flat_map(|f| crate::stuck::of(g, f).into_keys());
        all.map(|a| a.to_string()).collect()
    };
    let fact = |what: &str, is: &str| format!("{what} = {{ is = \"{is}\", by = \"person\" }}\n");
    for (at, what, before, of) in [
        (
            "[@F]\n",
            "param.0.type",
            "void *",
            "function 0x08000034 param.0",
        ),
        (
            "[@F]\n",
            "stack.0x10.type",
            "",
            "function 0x08000034 stack.0x10",
        ),
        ("[@A]\n", "param.0.type", "", "function 0x08000080 param.0"),
        (
            "[global.0x02000000]\n",
            "type",
            "void *",
            "global 0x02000000 (indexed)",
        ),
    ] {
        let was = match before {
            "" => at.to_string(),
            t => at.to_string() + &fact(what, t),
        };
        assert!(asks(&game(&was)).contains(of), "{of}");
        let now = game(&(at.to_string() + &fact(what, "not known")));
        assert!(!asks(&now).contains(of), "{of}");
    }
}

/// What the code has otherwise than the decompilation is told too.
#[test]
fn a_wrong_decompilation_is_told() {
    let fact = |what: &str, is: &str| format!("{what} = {{ is = {is}, by = \"decompilation\" }}\n");
    let a = "[@F]\n".to_string()
        + &fact("param.0.type", "\"struct A *\"")
        + "[struct.A]\n"
        + &fact("size", "16");
    for (t, why) in [
        (
            a + &fact("field.4.type", "\"u8\""),
            "struct A field.0x4: function 0x08000034 uses 4 bytes there",
        ),
        (
            "[@J]\n".to_string() + &fact("takes", "1"),
            "function 0x08000088 takes: the code uses more registers as they came",
        ),
        (
            "[@G]\n".to_string() + &fact("returns", "\"void\""),
            "function 0x0800005c returns: function 0x08000034 uses what it gives",
        ),
    ] {
        assert!(
            listed(&game(&t)).contains(why),
            "{t}{:?}",
            listed(&game(&t))
        );
    }
}

/// Every kind of fact at every place it can be put: what it says is so
/// without it, or it changes the print, or it is refused or listed.
#[test]
fn no_fact_vanishes_wherever_it_is() {
    let fact = |what: &str, is: &str| format!("{what} = {{ is = \"{is}\", by = \"person\" }}\n");
    let sa = "[struct.A]\n".to_string() + "size = { is = 16, by = \"person\" }\n";
    let to_a = |at: &str| at.to_string() + &fact("param.0.type", "struct A *") + &sa;
    // A call more than is there leaves it with what nobody passes.
    let gone = "[@Q]\ntakes = { is = 1, by = \"person\" }\n";
    let union = "[@F]\n".to_string()
        + &fact("param.0.type", "union U *")
        + "[union.U]\nsize = { is = 16, by = \"person\" }\n";
    let all = "[global.0x02000000]\n".to_string() + &fact("type", "u32[4]");
    let e = "[@Q]\n".to_string()
        + &fact("param.1.type", "enum E")
        + "[enum.E]\n"
        + &fact("type", "u32");
    let places: Vec<(String, &str)> = [
        // The pointer, one that is only passed on, one the other reads.
        ("[@F]\n", "param.0."),
        ("[@F]\n", "param.1."),
        ("[@Q]\n", "param.1."),
        ("[@Q]\n", "param.7."),
        // A variable, and none of its own.
        ("[@F]\n", "local.0x08000038-r4."),
        ("[@Q]\n", "local.0x08000068-r2."),
        ("[@F]\n", "local.0x08000038-r5."),
        ("[@F]\n", "stack.0x10."),
        ("[@F]\n", "stack.0xc."),
        // Not converted.
        (gone, ""),
        (gone, "param.0."),
        (gone, "local.0x08000068-r2."),
        (gone, "stack.0x10."),
        // No function.
        ("[function.0x08000100]\n", ""),
        ("[function.0x08000100]\n", "param.0."),
        ("[@F]\n", ""),
        ("[@A]\n", ""),
        ("[@G]\n", ""),
        ("[@J]\n", ""),
        // Its own, inside another, between two of that, and nobody's.
        ("[global.0x02000000]\n", ""),
        ("[global.0x02000004]\n", ""),
        ("[global.0x02000100]\n", ""),
        ("[global.0x03000010]\n", ""),
        // Only data mentions it.
        ("[global.0x02000200]\n", ""),
    ]
    .map(|(a, b)| (a.to_string(), b))
    .into_iter()
    .chain([
        (all.clone() + "[global.0x02000004]\n", ""),
        (all.clone() + "[global.0x02000006]\n", ""),
        (all + "[global.0x0200000c]\n", ""),
        (to_a("[@F]\n"), "field.4."),
        (to_a("[@F]\n"), "field.6."),
        (to_a("[@F]\n"), "field.12."),
        (to_a("[@Q]\n"), "field.8-3-2."),
        (to_a("[@Q]\n"), "field.4-3-2."),
        (union, "member.m."),
        ("[struct.Z]\n".into(), ""),
        ("[struct.Z]\n".into(), "field.0."),
        ("[enum.Z]\n".into(), ""),
        (e.clone(), ""),
        (e.clone(), "value.5."),
        (e, "value.9."),
    ])
    .collect();
    let types = [
        "u8",
        "s8",
        "u16",
        "s16",
        "u32",
        "s32",
        "bool8",
        "bool32",
        "u8 *",
        "s16 *",
        "void *",
        "struct B",
        "struct B *",
        "struct No *",
        "u8[4]",
        "u32[2]",
        "struct B (*)[8]",
        "void (*)(u8)",
        "void (*[8])(u8)",
        "enum F",
        "u64",
        "not known",
    ];
    let more = "[struct.B]\nsize = { is = 8, by = \"person\" }\n[enum.F]\n".to_string()
        + &fact("type", "u8");
    let speakers = [
        "by = \"person\"",
        "by = \"agents\", sure = 90, why = \"w\"",
        "by = \"guess\", sure = 90, why = \"w\"",
    ];
    let one = |(at, what): &(String, &str)| -> String {
        let all = more.clone() + at;
        let mut was = with(&all);
        let toml = was.wrong.iter().any(|w| w.contains("TOML"));
        assert!(!toml, "{all}{:?}", was.wrong);
        let (wrong, list) = (was.wrong.clone(), listed(&was));
        let (files_, uses_) = (files(&mut was), uses(&was));
        let of_type = |k: &'static str| types.map(|t| (k, format!("\"{t}\"")));
        let mut facts = ["name", "about"]
            .map(|k| (k, "\"x_y\"".to_string()))
            .to_vec();
        facts.extend(of_type("type"));
        if what.is_empty() && at.starts_with("[@") | at.starts_with("[function") {
            facts.extend(of_type("returns"));
            facts.extend([("module", "\"x.c\"".into()), ("takes", "3".into())]);
        }
        if at.starts_with("[@A]") {
            facts.extend(of_type("case.0.5.returns"));
        }
        if at.contains("[struct.Z]") || at.contains("[union") {
            facts.push(("size", "12".into()));
        }
        // That nobody knows is seen where it is asked for; a word is one
        // without a type, and the others are what the code shows.
        facts.retain(|(k, is)| {
            let said = [("takes", "3"), ("stack.0x10.type", "\"u32[2]\"")];
            let same = ["\"not known\"", "\"u32\"", "\"bool32\""].contains(&is.as_str());
            !same && !said.contains(&(&format!("{what}{k}"), is))
        });
        let of = |by: &&str| {
            let mut silent = String::new();
            for (k, is) in &facts {
                let f = format!("{what}{k} = {{ is = {is}, {by} }}\n");
                let mut now = with(&(all.clone() + &f));
                assert!(
                    !now.wrong.iter().any(|w| w.contains("an agent says how")),
                    "{:?}",
                    now.wrong
                );
                if now.wrong == wrong
                    && listed(&now) == list
                    && files(&mut now) == files_
                    && uses(&now) == uses_
                {
                    silent += &format!("{at}{f}\n");
                }
            }
            silent
        };
        speakers.par_iter().map(of).collect()
    };
    let silent: String = places.par_iter().map(one).collect();
    assert!(silent.is_empty(), "{silent}");
}

/// What only code without a print mentions is listed, whatever it has none
/// for, and so is what nothing goes by in one that has.
#[test]
fn what_only_code_without_a_print_mentions_is_listed() {
    // Where `a` is, which main calls.
    const AT: u32 = 0x0800_0081;
    // Each has r0 = 0x02000300 and ends in that word.
    let all: [(&[u16], &str); 8] = [
        // swi 5; [r0] = r0; bx lr
        (&[0x4801, 0xdf05, 0x6000, 0x4770], "BIOS wait 0x5"),
        // r4 = r0; [r0] = r4; bx lr
        (&[0x4801, 0x1c04, 0x6004, 0x4770], "doesn't give r4 back"),
        // sub sp, #4; [r0] = r0; bx lr
        (&[0x4801, 0xb081, 0x6000, 0x4770], "doesn't give sp back"),
        // r1 = [r0]; mov pc, r1
        (&[0x4801, 0x6801, 0x468f, 0x4770], "leaves by a jump"),
        // [r0] = r4; bx lr
        (&[0x4801, 0x6004, 0x4770, 0], "reads r4 as it came"),
        // r1 = r12; [r0] = r1; bx lr
        (&[0x4801, 0x4661, 0x6001, 0x4770], "reads r12 as it came"),
        // r1 += r2; bvs 1f; [r0] = r1; 1: bx lr
        (&[0x4802, 0x1889, 0xd600, 0x6001, 0x4770, 0], "no form for"),
        // r0 = 1; bx lr
        (&[0x4801, 0x2001, 0x4770, 0], ""),
    ];
    for (code, why) in all {
        let code = [code, &[0x0300, 0x0200]].concat();
        for what in ["name", "about", "type"] {
            let is = if what == "type" { "u8" } else { "far" };
            let fact =
                format!("[global.0x02000300]\n{what} = {{ is = \"{is}\", by = \"person\" }}\n");
            let g = with_a(&fact, &code);
            let is = crate::lift::lift(&g, AT).err().unwrap_or_default();
            assert!(
                is.starts_with(why) && is.is_empty() == why.is_empty(),
                "{why}: {is:?}"
            );
            let list =
                "global 0x02000300: only data, or code that isn't converted, mentions that address";
            assert!(listed(&g).contains(list), "{why} {what}: {:?}", listed(&g));
        }
    }
}

/// What is said of a global is in the print whatever the code does with its
/// address, or it is listed: where the print has it as a number that may be
/// none.
#[test]
fn a_global_is_named_at_every_use_of_its_address() {
    const AT: u32 = 0x0800_0081;
    // Each is a(n) with 0x02000300 in its pool, in r1 unless it says so.
    let (as_one, as_bits) = (true, false);
    let all: [(&str, &[u16], bool); 17] = [
        ("returned", &[0x4800, 0x4770], as_one),
        ("stored", &[0x4901, 0x6001, 0x4770, 0], as_one),
        // push {lr}; q(n, 0x02000300), or q(0x02000300, r1); pop {r1}; bx r1
        (
            "passed",
            &[0xb500, 0x4902, 0xf7ff, 0xfff0, 0xbc02, 0x4708],
            as_one,
        ),
        (
            "passed as a pointer",
            &[0xb500, 0x4802, 0xf7ff, 0xfff0, 0xbc02, 0x4708],
            as_one,
        ),
        // r0 = r0 == r1
        (
            "compared",
            &[0x4902, 0x4288, 0xd000, 0x2000, 0x4770, 0],
            as_one,
        ),
        (
            "ordered",
            &[0x4902, 0x4288, 0xd300, 0x2000, 0x4770, 0],
            as_one,
        ),
        // r0 = 0 or r1
        (
            "chosen",
            &[0x2800, 0xd001, 0x4801, 0x4770, 0x4770, 0],
            as_one,
        ),
        ("loaded", &[0x4901, 0x6808, 0x4770, 0], as_one),
        ("set", &[0x4901, 0x6008, 0x4770, 0], as_one),
        ("indexed", &[0x4901, 0x5c08, 0x4770, 0], as_one),
        (
            "indexed by words",
            &[0x4901, 0x0080, 0x5808, 0x4770],
            as_one,
        ),
        ("added", &[0x4901, 0x1840, 0x4770, 0], as_one),
        ("taken off", &[0x4901, 0x1a40, 0x4770, 0], as_one),
        ("masked", &[0x4901, 0x4008, 0x4770, 0], as_bits),
        ("or", &[0x4901, 0x4308, 0x4770, 0], as_bits),
        ("xor", &[0x4901, 0x4048, 0x4770, 0], as_bits),
        ("multiplied", &[0x4901, 0x4348, 0x4770, 0], as_bits),
    ];
    let speakers = [
        "by = \"person\"",
        "by = \"agents\", sure = 90, why = \"w\"",
        "by = \"agents\", sure = 30, why = \"w\"",
    ];
    let mut wrong = String::new();
    for (used, code, as_one) in all {
        // The pool is on a word, after what the loads count from.
        let code = [code, &[0x0300, 0x0200]].concat();
        for (what, is) in [
            ("name", "far"),
            ("about", "far"),
            ("type", "u8"),
            ("type", "s16[2]"),
        ] {
            for by in speakers {
                let fact = format!("[global.0x02000300]\n{what} = {{ is = \"{is}\", {by} }}\n");
                let g = with_a(&fact, &code);
                let t = match crate::lift::lift(&g, AT) {
                    Ok(l) => crate::lift::text(&g, &l),
                    Err(e) => panic!("{used}: {e}"),
                };
                let as_type = what == "type" && !listed(&g).iter().any(|l| l.contains("02000300"));
                let named = match what {
                    "about" => t.uses.iter().any(|u| u.ends_with(": far")),
                    "name" => t.text.contains("far"),
                    _ => t.text.contains("D_02000300"),
                };
                let list = "global 0x02000300: the print has it only as a number, \
                            which may be no address";
                let told = listed(&g).contains(list);
                let fine = match what {
                    "type" => as_type && named || told,
                    _ => named == as_one && told != as_one,
                };
                if !fine {
                    let all = listed(&g);
                    wrong += &format!("{used} {fact}{named} {all:?}\n{}\n", t.text);
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

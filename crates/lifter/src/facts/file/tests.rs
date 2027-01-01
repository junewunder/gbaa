use super::*;

const SHA: &str = "0000000000000000000000000000000000000000";

fn head(t: &str) -> String {
    if t.contains("[facts]") {
        return t.to_string();
    }
    format!("[facts]\nformat = 1\nrom_sha1 = \"{SHA}\"\n{t}")
}

fn over(names: &str, texts: &[&str]) -> (SourceMap, Facts, Vec<String>) {
    let mut d = Doc::default();
    for (i, t) in texts.iter().enumerate() {
        d.add(&format!("{i}.toml"), &head(t), SHA);
    }
    let names = format!("[map]\nrom_sha1 = \"{SHA}\"\nformat = 1\n{names}");
    let decomp = SourceMap::from_texts(SHA, &[&names]).unwrap();
    let mut f = Facts::default();
    let (map, wrong) = d.meet(SHA, &[&names], decomp, &mut f).unwrap();
    (map, f, wrong)
}

fn read(texts: &[&str]) -> (SourceMap, Facts, Vec<String>) {
    over("", texts)
}

/// The reference's own example, whole.
#[test]
fn the_documents_example_reads() {
    let doc = include_str!("../../../../../docs/facts-file.md");
    let toml = doc.split("```toml\n").nth(1).unwrap().split("```").next();
    let (map, f, wrong) = read(&[toml.unwrap()]);
    assert_eq!(wrong, Vec::<String>::new());
    let actor = Ty::Named("struct Actor".into());
    let ty = |s: Spot| f.ty(&s).unwrap().ty.clone().unwrap();
    assert_eq!(
        ty(Spot::Param(0x0800_1234, 0)),
        Ty::Ptr(Box::new(actor.clone()))
    );
    assert_eq!(
        ty(Spot::Global(0x0300_1000)),
        Ty::Array(Box::new(actor.clone()), 16)
    );
    assert_eq!(ty(Spot::Field("struct Actor".into(), 0x12)), Ty::U8);
    assert_eq!(map.typed.size(&actor), 0x20);
    assert_eq!(f.name(&Thing::Func(0x0800_1234)), Some("damage_actor"));
    assert_eq!(f.name(&Thing::Module(0x0800_1234)), None);
    assert_eq!(f.passes(0x0800_1260), Some(1));
    assert!(f.settled(&Spot::Bits("struct Actor".into(), 0x18, 0, 3)));
    assert_eq!(f.cases(0x0800_4000).count(), 1);
    assert_eq!(f.stack(0x0800_1234).count(), 1);
    let bits = map.typed.layout("struct Actor").unwrap().bits;
    assert_eq!((bits[0].ident, bits[0].lo, bits[0].n), ("facing", 0, 3));
    // Looked at and not shown: settled, with no type.
    let s = Spot::Field("struct Actor".into(), 0x14);
    assert!(f.settled(&s) && f.ty(&s).is_none());
}

#[test]
fn what_cannot_be_read_is_said_and_the_rest_counts() {
    let (_, f, wrong) = read(&[r#"
[function.0x08000101]
name = { is = "go", by = "agents", sure = 80, why = "w" }
param.0.type = { is = "struct Nobody", by = "person" }
param.1.type = { is = "u8", by = "agents", sure = 80 }
param.2.type = { is = "u8", by = "me" }
param.x.type = { is = "u8", by = "person" }
colour = { is = "red", by = "person" }
returns = "u8"
[global.here]
name = { is = "a b", by = "person" }
[thing.1]
"#]);
    assert_eq!(f.name(&Thing::Func(0x0800_0100)), Some("go"));
    assert_eq!(f.types().count(), 0);
    assert_eq!(wrong.len(), 8, "{wrong:#?}");
    assert!(wrong.iter().all(|w| w.starts_with("0.toml: ")));
}

#[test]
fn a_file_of_another_rom_or_format_is_refused() {
    for head in [
        "format = 2\nrom_sha1 = \"0000000000000000000000000000000000000000\"",
        "format = 1\nrom_sha1 = \"1\"",
    ] {
        let t = format!(
            "[facts]\n{head}\n[global.0x02000008]\nname = {{ is = \"a\", by = \"person\" }}"
        );
        let (_, f, wrong) = read(&[&t]);
        assert_eq!((wrong.len(), f.names().count()), (1, 0));
    }
}

#[test]
fn files_lie_together_by_trust() {
    let a = r#"[struct.A]
size = { is = 8, by = "person" }
field.0.type = { is = "u8", by = "guess", sure = 50, why = "w" }
[global.0x02000000]
type = { is = "struct A", by = "person" }
[global.0x02000008]
name = { is = "one", by = "person" }"#;
    let b = r#"[struct.A]
field.0.type = { is = "u16", by = "agents", sure = 80, why = "w" }
field.4.type = { is = "struct A *", by = "person" }
[global.0x02000008]
name = { is = "two", by = "person" }"#;
    for (x, y) in [(a, b), (b, a)] {
        let (map, f, wrong) = read(&[x, y]);
        assert_eq!(wrong.len(), 1, "{wrong:?}");
        assert!(wrong[0].contains("disagree"));
        let t = |o| f.ty(&Spot::Field("struct A".into(), o)).unwrap().c.clone();
        assert_eq!((t(0), t(4)), ("u16".into(), "struct A *".into()));
        assert_eq!(map.typed.size(&Ty::Named("struct A".into())), 8);
    }
}

/// One answer of 75 in the experiment did this and sent the lifter into
/// endless recursion. Saying a size doesn't make it so.
#[test]
fn a_struct_that_holds_itself_is_an_error() {
    let (.., wrong) = read(&[r#"[struct.A]
field.0.type = { is = "struct B", by = "person" }
[struct.B]
field.0.type = { is = "struct A", by = "person" }
[struct.C]
size = { is = 8, by = "person" }
field.0.type = { is = "struct C", by = "person" }"#]);
    for s in ["struct A", "struct C"] {
        let say = format!("{s} holds itself");
        assert!(wrong.iter().any(|w| w.contains(&say)), "{wrong:?}");
    }
}

#[test]
fn a_union_is_as_long_as_its_longest() {
    let (map, f, wrong) = read(&[r#"[union.U]
size = { is = 4, by = "person" }
member.a.type = { is = "u32[4]", by = "person" }
member.b.type = { is = "u32", by = "person" }"#]);
    let of = |m: &str| f.ty(&Spot::Member("union U".into(), m.into()));
    assert_eq!(
        wrong,
        ["union U member.a: 0x10 bytes, more than the union's 0x4"]
    );
    assert!(of("a").is_none() && of("b").is_some());
    assert_eq!(map.typed.size(&Ty::Named("union U".into())), 4);
}

#[test]
fn a_name_rust_cannot_take_is_an_error_and_unknown_settles_it() {
    let (_, mut f, wrong) = read(&[r#"[function.0x08000008]
name = { is = "unknown", by = "agents", sure = 90, why = "w" }
[function.0x08000010]
name = { is = "2nd", by = "agents", sure = 90, why = "w" }
[function.0x08000018]
module = { is = "actor.c", by = "agents", sure = 90, why = "w" }"#]);
    assert_eq!(wrong.len(), 1);
    assert_eq!(f.name(&Thing::Module(0x0800_0018)), Some("actor.c"));
    let at = Thing::Func(0x0800_0008);
    let rule = Said {
        is: Some("go".to_string()),
        by: By::Rule,
        sure: 100,
        why: String::new(),
    };
    assert_eq!(f.say_name(at.clone(), rule), crate::facts::Heard::Refused);
    assert_eq!(f.name(&at), None);
}

#[test]
fn agreement_raises_trust_and_the_overruled_are_listed() {
    let say = |is: &str, by: &str| {
        format!(
            "[function.0x08000008]\nreturns = {{ is = \"{is}\", by = \"{by}\", sure = 70, why = \"w\" }}"
        )
    };
    let at = Spot::Returns(0x0800_0008);
    let (guess, agents) = (say("u32", "guess"), say("u32", "agents"));
    let (_, f, wrong) = read(&[&guess, &agents]);
    assert_eq!((f.said(&at).unwrap().by, wrong.len()), (By::Agents, 0));
    // A person settles it, whichever file is read first.
    let (u8s, s8) = (say("u8", "agents"), say("s8", "person"));
    for order in [[&agents, &u8s, &s8], [&s8, &u8s, &agents]] {
        let (_, f, wrong) = read(&order.map(|s| s.as_str()));
        assert_eq!(wrong, Vec::<String>::new());
        assert_eq!(f.ty(&at).unwrap().c, "s8");
        assert_eq!(f.clashes().count(), 2);
    }
    let (.., wrong) = read(&[&agents, &u8s]);
    assert_eq!(wrong.len(), 1);
}

const D: &str = r#"[types."struct D"]
kind = "struct"
size = 8
fields = [
  { name = "a", off = 0, size = 4, type = "u32" },
  { name = "b", off = 4, size = 4, type = "u32" },
]
[types."enum E"]
kind = "enum"
size = 1
"#;

#[test]
fn what_the_decompilation_laid_out_stays() {
    let named = r#"[struct.D]
about = { is = "x", by = "guess", sure = 50, why = "w" }
field.4.type = { is = "u16", by = "agents", sure = 90, why = "w" }
[enum.E]
value.0.name = { is = "NONE", by = "agents", sure = 90, why = "w" }"#;
    let person = r#"[struct.D]
field.4.type = { is = "s16", by = "person" }
field.0.name = { is = "first", by = "person" }"#;
    let d = Ty::Named("struct D".into());
    let (map, _, wrong) = over(D, &[named]);
    assert_eq!(wrong, Vec::<String>::new());
    assert_eq!(map.typed.size(&d), 8);
    assert_eq!(map.types["struct D"].fields[1].ty, "u32");
    assert_eq!(map.types["enum E"].size, 1);
    let (map, _, wrong) = over(D, &[named, person]);
    assert_eq!(wrong, Vec::<String>::new());
    let f = &map.types["struct D"].fields;
    assert_eq!((f[0].name.as_str(), f[1].ty.as_str()), ("first", "s16"));
}

/// Each of these was lost without a word, once.
#[test]
fn nothing_is_lost_in_silence() {
    let one = |t: &str| {
        let t = t.replace("BY", "by = \"agents\", sure = 80, why = \"w\"");
        read(&[&t]).2
    };
    for t in [
        "[struct.A]\nsize = { is = \"0x20\", BY }",
        "[struct.A]\nsize = { is = -4, BY }",
        "[enum.E]\ntype = { is = \"u64\", BY }",
        "[enum.E]\nvalue.0.name = { is = \"A\", BY }",
        "[struct.A]\nfield.0x4-3-2.name = { is = \"2 bad\", BY }",
        "[struct.A]\nfield.0x0-6-4.type = { is = \"u8\", BY }",
        "[struct.A]\nfield.0x2-4294967295-2.type = { is = \"u8\", BY }",
        "[struct.A]\nfield.0xffffffff.type = { is = \"u32\", BY }",
        "[struct.A]\nfield.0.type = { is = \"u32[65536][65536]\", BY }",
        "[struct.A]\nfield.0.type = { is = \"u32\", BY }\nfield.2.type = { is = \"u16\", BY }",
        "[struct.A]\nsize = { is = 4, BY }\nfield.4.type = { is = \"u8\", BY }",
        "[struct.A]\nfield.0.type = { is = \"struct B\", BY }",
        "[function.08001234]\nname = { is = \"a\", BY }",
        "[function.0x08001234.param]\n0.kind = { is = \"a\", BY }",
        "[function.0x08001234.param.0]",
        "[union.U]\nfield.0.type = { is = \"u8\", BY }",
        "[struct.0x03001000]\nsize = { is = 8, BY }",
        "[struct.\"a\\u0007\"]\nsize = { is = 8, BY }",
        "[union.U]\nmember.2x.type = { is = \"u8\", BY }",
        "[struct.A]\nfield.0.type = { is = \"void\", BY }",
        "[enum.E]\ntype = { is = \"s8\", BY }",
        "[global.0x03001000]\nname = { is = \"D_03002000\", BY }",
        "[global.0x03001000]\ntype = { is = \"void (*)(u8)[8]\", BY }",
        "[struct.A]\nfield.0.type = { is = \"u8\", BY }\nfield.0.name = { is = \"type\", BY }\n\
         field.1.type = { is = \"u8\", BY }\nfield.1.name = { is = \"type_\", BY }",
    ] {
        assert_eq!(one(t).len(), 1, "{t}: {:?}", one(t));
    }
    // Two fields nobody could name, and one not known, are no fault.
    let (map, f, wrong) = read(&[r#"[struct.A]
field.0.type = { is = "volatile u16", by = "person" }
field.0.name = { is = "unknown", by = "person" }
field.2.type = { is = "unsigned char", by = "person" }
field.2.name = { is = "unknown", by = "person" }
field.3.type = { is = "not known", by = "person" }
field.4-0-2.name = { is = "low", by = "person" }
[struct.B]
field.0.type = { is = "u32", by = "person" }
field.4.type = { is = "u8[0x3]", by = "person" }
[union.U]
member.word.type = { is = "u32", by = "person" }
member.bytes.type = { is = "u8[4]", by = "person" }"#]);
    assert_eq!(wrong, Vec::<String>::new());
    let fields = |s: &str| map.types[s].fields.iter().map(|f| f.name.clone());
    assert_eq!(fields("struct A").collect::<Vec<_>>(), ["f0", "f2"]);
    assert_eq!(fields("union U").collect::<Vec<_>>(), ["bytes", "word"]);
    assert_eq!(
        (map.types["struct B"].size, map.types["union U"].size),
        (8, 4)
    );
    let low = Thing::Spot(Spot::Bits("struct A".into(), 4, 0, 2));
    assert_eq!(f.name(&low), Some("low"));
}

/// Two who agree agree, however each spells it.
#[test]
fn one_type_has_one_spelling() {
    let of = |c: &str| format!("[global.0x03001000]\ntype = {{ is = \"{c}\", by = \"person\" }}");
    for (a, b) in [
        ("u8 *", "u8*"),
        ("unsigned char", "u8"),
        ("const u8 * *", "u8 **"),
        ("int [0x10]", "s32[16]"),
        ("struct A * [2]", "struct A*[2]"),
    ] {
        let a_struct = "[struct.A]\nsize = { is = 8, by = \"person\" }";
        let (_, f, wrong) = read(&[&of(a), &of(b), a_struct]);
        assert_eq!(wrong, Vec::<String>::new(), "{a}, {b}");
        assert_eq!(f.clashes().count(), 0, "{a}, {b}");
    }
}

#[test]
fn an_array_of_callbacks_is_an_array() {
    let (map, f, wrong) = read(&[r#"[global.0x03001000]
type = { is = "void (*[8])(u8)", by = "person" }
[struct.A]
field.0.type = { is = "void (*[2])(void)", by = "person" }
field.8.type = { is = "u8", by = "person" }"#]);
    assert_eq!(wrong, Vec::<String>::new());
    let t = f.ty(&Spot::Global(0x0300_1000)).unwrap();
    assert_eq!(map.typed.size(t.ty.as_ref().unwrap()), 32);
    let a = &map.types["struct A"];
    assert_eq!((a.fields[0].size, a.fields[1].off, a.size), (8, 8, 12));
}

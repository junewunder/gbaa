use super::*;
use crate::facts::Named;

const SHA: &str = "0000000000000000000000000000000000000000";

fn read(texts: &[&str]) -> (SourceMap, Facts, Vec<String>) {
    let mut d = Doc::default();
    for (i, t) in texts.iter().enumerate() {
        let head = format!("[facts]\nformat = 1\nrom_sha1 = \"{SHA}\"\n");
        let t = if t.contains("[facts]") {
            t.to_string()
        } else {
            head + t
        };
        d.add(&format!("{i}.toml"), &t, SHA);
    }
    let map = SourceMap::from_texts(SHA, &[&d.layouts(SHA)]).unwrap();
    let mut f = Facts::default();
    let wrong = d.tell(&map, &mut f);
    (map, f, wrong)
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
    assert_eq!(f.passes[&0x0800_1260], (1, By::Agents));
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
        let t = format!("[facts]\n{head}\n[global.8]\nname = {{ is = \"a\", by = \"person\" }}");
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
/// endless recursion.
#[test]
fn a_struct_that_holds_itself_is_an_error() {
    let (.., wrong) = read(&[r#"[struct.A]
field.0.type = { is = "struct B", by = "person" }
[struct.B]
field.0.type = { is = "struct A", by = "person" }"#]);
    assert_eq!(wrong.len(), 2, "{wrong:?}");
}

#[test]
fn a_name_rust_cannot_take_is_an_error_and_unknown_is_not() {
    let (_, f, wrong) = read(&[r#"[function.8]
name = { is = "unknown", by = "agents", sure = 90, why = "w" }
[function.16]
name = { is = "2nd", by = "agents", sure = 90, why = "w" }
[function.24]
module = { is = "actor.c", by = "agents", sure = 90, why = "w" }"#]);
    assert_eq!(wrong.len(), 1);
    let all: Vec<(&Thing, &Named)> = f.names().collect();
    assert_eq!(all.len(), 1);
    assert_eq!(*all[0].0, Thing::Module(24));
}

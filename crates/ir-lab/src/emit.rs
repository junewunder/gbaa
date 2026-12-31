//! The printed Rust as a crate of its own: one module a function, with the
//! types, data and callees it names.

use crate::print::{Printer, rust};
use crate::shape::walk_all;
use crate::tree::{Callee, Facts, K, Place, Prog, Root, T, X};
use crate::value::Fun;
use crate::world::World;
use codegen::types::Ty;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// Every named type `t` holds.
pub fn named(w: &World, t: &Ty, out: &mut BTreeSet<String>) {
    match t {
        Ty::Ptr(t) | Ty::Array(t, _) => named(w, t, out),
        Ty::Named(n) => {
            if out.insert(n.clone())
                && let Some((_, fs)) = w.names.typed.fields_of(n)
            {
                for f in fs {
                    named(w, f.2, out);
                }
            }
        }
        _ => {}
    }
}

fn int(bits: u32) -> &'static str {
    match bits {
        1 => "bool",
        ..=8 => "u8",
        9..=16 => "u16",
        _ => "u32",
    }
}

pub fn typedef(w: &World, p: &Printer, n: &str) -> String {
    let types = &w.names.typed;
    let (size, fs) = types.fields_of(n).unwrap();
    let id = types.marker(n).unwrap();
    let mut s = String::new();
    let check = format!("const _: () = assert!(std::mem::size_of::<{id}>() == {size});\n");
    if let Some(l) = types.layout(n) {
        let _ = writeln!(s, "#[repr(C)] #[derive(Clone, Copy)] pub struct {id} {{");
        let mut at = 0;
        for (i, (f, off, t)) in l.fields.iter().enumerate() {
            if *off > at {
                let _ = writeln!(s, "    _pad{i}: [u8; {}],", off - at);
            }
            let _ = writeln!(s, "    pub {f}: {},", p.ty(t));
            at = off + types.size(t);
        }
        if size > at {
            let _ = writeln!(s, "    _pad: [u8; {}],", size - at);
        }
        s.push_str("}\n");
        let _ = writeln!(s, "impl {id} {{");
        for b in &l.bits {
            let t = int(b.n);
            let get = if b.n == 1 {
                format!("self.{} >> {} & 1 != 0", b.storage, b.lo)
            } else {
                format!(
                    "(self.{} as u32 >> {} & {:#x}) as {t}",
                    b.storage,
                    b.lo,
                    crate::simp::mask(b.n as u8)
                )
            };
            let _ = writeln!(
                s,
                "    pub fn {}(&self) -> {t} {{ {get} }}",
                crate::print::safe(b.ident)
            );
            let st = l
                .fields
                .iter()
                .find(|f| f.0 == b.storage)
                .map(|f| p.ty(&f.2))
                .unwrap();
            let m = crate::simp::mask(b.n as u8) << b.lo;
            let _ = writeln!(
                s,
                "    pub fn set_{}(&mut self, v: impl Word) {{ self.{} = (self.{} as u32 & !{m:#x} | v.u() << {} & {m:#x}) as {st}; }}",
                b.ident, b.storage, b.storage, b.lo
            );
        }
        s.push_str("}\n");
        return s + &check;
    }
    // Fields that share bytes, all from the start.
    let _ = writeln!(s, "#[repr(C)] #[derive(Clone, Copy)] pub union {id} {{");
    for (f, off, t, bits) in &fs {
        if *off == 0 && !bits && types.size(t) > 0 {
            let _ = writeln!(s, "    pub {f}: {},", p.ty(t));
        }
    }
    let _ = writeln!(s, "    _all: [u8; {size}],\n}}");
    s + &check
}

/// What a function names besides its variables.
#[derive(Default)]
struct Names {
    data: BTreeSet<u32>,
    calls: BTreeSet<(u32, usize)>,
    funcs: BTreeSet<u32>,
    types: BTreeSet<String>,
}

pub fn module(w: &World, facts: &Facts, f: &Fun, p: &Prog) -> (String, BTreeSet<String>) {
    let mut n = Names::default();
    let place = |p: &Place, n: &mut Names| {
        if let Root::Global(a) = p.root {
            n.data.insert(a);
        }
        named(w, &p.ty, &mut n.types);
    };
    fn ty(w: &World, t: &T, n: &mut Names) {
        if let T::Ptr(t) = t {
            named(w, t, &mut n.types);
        }
    }
    let each = |x: &X, n: &mut Names| {
        ty(w, &x.t, n);
        match &x.k {
            K::Read(p) | K::Addr(p) => place(p, n),
            K::Func(k) => {
                n.funcs.insert(*k);
            }
            K::Call(Callee::Fn(k), a) => {
                n.calls.insert((*k, a.len()));
            }
            _ => {}
        }
    };
    walk_all(&p.body, &mut |x| each(x, &mut n));
    fn stores(s: &[crate::tree::S], f: &mut dyn FnMut(&Place)) {
        use crate::tree::S;
        for s in s {
            match s {
                S::Store(p, _) => f(p),
                S::If(_, a, b) => {
                    stores(a, f);
                    stores(b, f);
                }
                S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
                    stores(a, f)
                }
                S::Match(_, c, d) => {
                    c.iter().for_each(|c| stores(&c.1, f));
                    stores(d, f);
                }
                _ => {}
            }
        }
    }
    stores(&p.body, &mut |p| {
        if let Root::Global(a) = p.root {
            n.data.insert(a);
        }
    });
    for v in &p.vars {
        ty(w, &v.t, &mut n);
    }
    for o in &p.objs {
        named(w, &o.2, &mut n.types);
    }
    let pr = Printer::new(w, facts, f, p);
    let mut s = String::from("use crate::*;\n");
    let maker = crate::tree::Maker::new(w, f, facts, vec![]);
    for &a in &n.data {
        if let Some((_, t)) = maker.datum(a) {
            named(w, &t, &mut n.types);
            let _ = writeln!(
                s,
                "const {}: Ptr<{}> = Ptr::at({a:#x});",
                w.name(a).unwrap_or(format!("D_{a:08x}")),
                pr.ty(&t)
            );
        }
    }
    let name = |k: u32| w.name(k).unwrap_or(format!("f_{k:08x}"));
    for &k in &n.funcs {
        let _ = writeln!(s, "mod {} {{ pub const AT: u32 = {k:#x}; }}", name(k));
    }
    let mut by: BTreeMap<u32, usize> = BTreeMap::new();
    for &(k, a) in &n.calls {
        // A callee C declares more than one way: the widest here.
        let e = by.entry(k).or_default();
        *e = (*e).max(a);
    }
    for (&k, &most) in &by {
        for (_, a) in n.calls.clone().into_iter().filter(|c| c.0 == k) {
            let mut ps = vec![];
            let mut ws = vec![];
            for i in 0..a {
                match maker.param_t(k, i) {
                    T::Ptr(t) => {
                        named(w, &t, &mut n.types);
                        ps.push(format!("a{i}: impl Into<Ptr<{}>>", pr.ty(&t)));
                        ws.push(format!("a{i}.into().0"));
                    }
                    t => {
                        ps.push(format!("a{i}: {}", pr.t(&t)));
                        ws.push(format!("a{i}.u()"));
                    }
                }
            }
            let t = maker.ret_t(k);
            ty(w, &t, &mut n);
            let ret = pr.t(&t);
            let tail = if a == most {
                String::new()
            } else {
                format!("_{a}")
            };
            let _ = writeln!(
                s,
                "unsafe fn {}{tail}({}) -> {ret} {{ <{ret}>::w(host({k:#x}, &[{}])) }}",
                if k == p.key { "again".into() } else { name(k) },
                ps.join(", "),
                ws.join(", ")
            );
        }
    }
    let text = rust(w, facts, f, p, Some(&by));
    s.push_str(&text.replacen("pub fn ", "pub unsafe fn ", 1));
    let args: Vec<String> = (0..p.nparams)
        .map(|i| format!("<{}>::w(*a.add({i}))", pr.t(&p.vars[i].t)))
        .collect();
    let _ = writeln!(
        s,
        "#[no_mangle] pub unsafe extern \"C\" fn t_{:08x}(a: *const u32, r: *mut u32) -> u32 {{ guard(r, || {}({}).u()) }}",
        p.key,
        p.name,
        args.join(", ")
    );
    (s, n.types)
}

/// Writes the crate; `mods`: each function's text.
pub fn write(
    w: &World,
    dir: &std::path::Path,
    mods: &BTreeMap<u32, String>,
    types: &BTreeSet<String>,
    any: (&Facts, &Fun, &Prog),
) {
    let src = dir.join("src");
    let _ = std::fs::remove_dir_all(&src);
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"printed\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[lib]\ncrate-type = [\"cdylib\"]\n[profile.release]\nopt-level = 1\noverflow-checks = false\ndebug = false\n[workspace]\n",
    )
    .unwrap();
    let pr = Printer::new(w, any.0, any.1, any.2);
    let mut t = String::from("use crate::*;\n");
    for n in types {
        t.push_str(&typedef(w, &pr, n));
    }
    std::fs::write(src.join("types.rs"), t).unwrap();
    let mut l = include_str!("prelude.rs.txt").to_string();
    l.push_str("mod types; pub use types::*;\n");
    for (k, text) in mods {
        let _ = writeln!(l, "mod f_{k:08x};");
        std::fs::write(src.join(format!("f_{k:08x}.rs")), text).unwrap();
    }
    std::fs::write(src.join("lib.rs"), l).unwrap();
}

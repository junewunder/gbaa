//! What the function check's crate holds besides the lift: its `main`, each
//! function under its two names, and the texts cut at a marker.

use super::*;

/// The prelude of a checked lift (`--fn-check`): its RAM accesses noted
/// (the prelude's `FN_CHECK`), the driver's module, the checks' list, and
/// `main` the driver's, over the program's own (`play`).
pub(super) fn fn_check_main<'a>(
    pre: &str,
    keys: impl Iterator<Item = &'a u32>,
    helpers: impl Iterator<Item = &'a String>,
    interp: u32,
) -> String {
    let on = "pub const FN_CHECK: bool = false;";
    let main = "fn main() -> std::process::ExitCode {\n    native_host::main(";
    assert!(
        pre.contains(on) && pre.contains(main),
        "the prelude's FN_CHECK and main"
    );
    let mut pre = pre.replace(on, "pub const FN_CHECK: bool = true;").replace(
        main,
        "fn play() -> std::process::ExitCode {\n    native_host::main(",
    );
    pre.push_str("\n// The per-function check (gbaa-lift --fn-check): the functions it runs.\nmod fn_check;\npub static FN_CHECKS: &[&fn_check::Spec] = &[");
    for k in keys {
        write!(pre, "&CHECK_{k:08x}, ").unwrap();
    }
    pre.push_str("];\n/// The helpers whose own body it checks (gbaa-lift --fn-check-helper).\npub static FN_CHECK_HELPERS: &[&fn_check::Helper] = &[");
    for h in helpers {
        write!(pre, "&HCHECK_{h}, ").unwrap();
    }
    write!(
        pre,
        "];\n/// The interpreter checks every this many compared runs (0: never).\npub const FN_CHECK_INTERP: u32 = {interp};\n\nfn main() -> std::process::ExitCode {{\n    fn_check::main(play)\n}}\n"
    )
    .unwrap();
    pre
}

/// `x_<key>` as a whole word, and `pub fn f_<key>(`, prefixed with `p`: a
/// second copy of a function's text beside the first.
pub(super) fn prefix_fn(text: &str, k: u32, p: &str) -> String {
    let x = format!("x_{k:08x}");
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len() + 64);
    let mut last = 0;
    for (i, _) in text.match_indices(&x) {
        if (i == 0 || !word(b[i - 1])) && b.get(i + x.len()).is_none_or(|&c| !word(c)) {
            out.push_str(&text[last..i]);
            out.push_str(p);
            last = i;
        }
    }
    out.push_str(&text[last..]);
    out.replace(
        &format!("pub fn f_{k:08x}("),
        &format!("pub fn {p}f_{k:08x}("),
    )
}

/// The line a checked cut's function takes the place of, after the names
/// pass ([`fn_check_texts`]).
pub(super) fn cut_marker(k: u32) -> String {
    format!(
        "// gbaa-lift: the cut of key {k:08x} goes here (not f_: the names pass names those).\n"
    )
}

/// A function's lift printed with the holes given: its text and holes.
type PrintFn<'a> = dyn Fn(&Holes, &mut Soft) -> (String, Vec<Hole>) + 'a;

/// A function under the per-function check (`--fn-check`, [`Holes::fn_check`]):
/// the lift as the reference (`ref_f_<key>`, no planted store but with
/// `--plant-reference`), the
/// replacement (`new_f_<key>`: the stand-in, or for a key with none, the
/// lift again with any `--plant`), its [`FnCheck`] as the driver's spec,
/// and `f_<key>` the driver's wrapper. `print` prints the function's lift
/// with the holes given.
#[allow(clippy::too_many_arguments)]
pub(super) fn fn_check_texts(
    k: u32,
    chk: &FnCheck,
    holes: &Holes,
    synthetic: &BTreeSet<u32>,
    shape: Option<Shape>,
    sum: Option<&Summary>,
    stack: &[(i32, u8)],
    print: &PrintFn,
    soft: &mut Soft,
) -> (String, Vec<Hole>) {
    // The reference has no planted store, unless --plant-reference.
    let clean = if holes.plant_reference {
        holes.clone()
    } else {
        Holes {
            plant: None,
            plant_slot: None,
            plant_lent: None,
            plant_div: None,
            plant_aligned: None,
            ..holes.clone()
        }
    };
    let (rt, mut found) = print(&clean, soft);
    let mut t = format!(
        "// f_{k:08x}: under the per-function check (gbaa-lift --fn-check).\n// The reference: the lift.\n"
    );
    t.push_str(&prefix_fn(&rt, k, "ref_"));
    let replacement = if let Some(cut) = holes.cuts.get(&k) {
        // A mod's cut (unit `native/lift-mod-run`): its function, renamed,
        // behind an adapter from the check's call to its lifted signature.
        let want = 1 + shape.map_or(1, |sh| shape::regs(sh.params).count() + stack.len());
        let adapter = cut::Replacement::of(cut, k).and_then(|r| {
            // A cut made when the lift had no shape for it (or one for a
            // function it has none for now) is older than this lift: its
            // calls are of other shapes too (native/cut-callee-shapes).
            if r.four != shape.is_none() {
                return Err(format!(
                    "the cut of {} takes {}, but this lift's {}: --cut its directory again to merge",
                    r.name,
                    if r.four { "the four-register form" } else { "a shape" },
                    if r.four { "has a shape" } else { "takes the four-register form" },
                ));
            }
            if r.params != want {
                return Err(format!(
                    "the cut of {} takes {} parameters after g, but its function's shape {}",
                    r.name,
                    r.params,
                    want
                ));
            }
            let q = if r.result { "?" } else { "" };
            let call = match shape {
                Some(sh) => {
                    let (lets, extra) = stack_loads(stack, "sp");
                    format!(
                        "let [mut r0, mut r1, mut r2, mut r3] = a; {lets}{}{}(g, sp{}{extra}){q}; Ok([r0, r1, r2, r3])",
                        lhs(sh.results),
                        r.name,
                        args(sh.params)
                    )
                }
                None => format!("Ok({}(g, sp, a){q})", r.name),
            };
            Ok(format!(
                "{}pub fn new_f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ {call} }}\n",
                cut_marker(k)
            ))
        });
        match adapter {
            Ok(a) => {
                t.push_str(
                    "// The replacement: the mod's cut (gbaa-lift --replace DIR/replace.toml).\n",
                );
                t.push_str(&a);
            }
            Err(what) => found.push(Hole {
                func: k,
                at: k,
                kind: HoleKind::HolesFile,
                what,
            }),
        }
        "the mod's cut".to_string()
    } else if synthetic.contains(&k) {
        let (nt, nf) = print(holes, soft);
        found.extend(nf);
        t.push_str("// The replacement: the lift again (with --plant's store, if one is in it).\n");
        t.push_str(&prefix_fn(&nt, k, "new_"));
        if holes.plant_reference
            && (holes.plant.is_some()
                || holes.plant_slot.is_some()
                || holes.plant_lent.is_some()
                || holes.plant_div.is_some())
        {
            "the lift with --plant's store, as the reference is (--plant-reference)".to_string()
        } else if holes.plant.is_some() || holes.plant_slot.is_some() || holes.plant_lent.is_some()
        {
            "the lift with --plant's store (a planted wrong replacement)".to_string()
        } else {
            "the lift itself".to_string()
        }
    } else {
        let (code, why) = &holes.standins[&k];
        writeln!(t, "// The replacement: the stand-in: {why}").unwrap();
        // One in its prototype's shape (`proto = true`,
        // native/lift-proto-overrides) is entered in that shape, behind
        // an adapter from the check's four registers.
        let shaped = holes
            .standin_protos
            .contains(&k)
            .then(|| holes.protos.get(&k))
            .flatten()
            .map(|&(params, results)| Shape { params, results });
        let name = match shaped {
            Some(_) => format!("pub fn new_s_f_{k:08x}("),
            None => format!("pub fn new_f_{k:08x}("),
        };
        t.push_str(&code.replace(&format!("pub fn f_{k:08x}("), &name));
        if !t.ends_with('\n') {
            t.push('\n');
        }
        match shaped {
            Some(sh) => {
                t.push_str(&shaped_adapter("new_f_", k, sh, "new_s_f_"));
                "the holes file's stand-in, in its prototype's shape".to_string()
            }
            None => "the holes file's stand-in".to_string(),
        }
    };
    let cut = holes.cuts.contains_key(&k);
    let regs = |m: u8| -> String {
        let v: Vec<String> = (0..4)
            .filter(|r| m & 1 << r != 0)
            .map(|r| format!("r{r}"))
            .collect();
        if v.is_empty() {
            "none".into()
        } else {
            v.join(",")
        }
    };
    // What callers read: the shape's results, as if not replaced; a
    // function with no shape (a summary hole) all four registers.
    let (params, results, sig) = match (shape, sum) {
        (Some(sh), _) => (
            sh.params,
            sh.results,
            format!(
                "parameters {}; compared on return: {} (its shape: what its callers read)",
                regs(sh.params),
                regs(sh.results)
            ),
        ),
        (None, Some(s)) => (
            s.params & 0xF,
            0xF,
            format!(
                "parameters {} (its summary, which has a hole); compared on return: r0-r3",
                regs(s.params & 0xF)
            ),
        ),
        (None, None) => (
            0xF,
            0xF,
            "no summary: r0-r3 in, r0-r3 compared on return".to_string(),
        ),
    };
    // The typed globals the lift reads by field (not through `ld*`, so
    // not in the run's notes): inputs the variants change too.
    let mut fields: Vec<&str> = Vec::new();
    for (i, _) in rt.match_indices("g.ram.") {
        let rest = &rt[i + 6..];
        let n = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if n > 0 && !fields.contains(&&rest[..n]) {
            fields.push(&rest[..n]);
        }
    }
    // A four-register function's r0-r3 that hold only its entry lr on
    // every return ([`Summary::lr_left`]: agbcc's `pop {r0}; bx r0`): the
    // lift gives them back as passed, the interpreter its return address.
    let lr_left = match (shape, sum) {
        (None, Some(s)) if s.returns => s.lr_left & 0xF,
        _ => 0,
    };
    let globals: Vec<String> = fields
        .iter()
        .map(|f| {
            format!(
                "|r: &Ram| (std::ptr::addr_of!(r.{f}) as usize - std::ptr::from_ref(r) as usize, size_of_val(&r.{f}))"
            )
        })
        .collect();
    writeln!(
        t,
        "pub static CHECK_{k:08x}: fn_check::Spec = fn_check::Spec {{ key: {k:#010x}, name: \"f_{k:08x}\", params: {params:#x}, results: {results:#x}, lr_left: {lr_left:#x}, sig: {sig:?}, replacement: {replacement:?}, cut: {cut}, globals: &[{}], seed: {}, runs: {}, digest: {} }};",
        globals.join(", "),
        chk.seed,
        chk.runs,
        chk.digest.map_or("None".into(), |d| format!("Some({d:#018x})"))
    )
    .unwrap();
    writeln!(
        t,
        "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ fn_check::call(g, sp, a, &CHECK_{k:08x}, ref_f_{k:08x}, new_f_{k:08x}) }}"
    )
    .unwrap();
    // The wrapper already has the adapter's shape; a stand-in elsewhere
    // that calls `a_KEY` by name (Metroid's IWRAM copy of a ROM function)
    // reaches the check through it.
    writeln!(
        t,
        "pub fn a_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ f_{k:08x}(g, sp, a) }}\n"
    )
    .unwrap();
    (t, found)
}

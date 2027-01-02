//! What the names files' DWARF says of a function, as the native lift and
//! the summaries read it: whether a value can be a variable of a C type
//! ([`fits`]), where a `[locals]` stack slot counts from ([`prologue_sp`]),
//! and a prototype's parameters ([`proto_params`]).

use analysis::ir::{BinOp, Op, ValueId};
use armv4t::sem::Reg;

/// Whether inst `i`'s value can be a variable of C type `ty`, where
/// agbcc's one register for the whole scope can't say (a register reused
/// in it): a pointer isn't a narrow load or a shift, an integer isn't an
/// address as it is, and a narrow one isn't the `x << 16` half of its zero
/// or sign extension. `address`: an access uses it as its address.
pub(crate) fn fits(
    ty: Option<&str>,
    insts: &[analysis::ir::Inst],
    i: usize,
    address: bool,
) -> bool {
    let Some(ty) = ty else {
        return true;
    };
    let pointer = ty.contains('*') || ty.contains('[');
    let shift = |k: u32| match insts[i].op {
        Op::Shift { kind, amount, .. } => {
            kind == armv4t::sem::ShiftType::Lsl
                && matches!(insts[amount.index()].op, Op::Const(c) if c == k)
        }
        _ => false,
    };
    if pointer {
        let narrow =
            matches!(insts[i].op, Op::Load { width, .. } if width != armv4t::sem::Width::Word);
        return !narrow && !matches!(insts[i].op, Op::Shift { .. });
    }
    if address {
        return false;
    }
    let bits = if ty.contains("char") || ["u8", "s8", "bool8"].contains(&ty) {
        8
    } else if ty.contains("short") || ["u16", "s16"].contains(&ty) {
        16
    } else {
        32
    };
    bits == 32 || !shift(32 - bits)
}

/// Where a function's `[locals]` stack slots count from: sp after its
/// prologue, the lowest sp its entry block `insts` sets, as bytes from
/// the entry sp (0 where it sets none). `Home::Slot(s)` is then `s` plus
/// this from the entry sp (native/lift-stack-typed-locals).
pub fn prologue_sp(insts: &[analysis::ir::Inst]) -> Option<i32> {
    let sp = sp_offsets(insts);
    let mut low: Option<i64> = None;
    for x in insts {
        if let Op::SetReg(r, v) = x.op
            && r == Reg::SP
        {
            let o = sp[v.index()]?;
            low = Some(low.map_or(o, |l| l.min(o)));
        }
    }
    i32::try_from(low.unwrap_or(0)).ok()
}

/// Each value's offset from `sp` at the block's start, where it is one:
/// `sp` read, plus or minus constants.
fn sp_offsets(insts: &[analysis::ir::Inst]) -> Vec<Option<i64>> {
    let mut off: Vec<Option<i64>> = vec![None; insts.len()];
    let k = |v: ValueId| match insts[v.index()].op {
        Op::Const(c) | Op::Pool(c) => Some(c),
        _ => None,
    };
    for (i, inst) in insts.iter().enumerate() {
        let of = |v: ValueId| off[v.index()];
        let k = |v: ValueId| k(v).map(|c| i64::from(c as i32));
        let o = match inst.op {
            Op::GetReg(r) if r == Reg::SP => Some(0),
            Op::Bin(BinOp::Add, a, b) => of(a)
                .zip(k(b))
                .or_else(|| of(b).zip(k(a)))
                .map(|(o, c)| o + c),
            Op::Bin(BinOp::Sub, a, b) => of(a).zip(k(b)).map(|(o, c)| o - c),
            Op::Adc { a, b, c } => match insts[c.index()].op {
                Op::Bit(x) => of(a).zip(k(b)).map(|(o, c)| o + c + i64::from(x)),
                _ => None,
            },
            _ => None,
        };
        off[i] = o;
    }
    off
}

/// A parameter's name, if it has one, and its C type.
pub(crate) type Param = (Option<String>, String);

/// A prototype's return type and its parameters, each with its C type:
/// `u16 GetBagItemQuantity(u16 *quantity)` gives `u16`, `quantity` and
/// `u16 *`; a parameter with no name, `None` and its whole text; `(void)`,
/// none. `...` is a parameter of that type.
pub(crate) fn proto_params(proto: &str, name: &str) -> Option<(String, Vec<Param>)> {
    let at = proto.find(&format!("{name}("))?;
    let ret = proto[..at].trim().to_string();
    let open = at + name.len();
    let mut depth = 0;
    let mut close = None;
    for (i, c) in proto[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let inner = &proto[open + 1..close?];
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, c) in inner.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    let params = parts
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty() && *p != "void")
        .map(|p| match param_name(p) {
            Some(n) => {
                let ty = match p.find("(*") {
                    Some(_) => p.replacen(&n, "", 1),
                    None => match p.rfind(n.as_str()) {
                        Some(i) => format!("{}{}", &p[..i], &p[i + n.len()..]),
                        None => p.to_string(),
                    },
                };
                (Some(n), ty.split_whitespace().collect::<Vec<_>>().join(" "))
            }
            None => (None, p.to_string()),
        })
        .collect();
    Some((if ret.is_empty() { "int".into() } else { ret }, params))
}

/// A C parameter's name: the identifier after `(*` in a function
/// pointer, else the last identifier before any `[`.
fn param_name(p: &str) -> Option<String> {
    let p = match p.find("(*") {
        Some(i) => &p[i + 2..],
        None => p.split('[').next()?,
    };
    let words: Vec<&str> = p
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .collect();
    let w = if p.contains(')') {
        words.first()?
    } else {
        words.last()?
    };
    const TYPES: &[&str] = &[
        "const", "volatile", "unsigned", "signed", "int", "char", "short", "long", "void",
        "struct", "union", "enum", "u8", "u16", "u32", "s8", "s16", "s32", "bool8", "bool32",
    ];
    // A bare type (`u8`, `struct Pokemon *`) names nothing.
    let tagged = matches!(words[..], [t, _] if ["struct", "union", "enum"].contains(&t));
    let bare = p.trim_end().ends_with('*') || tagged || words.len() < 2;
    (!bare && !TYPES.contains(w)).then(|| w.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protos() {
        let p = |s: &str, n: &str| {
            let (ret, params) = proto_params(s, n).unwrap();
            let names: Vec<_> = params.into_iter().map(|(n, _)| n).collect();
            (ret, names)
        };
        let s = |x: &str| Some(x.to_string());
        assert_eq!(p("u16 Random(void)", "Random"), ("u16".into(), vec![]));
        assert_eq!(
            p(
                "u16 GetBagItemQuantity(u16 *quantity)",
                "GetBagItemQuantity"
            ),
            ("u16".into(), vec![s("quantity")])
        );
        assert_eq!(
            p(
                "void SetMainCallback2(void (*callback)(void), u8 x[4], struct Pokemon *)",
                "SetMainCallback2"
            ),
            ("void".into(), vec![s("callback"), s("x"), None])
        );
        assert_eq!(
            p("struct Sprite *GetSprite(u8 id)", "GetSprite").0,
            "struct Sprite *"
        );
    }

    #[test]
    fn param_types() {
        let p = |s: &str, n: &str| proto_params(s, n).unwrap().1;
        let s = |x: &str| Some(x.to_string());
        assert_eq!(
            p(
                "u16 GetBagItemQuantity(u16 *quantity)",
                "GetBagItemQuantity"
            ),
            vec![(s("quantity"), "u16 *".into())]
        );
        assert_eq!(
            p(
                "void F(void (*callback)(u8), const u8 x[4], struct Pokemon *)",
                "F"
            ),
            vec![
                (s("callback"), "void (*)(u8)".into()),
                (s("x"), "const u8 [4]".into()),
                (None, "struct Pokemon *".into()),
            ]
        );
    }
}

//! Stack slots: those that are Rust locals or a caller's, lent ones, stack
//! parameters, and their reads and writes as text.

use super::*;

impl FnPrinter<'_, '_> {
    /// This function's stack parameters ([`frame::stack_params`]):
    /// (offset from its entry sp, bytes).
    pub(super) fn my_stack_params(&self) -> &[(i32, u8)] {
        self.stack_params
            .get(&self.f.entry)
            .map_or(&[], |v| v.as_slice())
    }

    /// The load at inst `i` of the current block of a stack parameter
    /// ([`frame::stack_params`]; readable/lift-stack-args), as its value:
    /// `saN`, or the bytes of it the load reads.
    pub(super) fn stack_param_load(&self, i: usize) -> Option<String> {
        let ps = self.my_stack_params();
        let (lo, d, n) = self.frame?.stack_param_at(ps, self.cur, i)?;
        let len = ps.iter().find(|p| p.0 == lo)?.1;
        Some(part_of(&stack_param_name(lo), d, n, len))
    }

    /// What the call at the exit printing passes callee `k` for its stack
    /// parameters ([`frame::stack_params`]): `, value` each, the bytes at
    /// the call's sp plus its offset: a stack local's, or else the
    /// frame's (from `r13`, sp at the call), loaded before the call
    /// (which borrows `g`) by the `let stkN` of the first string.
    pub(super) fn stack_args(&self, k: u32) -> (String, String) {
        let Some(ps) = self.stack_params.get(&k) else {
            return (String::new(), String::new());
        };
        let mut lets = String::new();
        let at = self.exit_i.map(|i| (self.cur, i));
        let sp = self
            .frame
            .zip(at)
            .and_then(|(f, at)| f.calls.get(&at))
            .and_then(|c| c.0);
        let args = ps
            .iter()
            .map(|&(lo, len)| {
                let local = sp.and_then(|sp| {
                    let o = sp + lo;
                    let l = self
                        .locals
                        .iter()
                        .find(|l| l.holds(o) && o + i32::from(len) <= l.lo + l.len as i32)?;
                    let d = (o - l.lo) as u32;
                    Some(match l.word {
                        true => part_of(&l.name(), d as u8, len, 4),
                        false => self.local_read(l, d, len),
                    })
                });
                let v = local.unwrap_or_else(|| {
                    let ld = match self.frameless {
                        // Nothing of the frame is in memory: its bytes at
                        // the call's sp, as the guest's (sp from the
                        // entry's).
                        true => stack_load("r13", sp.unwrap_or(0) + lo, len),
                        false => stack_load("r13", lo, len),
                    };
                    write!(lets, "let stk{lo}: u32 = {ld}; ").unwrap();
                    format!("stk{lo}")
                });
                format!(", {v}")
            })
            .collect::<String>();
        (lets, args)
    }

    /// In a frameless function, the offset from its entry sp of the
    /// access at inst `i` of the current block, if it is into the
    /// caller's frame ([`Frame::callers_only`]): printed from `r13`, the
    /// entry sp, as no sp arithmetic is.
    pub(super) fn callers_off(&self, i: usize) -> Option<i32> {
        self.frame
            .filter(|_| self.frameless)
            .and_then(|f| f.callers_only(self.cur, i))
    }

    /// The access at inst `i` of the current block through a borrowed
    /// parameter ([`frame::lend::Lends::through`]; native/lift-lent-print):
    /// (parameter, offset, width).
    pub(super) fn lent_at(&self, i: usize) -> Option<(u8, i32, u8)> {
        self.lends
            .through
            .get(&self.f.entry)?
            .get(&(self.cur, i))
            .copied()
    }

    /// The index of the access at inst `i` of the current block through
    /// a borrowed parameter, if it is at one ([`frame::lend::Lends::index`]).
    pub(super) fn lent_index(&self, i: usize) -> Option<ValueId> {
        self.lends
            .index
            .get(&self.f.entry)?
            .get(&(self.cur, i))
            .map(|&x| ValueId(x))
    }

    /// `pN`, or where the access at inst `i` is at an index
    /// ([`FnPrinter::lent_index`]), `pN.idx(i)`: the `Lent` checks it.
    pub(super) fn lent_base(&self, r: u8, i: usize) -> String {
        match self.lent_index(i) {
            Some(x) => format!("p{r}.idx({})", self.whole(x)),
            None => format!("p{r}"),
        }
    }

    /// Whether the access at inst `i` of the current block is a host
    /// local's: a stack local's ([`Frame::local_at`]), through a
    /// borrowed parameter ([`FnPrinter::lent_at`]), or a stack
    /// parameter's ([`FnPrinter::stack_param_load`]).
    pub(super) fn in_local(&self, i: usize) -> bool {
        self.frame
            .is_some_and(|f| f.local_at(&self.locals, self.cur, i).is_some())
            || self.lent_at(i).is_some()
            || self.stack_param_load(i).is_some()
    }

    /// The stack local the access at inst `i` of the current block lands
    /// in, if any ([`Frame::local_at`]), counted.
    pub(super) fn local(&mut self, i: usize) -> Option<(Local, u32, u8)> {
        let r = self.frame?.local_at(&self.locals, self.cur, i);
        self.soft.locals += r.is_some() as u64;
        r
    }

    /// The stack locals' declarations, after the entry's registers: each
    /// zero, or its frame bytes with `--shadow-locals`; and the entry sp,
    /// `sp0`, where a flush or the shadow needs the frame's address.
    pub(super) fn declare_locals(&mut self) -> String {
        let mut s = String::new();
        if self.locals.is_empty() {
            return s;
        }
        self.soft.local_slots += self.locals.len();
        self.soft.local_fns += 1;
        let shadow = self.holes.shadow_locals;
        if shadow || self.frame.is_some_and(|f| !f.flush.is_empty()) {
            s.push_str("    let sp0: u32 = r13;\n");
        }
        for l in &self.locals {
            let name = l.name();
            if let Some(x) = self.typed_local(l) {
                // A lent object of its variable's type
                // (native/lift-stack-typed-locals).
                let init = if shadow {
                    let bs: Vec<String> = (0..l.len)
                        .map(|j| format!("ld8(g, {}) as u8", local_addr(l, j)))
                        .collect();
                    format!("Local::of([{}])", bs.join(", "))
                } else {
                    "Local::new()".to_string()
                };
                let ty = self.rust_ty(&x.ty);
                writeln!(s, "    // {}: {}", x.var, x.c).unwrap();
                writeln!(s, "    let {name}: Local<{ty}, {}> = {init};", l.len).unwrap();
                continue;
            }
            let (ty, init) = if l.word {
                let init = if shadow {
                    format!("ld32(g, {})", local_addr(l, 0))
                } else {
                    "0".into()
                };
                ("u32".to_string(), init)
            } else {
                let init = if shadow {
                    let bs: Vec<String> = (0..l.len)
                        .map(|j| format!("ld8(g, {}) as u8", local_addr(l, j)))
                        .collect();
                    format!("[{}]", bs.join(", "))
                } else {
                    format!("[0; {}]", l.len)
                };
                (format!("[u8; {}]", l.len), init)
            };
            writeln!(s, "    let mut {name}: {ty} = {init};").unwrap();
        }
        s
    }

    /// Before a call the frame is done with after, whose callee may reach
    /// up into it ([`Frame::flush`]): every stack local to its bytes.
    pub(super) fn flush(&self, i: usize) -> String {
        let ind = "                ";
        if !self.frame.is_some_and(|f| f.flush.contains(&(self.cur, i))) {
            return String::new();
        }
        let mut s = String::new();
        for l in &self.locals {
            let name = l.name();
            if l.word {
                writeln!(s, "{ind}st32(g, {}, {name});", local_addr(l, 0)).unwrap();
            } else if self.typed_local(l).is_some() {
                writeln!(
                    s,
                    "{ind}for (j, x) in {name}.bytes().iter().enumerate() {{ st8(g, {}.wrapping_add(j as u32), *x as u32); }}",
                    local_addr(l, 0)
                )
                .unwrap();
            } else {
                writeln!(
                    s,
                    "{ind}for (j, x) in {name}.iter().enumerate() {{ st8(g, {}.wrapping_add(j as u32), *x as u32); }}",
                    local_addr(l, 0)
                )
                .unwrap();
            }
        }
        s
    }

    /// The registers r0-r3 (bit `n` for rN) the call at exit `i` of
    /// block `b` passes a `Lent` in ([`FnPrinter::lent_args`]): not the
    /// register's value.
    pub(super) fn lent_regs(&self, b: u32, i: usize) -> u8 {
        let k = self.f.entry;
        let at = (b, i);
        let own = self.lends.passes.get(&k).and_then(|m| m.get(&at));
        let lent = self.lends.lent_passes.get(&k).and_then(|m| m.get(&at));
        own.into_iter()
            .flatten()
            .map(|p| p.0)
            .chain(lent.into_iter().flatten().map(|p| p.0))
            .fold(0, |m, r| m | 1 << r)
    }

    /// Stack local `l`'s type, if it is a lent object of one
    /// ([`lent_types`]; native/lift-stack-typed-locals).
    pub(super) fn typed_local(&self, l: &Local) -> Option<&lent_types::Typed> {
        l.lent
            .then(|| self.lent_types.object(self.f.entry, l.lo))
            .flatten()
    }

    /// The names files' Rust type for `ty` (`t::Ctx`).
    fn rust_ty(&self, ty: &crate::types::Ty) -> String {
        match self.holes.fields.as_deref() {
            Some(m) => fields::rust(&m.types, ty),
            None => "u8".into(),
        }
    }

    /// The field accessor, `|s| s.pos().x()`, of the scalar the `n`
    /// bytes at `d` of `ty` are.
    fn field_fn(&self, ty: &crate::types::Ty, d: u32, n: u8) -> Option<String> {
        let m = self.holes.fields.as_deref()?;
        let steps = m.types.scalar_at(ty, d, u32::from(n))?;
        Some(format!("|s| s{}", lent_types::path(&steps)))
    }

    /// The field accessor of an access through borrowed parameter `r` of
    /// a type, `k` bytes on from its start, `n` wide.
    pub(super) fn lent_field(&self, r: u8, k: i32, n: u8) -> Option<String> {
        let ty = self.lent_types.params.get(&(self.f.entry, r))?;
        let k = u32::try_from(k).ok()?;
        let f = self.field_fn(ty, k, n);
        assert!(
            f.is_some(),
            "{:#010x}: an access through typed p{r} at {k} fits no field",
            self.f.entry
        );
        f
    }

    /// Borrowed parameter `r`'s Rust type: `Lent<'_, t::Ctx>` where it has
    /// a C type (native/lift-stack-typed-locals), else `Lent<'_>`.
    pub(super) fn lent_param_ty(&self, r: u8) -> String {
        match self.lent_types.params.get(&(self.f.entry, r)) {
            Some(ty) => format!("Lent<'_, {}>", self.rust_ty(ty)),
            None => "Lent<'_>".into(),
        }
    }

    /// The accessors of the run of whole fields the `n` bytes at `d` of
    /// `ty` cover ([`crate::types::Types::scalars_at`]): each one's
    /// offset from `d`, width and `|s| s.bounds().y()`.
    fn fields_fn(&self, ty: &crate::types::Ty, d: u32, n: u8) -> Option<Vec<(u32, u32, String)>> {
        let m = self.holes.fields.as_deref()?;
        let run = m.types.scalars_at(ty, d, u32::from(n))?;
        Some(
            run.into_iter()
                .map(|(o, w, steps)| (o, w, format!("|s| s{}", lent_types::path(&steps))))
                .collect(),
        )
    }

    /// A load of `n` bytes at byte `d` of stack local `l`: a typed one's
    /// field, or the fields it covers joined (a merged load), [`local_read`]
    /// else.
    pub(super) fn local_read(&self, l: &Local, d: u32, n: u8) -> String {
        let Some(x) = self.typed_local(l) else {
            return local_read(l, d, n);
        };
        if let Some(f) = self.field_fn(&x.ty, d, n) {
            return format!("{}.get({f})", l.name());
        }
        let run = self
            .fields_fn(&x.ty, d, n)
            .expect("a typed local's access fits a field or a run of them");
        let parts: Vec<String> = run
            .iter()
            .map(|(o, _, f)| match o {
                0 => format!("{}.get({f})", l.name()),
                _ => format!("{}.get({f}) << {}", l.name(), o * 8),
            })
            .collect();
        format!("({})", parts.join(" | "))
    }

    /// A store of `val`'s low `n` bytes at byte `d` of stack local `l`: a
    /// typed one's field, or each field of the run it covers its part (a
    /// merged store: a constant split, else the value shifted down), else
    /// [`local_write`].
    pub(super) fn local_write(&self, l: &Local, d: u32, n: u8, val: &str) -> String {
        let Some(x) = self.typed_local(l) else {
            return local_write(l, d, n, val);
        };
        if let Some(f) = self.field_fn(&x.ty, d, n) {
            return format!("{}.set({f}, {val});", l.name());
        }
        let run = self
            .fields_fn(&x.ty, d, n)
            .expect("a typed local's access fits a field or a run of them");
        let name = l.name();
        match const_text(val) {
            Some(c) => run
                .iter()
                .map(|(o, w, f)| {
                    let part = (u64::from(c) >> (o * 8)) & ((1u64 << (w * 8)) - 1);
                    format!("{name}.set({f}, {part:#x}u32);")
                })
                .collect::<Vec<_>>()
                .join(" "),
            None => {
                let sets: Vec<String> = run
                    .iter()
                    .map(|(o, _, f)| match o {
                        0 => format!("{name}.set({f}, v);"),
                        _ => format!("{name}.set({f}, v >> {});", o * 8),
                    })
                    .collect();
                format!("{{ let v: u32 = {val}; {} }}", sets.join(" "))
            }
        }
    }

    /// Lent object `l` of this frame as a `Lent` at byte `d` of it.
    pub(super) fn lent_of(&self, l: &Local, d: i32) -> String {
        if self.typed_local(l).is_some() {
            return if self.holes.shadow_locals {
                format!("{}.shadow({}, {})", l.name(), off_text(d), local_addr(l, 0))
            } else {
                format!("{}.lend({})", l.name(), off_text(d))
            };
        }
        if self.holes.shadow_locals {
            format!(
                "Lent::shadow(&mut {}, {}, {})",
                l.name(),
                off_text(d),
                local_addr(l, 0)
            )
        } else {
            format!("Lent::of(&mut {}, {})", l.name(), off_text(d))
        }
    }
}

/// Byte `d` of stack local `l`'s frame bytes: `sp0` less how far below
/// it the byte is.
fn local_addr(l: &Local, d: u32) -> String {
    format!("sp0.wrapping_sub({:#x})", (-l.lo) as u32 - d)
}

/// The address of the caller's frame `o` bytes above the entry sp, in a
/// frameless function (`r13` is its entry sp: [`FnPrinter::callers_off`]).
pub(super) fn callers_addr(o: i32) -> String {
    if o == 0 {
        "r13".into()
    } else {
        format!("r13.wrapping_add({o:#x})")
    }
}

/// A stack parameter's name: `sa<its offset from the callee's entry sp>`
/// (readable/lift-stack-args).
pub(super) fn stack_param_name(lo: i32) -> String {
    format!("sa{lo}")
}

/// Bytes `d..d + n` of `len` held zero-extended in the `u32` `name`, as a
/// `u32`.
pub(super) fn part_of(name: &str, d: u8, n: u8, len: u8) -> String {
    let x = match d {
        0 => name.to_string(),
        d => format!("({name} >> {})", 8 * u32::from(d)),
    };
    if d + n >= len {
        x
    } else {
        format!("{x} & {:#x}", (1u64 << (8 * u32::from(n))) - 1)
    }
}

/// Bind stack arguments before the call borrows `g`, and pass them in slot order.
pub(super) fn stack_loads(stack: &[(i32, u8)], sp: &str) -> (String, String) {
    stack
        .iter()
        .map(|&(lo, len)| {
            (
                format!("let stk{lo}: u32 = {}; ", stack_load(sp, lo, len)),
                format!(", stk{lo}"),
            )
        })
        .unzip()
}

/// A load of `len` bytes at `sp` plus `lo` (a stack argument, from the
/// frame's bytes).
fn stack_load(sp: &str, lo: i32, len: u8) -> String {
    let a = match lo {
        0 => sp.to_string(),
        o => format!("{sp}.wrapping_add({})", off_text(o)),
    };
    format!("ld{}(g, {a})", 8 * u32::from(len))
}

/// A signed offset as the printer writes it: `0x4`, `-0x4`.
pub(super) fn off_text(k: i32) -> String {
    if k < 0 {
        format!("-{:#x}", -(k as i64))
    } else {
        format!("{k:#x}")
    }
}

/// A load of `n` bytes at byte `d` of stack local `l`, as a `u32`.
pub(super) fn local_read(l: &Local, d: u32, n: u8) -> String {
    let name = l.name();
    if l.word {
        return name;
    }
    let b = |j: u32| format!("{name}[{}]", d + j);
    match n {
        1 => format!("u32::from({})", b(0)),
        2 => format!("u32::from(u16::from_le_bytes([{}, {}]))", b(0), b(1)),
        _ => format!(
            "u32::from_le_bytes([{}, {}, {}, {}])",
            b(0),
            b(1),
            b(2),
            b(3)
        ),
    }
}

/// A store of `val`'s low `n` bytes at byte `d` of stack local `l`. A
/// constant (`0x8u32`) that fits prints at the store's width, uncast.
pub(super) fn local_write(l: &Local, d: u32, n: u8, val: &str) -> String {
    let name = l.name();
    let fits = |bits: u32| {
        val.strip_prefix("0x")
            .and_then(|v| v.strip_suffix("u32"))
            .and_then(|v| u32::from_str_radix(v, 16).ok())
            .filter(|c| c >> bits == 0)
    };
    match (l.word, n) {
        (true, _) => format!("{name} = {val};"),
        (_, 1) => match fits(8) {
            Some(c) => format!("{name}[{d}] = {c:#x}u8;"),
            None => format!("{name}[{d}] = ({val}) as u8;"),
        },
        (_, 2) => match fits(16) {
            Some(c) => format!(
                "{name}[{d}..{}].copy_from_slice(&{c:#x}u16.to_le_bytes());",
                d + 2
            ),
            None => format!(
                "{name}[{d}..{}].copy_from_slice(&(({val}) as u16).to_le_bytes());",
                d + 2
            ),
        },
        _ => format!(
            "{name}[{d}..{}].copy_from_slice(&({val}).to_le_bytes());",
            d + 4
        ),
    }
}

//! Calls: jumps into another function, direct calls and those by value
//! (`call_fn`), tail calls, returns, and libgcc's division as `/` and `%`.

use super::*;

impl FnPrinter<'_, '_> {
    /// A jump to block or function `k`: a label, or a fall into another
    /// function, which runs on with this one's registers and flags (its
    /// extended entry; a stand-in has only the plain one).
    pub(super) fn goto(&mut self, k: u32, at: u32) -> String {
        if let (Some(&l), Some(edges)) = (self.labels.get(&k), &self.edges) {
            let e = edges
                .iter()
                .find(|e| e.to == l)
                .cloned()
                .unwrap_or_else(|| {
                    panic!("{at:#010x}: a jump to {k:#010x} the plan has no edge for")
                });
            self.edge(&e)
        } else if let Some(l) = self.labels.get(&k) {
            format!("b = {l}; continue;")
        } else if self.all.contains(&k) {
            self.fall_into(k)
        } else {
            self.hole(
                at,
                HoleKind::NoCode,
                format!("a jump to {k:#010x}, where there's no code"),
            );
            String::new()
        }
    }

    /// A fall or jump into function `k`'s entry, as the last thing this
    /// one does.
    pub(super) fn fall_into(&mut self, k: u32) -> String {
        let callee = self.shape(k);
        let (lhs, call) = if self.holes.fall_as_tail_call || self.holes.standins.contains_key(&k) {
            self.call(k)
        } else {
            self.soft.falls += 1;
            (
                callee.map_or("[r0, r1, r2, r3] = ".into(), |c| lhs(c.results)),
                format!(
                    "x_{k:08x}(g, Regs {{ r: [r0, r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r11, r12, r13, r14], f: [nf, zf, cf, vf] }})"
                ),
            )
        };
        self.tail(Some(k), callee.map(|c| c.results), &lhs, &call)
    }

    /// What `k` takes of r4-r11 from its callers (bit `n - 4` for rN,
    /// [`Summary::passed`]), another context's function's too (the
    /// summaries ran with it, [`Passing::foreign`]; unit
    /// `native/lift-takes-across-copies`): 0 for a stand-in.
    pub(super) fn passed(&self, k: u32) -> u8 {
        if self.holes.standins.contains_key(&k) {
            return 0;
        }
        match self.sums.get(k) {
            Some(s) => s.passed(),
            None => self.passed_by.get(&k).copied().unwrap_or(0),
        }
    }

    /// Whether a direct call passes `k` r12 ([`Summary::ip`]): false for
    /// a stand-in, or with `--takes-zeroed`.
    fn ip(&self, k: u32) -> bool {
        !self.holes.standins.contains_key(&k)
            && !self.holes.takes_zeroed
            && self.sums.get(k).is_some_and(|s| s.ip.is_some())
    }

    /// The registers of r4-r11 (bit `n - 4` for rN) `k` returns in r0-r3
    /// as they came where a caller may read them ([`echoed`]): a call
    /// passes them, so it returns the caller's, as the machine does. 0
    /// for a stand-in.
    pub(super) fn echoes(&self, k: u32) -> u8 {
        if self.holes.standins.contains_key(&k) {
            return 0;
        }
        self.sums
            .get(k)
            .map_or(0, |s| echoed(s, self.shape(k).as_ref()))
    }

    /// What `k` gives back of r4-r11 to a direct call or a jump (bit
    /// `n - 4` for rN, [`Summary::gives`]), whatever its context: 0 for a
    /// stand-in.
    pub(super) fn gives(&self, k: u32) -> u8 {
        if self.holes.standins.contains_key(&k) {
            return 0;
        }
        match self.sums.get(k) {
            Some(s) => s.gives,
            None => self.gives_by.get(&k).map_or(0, |&(_, g)| g),
        }
    }

    /// After a direct call of `k`: this function's locals take what `k`
    /// gives back (`Game::gave`, set by `k`'s returns: [`FnPrinter::ret`]).
    /// Nothing with `--gives-kept` ([`Holes::gives_kept`]).
    /// And the flags `k` gives back ([`flag_gives`]), from
    /// `Game::gave_f`.
    fn take_given(&self, k: u32) -> String {
        let flags: String = self
            .flags_given(k)
            .map(|fl| format!(" {} = g.gave_f[{}];", flag(fl), fl.index()))
            .collect();
        if self.holes.gives_kept {
            return flags;
        }
        (4..12)
            .filter(|r| self.gives(k) & 1 << (r - 4) != 0)
            .map(|r| format!(" r{r} = g.gave[{}];", r - 4))
            .collect::<String>()
            + &flags
    }

    /// The flags `k` gives back to a direct call ([`flag_gives`]).
    pub(super) fn flags_given(&self, k: u32) -> impl Iterator<Item = Flag> + use<> {
        let m = self.flag_gives.get(&k).copied().unwrap_or(0);
        Flag::ALL
            .into_iter()
            .filter(move |fl| m & 1 << fl.index() != 0)
    }

    /// Before a return of this function's: what it gives back, into
    /// `Game::gave`.
    fn give(&self) -> String {
        (4..12)
            .filter(|r| self.gives(self.f.entry) & 1 << (r - 4) != 0)
            .map(|r| format!("g.gave[{}] = {}; ", r - 4, self.reg(r)))
            .chain(
                self.flags_given(self.f.entry)
                    .map(|fl| format!("g.gave_f[{}] = {}; ", fl.index(), flag(fl))),
            )
            .collect()
    }

    /// What a call passes of `m` (bits of r4-r11 its callee takes): all
    /// of them, or none with `--takes-zeroed` ([`Holes::takes_zeroed`]).
    fn taken(&self, m: u8) -> u8 {
        if self.holes.takes_zeroed { 0 } else { m }
    }

    /// A direct call at `at` to `k`: a hole where `k` takes r4-r11 from
    /// its callers and this call can't be shown to pass them (the
    /// summary's run never reached it, or `k` is another context's).
    pub(super) fn passes_at(&mut self, at: u32, k: u32) {
        if !self.takers.contains(&k) {
            return;
        }
        let seen = self
            .sums
            .get(self.f.entry)
            .is_some_and(|s| s.passes.contains(&(at, k)));
        if self.passed(k) == 0 || !seen {
            self.hole(at, HoleKind::Takes, format!("a call to {k:#010x}, which takes r4-r11 from its callers, that the summaries didn't see pass them (past a hole in this function, or from another code context)"));
        }
    }

    /// `k`'s shape, `None` for a four-register function or a stand-in
    /// (but one in its prototype's shape, `proto = true`).
    pub(super) fn shape(&self, k: u32) -> Option<Shape> {
        if self.holes.standins.contains_key(&k) && !self.holes.standin_protos.contains(&k) {
            return None;
        }
        self.shapes.get(&k).copied()
    }

    /// The registers of r0-r3 a shaped callee may change but doesn't give
    /// back (native/lift-returns-read): no caller reads them after it, so
    /// the caller's copy is dead across the call.
    pub(super) fn clobbers(&self, k: u32) -> u8 {
        if self.holes.standins.contains_key(&k) {
            return 0;
        }
        match (self.shape(k), self.sums.get(k)) {
            (Some(c), Some(s)) if s.returns => shape::changed(s) & !c.results,
            _ => 0,
        }
    }

    /// A plain call of `k` with this function's registers: what it
    /// assigns its results to, and the call (without `?`).
    fn call(&self, k: u32) -> (String, String) {
        let (m, e, ip) = (self.passed(k), self.echoes(k), self.ip(k));
        if m | e != 0 || ip {
            return (self.results_lhs(k), taking(k, self.taken(m) | e, ip));
        }
        let four = (0..4).map(|r| self.reg(r)).collect::<Vec<_>>().join(", ");
        match self.shape(k) {
            None if self.holes.lr.contains(&k) => (
                "[r0, r1, r2, r3] = ".into(),
                format!("{{ g.lr = r14; f_{k:08x}(g, r13, [{four}]) }}"),
            ),
            None => (
                "[r0, r1, r2, r3] = ".into(),
                format!("f_{k:08x}(g, r13, [{four}])"),
            ),
            Some(c) => {
                let (lent, q) = self.lent_args(k);
                let args: String = shape::regs(c.params)
                    .map(|r| match lent.iter().find(|(x, _)| *x == r) {
                        Some((_, e)) => format!(", {e}"),
                        None => format!(", {}", self.arg_reg(k, r)),
                    })
                    .collect();
                let (lets, st) = self.stack_args(k);
                let call = format!("f_{k:08x}(g, r13{args}{st})");
                let call = match (q, lets.is_empty()) {
                    (Some(q), _) => format!("{{ let q = {q}; {lets}{call} }}"),
                    (None, false) => format!("{{ {lets}{call} }}"),
                    (None, true) => call,
                };
                (lhs(c.results), call)
            }
        }
    }

    /// The `Lent`s the call at the exit printing passes
    /// (native/lift-lent-print), by its register: a lent object of this
    /// frame (`Lent::of(&mut lN, offset)`, with `--shadow-locals` its
    /// guest address too), or this function's borrowed parameter plus a
    /// constant (`pN.at(k)`). An object passed in two registers is one
    /// borrow, `q`, given second: its `Lent` at its start. The object
    /// is the one holding the bytes callee `k`'s parameter reaches from
    /// the address, which needn't hold the address itself (a struct
    /// whose callee reads only a field past its start: the `Lent` is
    /// then at a negative offset); one reaching nothing gets
    /// `Lent::NONE`.
    fn lent_args(&self, k: u32) -> (Vec<(usize, String)>, Option<String>) {
        let Some(i) = self.exit_i else {
            return (Vec::new(), None);
        };
        let at = (self.cur, i);
        let mut out = Vec::new();
        if let Some(ps) = self
            .lends
            .passes
            .get(&self.f.entry)
            .and_then(|m| m.get(&at))
        {
            for &(r, p, c) in ps {
                let e = if c == 0 {
                    format!("p{p}")
                } else {
                    format!("p{p}.at({})", off_text(c))
                };
                out.push((r as usize, e));
            }
        }
        let mut q = None;
        let lent = self
            .lends
            .lent_passes
            .get(&self.f.entry)
            .and_then(|m| m.get(&at));
        // The lent object address `o` passed in callee register `r` is
        // in: the one holding the first byte its borrower reaches.
        let local = |r: u8, o: i32| {
            let (lo, hi) = self.lends.reach.get(&(k, r)).copied()?;
            if lo >= hi {
                return None;
            }
            self.locals
                .iter()
                .find(|l| l.lent && l.holds(o + lo))
                .copied()
        };
        for &(r, o) in lent.into_iter().flatten() {
            let twice = |l: &Local| {
                lent.into_iter()
                    .flatten()
                    .filter(|&&(r, o)| local(r, o).as_ref() == Some(l))
                    .count()
                    > 1
            };
            let e = match local(r, o) {
                // A typed one lends by `&self`: no borrow to share.
                Some(l) if self.typed_local(&l).is_some() => self.lent_of(&l, o - l.lo),
                Some(l) if twice(&l) => {
                    assert!(
                        q.as_ref().is_none_or(|(x, _)| *x == l.lo),
                        "{:#010x}: two objects each lent twice in one call",
                        self.f.entry
                    );
                    q = Some((l.lo, self.lent_of(&l, 0)));
                    if o == l.lo {
                        "q".to_string()
                    } else {
                        format!("q.at({})", off_text(o - l.lo))
                    }
                }
                Some(l) => self.lent_of(&l, o - l.lo),
                // Its borrowers reach nothing of the frame.
                None => "Lent::NONE".to_string(),
            };
            out.push((r as usize, e));
        }
        (out, q.map(|(_, e)| e))
    }

    /// Argument register `r` of a call of `k` as [`FnPrinter::reg`]
    /// reads it, a constant one of the named values its parameter's type
    /// takes as that name (native/lift-value-names).
    fn arg_reg(&self, k: u32, r: usize) -> String {
        let e = self.reg(r);
        let named = const_text(&e).and_then(|c| {
            let vs = self.holes.values.as_deref()?.values_of_arg(k, r)?;
            self.value_name(vs, c)
        });
        named.unwrap_or(e)
    }

    /// What a call of `k`'s `x_` entry ([`taking`]) assigns its results
    /// to: its shape's, or all of r0-r3 for a four-register function.
    fn results_lhs(&self, k: u32) -> String {
        match self.shape(k) {
            Some(c) => lhs(c.results),
            None => "[r0, r1, r2, r3] = ".into(),
        }
    }

    /// A direct call of `k` at `at`: a call of libgcc's
    /// division printed as `/` or `%` where it can be ([`FnPrinter::division`]),
    /// else the call statement.
    pub(super) fn call_or_division(&mut self, k: u32, at: u32) -> String {
        if let Some(d) = self.division(k, at) {
            self.soft.divisions += 1;
            return d;
        }
        self.soft.div_calls += u64::from(self.div_routine(k).is_some());
        self.call_stmt(k)
    }

    /// Whether `k` is one of libgcc's division routines, by its
    /// names-file symbol ([`division_of`]).
    fn div_routine(&self, k: u32) -> Option<Div> {
        division_of(self.holes.fn_names.get(&k)?)
    }

    /// The direct calls of libgcc's division that may print as `/` or `%`
    /// ([`FnPrinter::division`]), before liveness: `k` is shaped, takes
    /// r0 and r1, takes nothing past r0-r3 and gives nothing back, and
    /// returns to a block of this function.
    pub(super) fn div_candidates(&self) -> DivSites {
        let mut out = BTreeMap::new();
        for gb in self.f.blocks.values() {
            for x in exits(self.ctx, gb) {
                let Plan::Call { target: k, ret } = x.plan else {
                    continue;
                };
                let Some(div) = self.div_routine(k) else {
                    continue;
                };
                let Some(c) = self.shape(k) else { continue };
                if self.passed(k) | self.echoes(k) | self.gives(k) != 0
                    || self.ip(k)
                    || c.params & 3 != 3
                    || !self.labels.contains_key(&ret)
                {
                    continue;
                }
                out.insert(x.at, (k, ret, div, None));
            }
        }
        out
    }

    /// What a division call of `k` returning to `ret` prints, with
    /// `live_in` live at each block: the register (a quotient's or a
    /// remainder's, of those the routine gives: `__aeabi_idivmod` gives
    /// both) and whether it is a remainder; `None` where another result
    /// of `k` is live at `ret`, so the call stays.
    pub(super) fn div_pick(
        &self,
        k: u32,
        ret: u32,
        div: Div,
        live_in: &BTreeMap<u32, live::Live>,
    ) -> Option<(usize, bool)> {
        let c = self.shape(k)?;
        let live = live_in.get(&ret).copied().unwrap_or(live::ALL) & 0xf;
        let (w, rem) = match div.rem {
            Some(r) if live & 1 << r != 0 || (live & 1 == 0 && c.results & 1 == 0) => (r, true),
            _ => (0, div.mod_r0),
        };
        let others = u32::from(c.results) & !(1u32 << w);
        (c.results & 1 << w != 0 && live & others == 0).then_some((w, rem))
    }

    /// A call of libgcc's division `k` (native/lift-libgcc-div; the
    /// callee known by its names-file symbol, [`division_of`]) as C's
    /// `/` or `%`, truncating, as `i32` or `u32`: one of
    /// [`FnPrinter::div_candidates`] where, of the results `k` gives,
    /// only the one printed is live at its return ([`FnPrinter::div_pick`]).
    /// Its liveness takes it to read r0 and r1 alone: what else the
    /// routine takes it only passes back, on its divide-by-0 path. A
    /// divisor that may be 0 keeps the call on that path (`if d != 0 {
    /// … } else { k(…)? }`: what the routine gives then is its own; its
    /// other parameters 0, as their values reach only results no one
    /// reads); a signed one that may be -1 divides by `wrapping_div`, as
    /// libgcc gives `i32::MIN` for `i32::MIN / -1`.
    fn division(&mut self, k: u32, at: u32) -> Option<String> {
        let &(dk, _, div, Some((w, rem))) = self.divs.get(&at)? else {
            return None;
        };
        if dk != k {
            return None;
        }
        let c = self.shape(k)?;
        let (n0, d0) = (self.reg(0), self.reg(1));
        let dc = const_text(&d0);
        // A dividend and divisor read once each, in order.
        let bind = dc.is_none() && !is_name(&d0);
        let (n, d) = if bind {
            ("n".to_string(), "d".to_string())
        } else {
            (n0.clone(), d0.clone())
        };
        let n = if one_term(&n) { n } else { format!("({n})") };
        let sym = if rem { "%" } else { "/" };
        let plant = self.holes.plant_div == Some(at) && dc != Some(0);
        self.soft.planted_div |= plant;
        let e = match (div.signed, dc) {
            (false, Some(dv)) => format!("{n} {sym} {dv:#x}"),
            (false, None) => format!("{n} {sym} {d}"),
            (true, Some(dv)) if dv as i32 != -1 => {
                format!("({n} as i32 {sym} {}) as u32", dv as i32)
            }
            (true, _) => format!(
                "({n} as i32).wrapping_{}({d} as i32) as u32",
                if rem { "rem" } else { "div" }
            ),
        };
        let e = if plant {
            format!("({e}).wrapping_add(1)")
        } else {
            e
        };
        let args: String = shape::regs(c.params)
            .map(|r| match r {
                0 => format!(", {n}"),
                1 => format!(", {d}"),
                _ => ", 0u32".to_string(),
            })
            .collect();
        let pick = match shape::regs(c.results).position(|r| r == w) {
            Some(i) if c.results.count_ones() > 1 => format!(".{i}"),
            _ => String::new(),
        };
        let (lets, st) = self.stack_args(k);
        let call = match lets.is_empty() {
            true => format!("f_{k:08x}(g, r13{args}{st})?{pick}"),
            false => format!("{{ {lets}f_{k:08x}(g, r13{args}{st})?{pick} }}"),
        };
        Some(match dc {
            Some(0) => format!("r{w} = {call};"),
            Some(_) => format!("r{w} = {e};"),
            None if bind => format!(
                "r{w} = {{ let (n, d) = ({n0}, {d0}); if d != 0 {{ {e} }} else {{ {call} }} }};"
            ),
            None => format!("r{w} = if {d} != 0 {{ {e} }} else {{ {call} }};"),
        })
    }

    /// The call statement: `lhs call?;`.
    fn call_stmt(&mut self, k: u32) -> String {
        let (lhs, call) = self.call(k);
        let given = self.take_given(k);
        self.soft.gives_taken += usize::from(!given.is_empty());
        format!("{lhs}{call}?;{given}")
    }

    /// Register `r` as the code printing now reads it: what this block
    /// let it be ([`FnPrinter::bound`]), or its local.
    pub(super) fn reg(&self, r: usize) -> String {
        match self.bound.get(r) {
            Some(Some(b)) => b.clone(),
            _ => format!("r{r}"),
        }
    }

    /// The registers of `m` (bit `n` for rN of r0-r3), each as
    /// [`FnPrinter::reg`] reads it, as a value: `()`, `r0`, `(r0, v3)`.
    fn regs_value(&self, m: u8) -> String {
        let rs: Vec<String> = shape::regs(m).map(|r| self.reg(r)).collect();
        match &rs[..] {
            [] => "()".into(),
            [r] => r.clone(),
            _ => format!("({})", rs.join(", ")),
        }
    }

    /// The registers of r0-r3 (bit `n` for rN) its summary shows hold
    /// its entry lr only on every return ([`Summary::lr_left`]): no value.
    pub(super) fn lr_left(&self) -> u8 {
        self.sums
            .get(self.f.entry)
            .filter(|s| s.returns)
            .map_or(0, |s| s.lr_left)
    }

    /// The registers of r0-r3 its returns give back: a shaped function's
    /// results; a four-register one's four, but one holding its entry lr
    /// only ([`FnPrinter::lr_left`]), which it gives back as passed, as a
    /// shaped one does each register that isn't a result (the summaries'
    /// callers take it so: `Sum::lr_kept`).
    pub(super) fn returned(&self) -> u8 {
        self.me.map_or(0xf & !self.lr_left(), |sh| sh.results)
    }

    /// The return statement.
    pub(super) fn ret(&self) -> String {
        let returned = self.returned();
        let e = match self.me {
            None => format!(
                "[{}]",
                (0..4)
                    .map(|r| if returned & 1 << r != 0 {
                        self.reg(r)
                    } else {
                        format!("e{r}")
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some(s) => self.regs_value(s.results),
        };
        // After a context restore, a return into its save's caller
        // ([`longjmp`]).
        let restore = if self.restoring {
            format!(
                "if ctx_buf != 0 {{ restore(ctx_buf, [{}]); }} ",
                (0..4).map(|r| self.reg(r)).collect::<Vec<_>>().join(", ")
            )
        } else {
            String::new()
        };
        format!("{restore}{}return Ok({e});", self.give())
    }

    /// A tail call, `call` of `k` (`None`: through `call_fn`) giving
    /// `results` (`None`: all of r0-r3) into `lhs`: returned as it is
    /// where this function gives the same. One that gives r4-r11 back
    /// ([`Summary::gives`]) takes what `k` gives first, then returns its
    /// own: `k` gives every one of them it may change (the summaries'
    /// closure over jumps), or it is a hole.
    pub(super) fn tail(
        &mut self,
        k: Option<u32>,
        results: Option<u8>,
        lhs: &str,
        call: &str,
    ) -> String {
        let mine = self.gives(self.f.entry);
        if mine == 0 {
            return if results == self.me.map(|m| m.results) {
                format!("return {call};")
            } else {
                format!("{lhs}{call}?; {}", self.ret())
            };
        }
        let given = match k {
            Some(k) => {
                // (No summary: a stand-in, which may change any of
                // them; another code context's has its own.)
                let changes = match self.sums.get(k) {
                    Some(s) => (s.changes >> 4) as u8,
                    None => self.gives_by.get(&k).map_or(0xff, |&(c, _)| (c >> 4) as u8),
                };
                if mine & changes & !self.gives(k) != 0 {
                    self.hole(
                        self.f.entry & !1,
                        HoleKind::Takes,
                        format!("gives r4-r11 back to its callers and jumps into {k:#010x}, which changes one and doesn't give it back (a stand-in, or another code context's)"),
                    );
                }
                self.take_given(k)
            }
            None => String::new(),
        };
        format!("{lhs}{call}?;{given} {}", self.ret())
    }

    pub(super) fn call_then(&mut self, call: String, ret: u32, at: u32) -> String {
        // A return site that is another function's entry: the call
        // returns into it, as a fall (a callee that never returns never
        // gets there; `--fall-as-tail-call` makes it a tail call, as for a
        // fall). One with no code: the callee never returns.
        let then = if self.labels.contains_key(&ret) {
            self.goto(ret, at)
        } else if self.all.contains(&ret) {
            self.fall_into(ret)
        } else {
            NEVER_RETURNS.to_string()
        };
        format!("{call}\n                    {then}")
    }

    /// An indirect call at `at` to key `k` through `call_fn`: all of
    /// r0-r3 in and out, or, where its callee set is complete, what its
    /// callees read in and what they may change out.
    pub(super) fn call_fn(&mut self, at: u32, k: &str) -> String {
        self.soft.indirect += 1;
        let (pass, back) = self.args.by_site.get(&at).copied().unwrap_or((0xf, 0xf));
        if self.args.by_site.contains_key(&at) {
            self.soft.indirect_complete += 1;
            if pass == 0xf {
                self.soft.indirect_four_complete += 1;
            }
        }
        // The functions the holes file says this call reaches that take
        // one of r4-r11 (`[[takes]]`): to those, with this function's.
        let mut named: Vec<(u32, u8, bool)> = self
            .holes
            .takes
            .iter()
            .filter(|(_, (sites, _))| sites.contains(&at))
            .map(|(&e, _)| (e, self.passed(e)))
            .filter(|&(e, m)| {
                let seen = |s: &Summary| s.passes.contains(&(at, e));
                m != 0 && self.sums.get(self.f.entry).is_some_and(seen)
            })
            .map(|(e, m)| (e, self.taken(m), true))
            .collect();
        // And those of its callee set that return one of r4-r11 as it
        // came: with that register ([`FnPrinter::echoes`]).
        for &e in self.args.echoes.get(&at).into_iter().flatten() {
            if let Some(n) = named.iter_mut().find(|n| n.0 == e) {
                n.1 |= self.echoes(e);
            } else if self.echoes(e) != 0 {
                named.push((e, self.echoes(e), false));
            }
        }
        if !named.is_empty() {
            let mut t = format!("match {k} {{ ");
            for (e, m, takes) in named {
                if takes {
                    self.soft.passes.insert((at, e));
                }
                write!(
                    t,
                    "{:#010x} => {{ {}{}?; }} ",
                    self.id(e),
                    self.results_lhs(e),
                    taking(e, m, false)
                )
                .unwrap();
            }
            write!(t, "k => {{ {} }} }}", call_fn_text("k", pass, back)).unwrap();
            return t;
        }
        call_fn_text(k, pass, back)
    }

    /// Whether exit `x`'s printed code ([`FnPrinter::exit`]) reads its
    /// target value: only a dynamic jump's does, unless it is a plain
    /// return to the entry lr or a call through a register whose one
    /// callee is called directly.
    pub(super) fn reads_target(&self, x: &ExitInfo) -> bool {
        if x.plan == Plan::Unwind {
            return true;
        }
        let Plan::Dynamic { ret, target, .. } = x.plan else {
            return false;
        };
        if ret.is_some() {
            return !target.is_some_and(|tk| self.all.contains(&tk) && !self.takers.contains(&tk));
        }
        let to_lr = self
            .sums
            .get(self.f.entry)
            .is_some_and(|s| s.lr_returns.contains(&x.at));
        !(to_lr && self.lr_ret)
    }
}

/// A call of `k`, which takes the registers of `m` (bit `n - 4` for rN,
/// of r4-r11) from its callers, and r12 with `ip` ([`Summary::ip`]): its
/// extended entry with r0-r3 and those of the caller's, the rest as
/// `Regs::call` gives them (without `?`).
pub(super) fn taking(k: u32, m: u8, ip: bool) -> String {
    let hi: Vec<String> = (4..12)
        .map(|r| {
            if m & 1 << (r - 4) != 0 {
                format!("r{r}")
            } else {
                "0".into()
            }
        })
        .collect();
    format!(
        "x_{k:08x}(g, Regs {{ r: [r0, r1, r2, r3, {}, {}, r13, RET], f: [false; 4] }})",
        hi.join(", "),
        if ip { "r12" } else { "0" }
    )
}

/// A `call_fn` call to key `k` passing the registers of `pass` (0 for the
/// rest) and taking back those of `back` (bits for r0-r3).
pub(super) fn call_fn_text(k: &str, pass: u8, back: u8) -> String {
    let a: Vec<String> = (0..4)
        .map(|r| {
            if pass & 1 << r != 0 {
                format!("r{r}")
            } else {
                "0".into()
            }
        })
        .collect();
    let call = format!("call_fn(g, {k}, r13, [{}])?", a.join(", "));
    if back == 0xf {
        return format!("[r0, r1, r2, r3] = {call};");
    }
    if back == 0 {
        return format!("{{ {call}; }}");
    }
    let set: Vec<String> = shape::regs(back)
        .map(|r| format!(" r{r} = o[{r}];"))
        .collect();
    format!("{{ let o = {call};{} }}", set.concat())
}

/// [`call_fn_args`] for one callee set: what the call passes and takes
/// back, given each callee's shape (`None`: four registers).
pub(super) fn site_args(cs: &BTreeSet<u32>, shape: impl Fn(u32) -> Option<Shape>) -> (u8, u8) {
    let (mut reads, mut back, mut kept) = (0u8, 0u8, 0u8);
    for &c in cs {
        let (p, r) = shape(c).map_or((0xf, 0xf), |sh| (sh.params, sh.results));
        reads |= p;
        back |= r;
        kept |= !r & 0xf;
    }
    (reads | (back & kept), back)
}

pub(super) struct Args {
    by_site: BTreeMap<u32, (u8, u8)>,
    /// The callees of each call's set that return one of r4-r11 as it
    /// came ([`Summary::echoes`]): it calls them with that register.
    echoes: BTreeMap<u32, Vec<u32>>,
    /// The sites whose callees' summaries (holes or not) read all four
    /// between them, and those with a four-register callee.
    pub(super) union_four: usize,
    pub(super) four_reg_callee: usize,
}

/// What each indirect call with a complete callee set passes `call_fn`
/// and takes back from it (bits for r0-r3), by its address. A shaped
/// callee's adapter reads its parameters and gives back its results and
/// the rest as they went in; a four-register one (a summary hole, a
/// stand-in) reads and gives back all four. So the call takes back what
/// any callee may change, and passes what any reads, and what one may
/// change while another leaves it as it came (that one gives back what
/// was passed).
pub(super) fn call_fn_args(sets: &Sets, codes: &[Code], shaped: &BTreeMap<u32, Shape>) -> Args {
    let sums: BTreeMap<u32, &Summary> = codes
        .iter()
        .flat_map(|c| c.sums.by_entry.iter().map(|(&k, s)| (k, s)))
        .collect();
    let mut a = Args {
        by_site: BTreeMap::new(),
        echoes: BTreeMap::new(),
        union_four: 0,
        four_reg_callee: 0,
    };
    for (&at, cs) in sets {
        let echo: Vec<u32> = cs
            .iter()
            .copied()
            .filter(|c| sums.get(c).is_some_and(|s| !s.echoes.is_empty()))
            .collect();
        if !echo.is_empty() {
            a.echoes.insert(at, echo);
        }
        let raw = cs
            .iter()
            .fold(0, |m, c| m | sums.get(c).map_or(0xf, |s| s.params));
        a.union_four += usize::from(raw == 0xf);
        a.four_reg_callee += usize::from(cs.iter().any(|c| !shaped.contains_key(c)));
        a.by_site
            .insert(at, site_args(cs, |c| shaped.get(&c).copied()));
    }
    a
}

/// The calls of libgcc's division printed as `/` or `%`, by the exit's
/// address ([`FnPrinter::division`]): callee, return site, routine, and
/// the register printed and whether it is a remainder (`None` until the
/// liveness settles).
pub(super) type DivSites = BTreeMap<u32, (u32, u32, Div, Option<(usize, bool)>)>;

/// One of libgcc's division routines (native/lift-libgcc-div): signed or
/// unsigned, and what it gives: the quotient in r0, the remainder in r0
/// (`mod_r0`: agbcc's `__modsi3`), or the quotient in r0 and the remainder
/// in `rem` (GCC's `__aeabi_idivmod`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Div {
    pub(super) signed: bool,
    pub(super) mod_r0: bool,
    pub(super) rem: Option<usize>,
}

/// The division routine a names-file symbol names: agbcc's four
/// (`__divsi3`, `__udivsi3`, `__modsi3`, `__umodsi3`) and GCC's
/// `__aeabi_idiv`, `__aeabi_uidiv`, `__aeabi_idivmod` and
/// `__aeabi_uidivmod`, or a linker's Thumb veneer of one
/// (`____aeabi_uidivmod_from_thumb`). By name, not code (the owner's
/// decision of 2026-11-24: naming, not the parked library recognition).
pub(super) fn division_of(name: &str) -> Option<Div> {
    let n = name.trim_start_matches('_');
    let n = n.strip_suffix("_from_thumb").unwrap_or(n);
    let d = |signed, mod_r0, rem| {
        Some(Div {
            signed,
            mod_r0,
            rem,
        })
    };
    match n {
        "divsi3" | "aeabi_idiv" => d(true, false, None),
        "udivsi3" | "aeabi_uidiv" => d(false, false, None),
        "modsi3" => d(true, true, None),
        "umodsi3" => d(false, true, None),
        "aeabi_idivmod" => d(true, false, Some(1)),
        "aeabi_uidivmod" => d(false, false, Some(1)),
        _ => None,
    }
}

/// The registers of r0-r3 (bit `n` for rN) BIOS call `n`'s printed code
/// ([`FnPrinter::exit`]'s `Plan::Swi`) reads: `VBlankIntrWait` none, as
/// it sets its own. All four for one the library doesn't have (a hole).
pub(super) fn swi_reads(n: u8) -> u8 {
    match n {
        0x00 | 0x02 | 0x03 | 0x05 | 0x25 | 0x28 => 0,
        0x01 | 0x08 | 0x19 => 0b1,
        0x04 | 0x0A => 0b11,
        0x1F => 0b111,
        _ => 0xf,
    }
}

/// The registers of r0-r3 BIOS call `n`'s printed code ([`swi_reads`])
/// sets whatever it reads: its results.
pub(super) fn swi_writes(n: u8) -> u8 {
    match n {
        0x04 | 0x08 | 0x1F | 0x25 => 0b1,
        0x05 => 0b11,
        0x0A => 0b1011,
        0x06 | 0x0B | 0x0C | 0x0E | 0x0F | 0x11..=0x15 => 0xf,
        _ => 0,
    }
}

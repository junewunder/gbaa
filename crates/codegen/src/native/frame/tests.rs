//! The escape analysis on hand-built IR: one case per [`Kind`] and a slot
//! that doesn't escape.

use super::*;
use armv4t::sem::Reg;

/// A block's IR, built by hand.
#[derive(Default)]
struct B {
    insts: Vec<Inst>,
}

impl B {
    fn op(&mut self, op: Op) -> ValueId {
        self.insts.push(Inst { op, guard: None });
        ValueId(self.insts.len() as u32 - 1)
    }
    fn k(&mut self, c: u32) -> ValueId {
        self.op(Op::Const(c))
    }
    fn get(&mut self, r: u8) -> ValueId {
        self.op(Op::GetReg(Reg(r)))
    }
    fn set(&mut self, r: u8, v: ValueId) {
        self.op(Op::SetReg(Reg(r), v));
    }
    fn add(&mut self, a: ValueId, b: ValueId) -> ValueId {
        self.op(Op::Bin(BinOp::Add, a, b))
    }
    /// sp + c (c may be negative), as a value.
    fn sp(&mut self, c: i32) -> ValueId {
        let sp = self.get(13);
        let k = self.k(c as u32);
        self.add(sp, k)
    }
    fn ld(&mut self, addr: ValueId) -> ValueId {
        self.op(Op::Load {
            width: Width::Word,
            addr,
        })
    }
    fn st(&mut self, addr: ValueId, value: ValueId) -> ValueId {
        self.op(Op::Store {
            width: Width::Word,
            addr,
            value,
        })
    }
    /// `push {r4, lr}; sub sp, #8`: sp is the entry's -16.
    fn prologue(&mut self) {
        for (o, r) in [(-8, 4), (-4, 14)] {
            let a = self.sp(o);
            let v = self.get(r);
            self.st(a, v);
        }
        let sp = self.sp(-16);
        self.set(13, sp);
    }
    fn exit(&mut self) -> usize {
        let t = self.k(0);
        self.op(Op::Exit(Exit::Jump(t))).index()
    }
}

/// Function `entry`'s blocks: each (key, IR, the edge its last inst takes).
fn func(entry: u32, bs: Vec<(u32, B, Edge)>) -> (u32, Vec<(u32, Vec<Inst>, Edge)>) {
    let bs = bs
        .into_iter()
        .map(|(k, mut b, e)| {
            b.exit();
            (k, b.insts, e)
        })
        .collect();
    (entry, bs)
}

type Fns = Vec<(u32, Vec<(u32, Vec<Inst>, Edge)>)>;

fn frames_of(fns: &Fns) -> BTreeMap<u32, Frame> {
    frames_for_calls(fns, &Sets::new(), &AllFour)
}

fn frames_for_calls(fns: &Fns, sets: &Sets, env: &dyn Env) -> BTreeMap<u32, Frame> {
    let fs: Vec<(u32, BTreeMap<u32, FBlock>)> = fns
        .iter()
        .map(|(e, bs)| {
            let m = bs
                .iter()
                .map(|(k, insts, edge)| {
                    (
                        *k,
                        FBlock {
                            insts,
                            edges: BTreeMap::from([(insts.len() - 1, edge.clone())]),
                        },
                    )
                })
                .collect();
            (*e, m)
        })
        .collect();
    frames_with_sets(&fs, env, &StackParams::new(), sets, &BTreeSet::new())
}

#[test]
fn indirect_wrapper_passes_callers_save_to_an_ip_reader() {
    let mut caller = B::default();
    caller.prologue();
    caller.op(Op::Insn(100));
    let mut wrapper = B::default();
    wrapper.prologue();
    // Each prologue reserves 16 bytes. Pass the wrapper's entry sp
    // in ip, then read the caller's saved r4 at entry sp + 8.
    let entry = wrapper.sp(16);
    wrapper.set(12, entry);
    let mut leaf = B::default();
    let ip = leaf.get(12);
    let offset = leaf.k(8);
    let addr = leaf.add(ip, offset);
    let saved = leaf.ld(addr);
    leaf.set(0, saved);
    // An unrelated stack reader sets the fallback argument extent.
    let mut reader = B::default();
    let addr = reader.sp(8);
    reader.ld(addr);
    let fns = vec![
        func(
            1,
            vec![
                (
                    1,
                    caller,
                    Edge::Call {
                        target: None,
                        ret: 2,
                    },
                ),
                (2, B::default(), Edge::Return),
            ],
        ),
        func(
            3,
            vec![
                (
                    3,
                    wrapper,
                    Edge::Call {
                        target: Some(5),
                        ret: 4,
                    },
                ),
                (4, B::default(), Edge::Return),
            ],
        ),
        func(5, vec![(5, leaf, Edge::Return)]),
        func(6, vec![(6, reader, Edge::Return)]),
    ];
    let sets = Sets::from([(100, BTreeSet::from([3]))]);
    let mut sums = Summaries::default();
    sums.by_entry.insert(
        5,
        Summary {
            ip: Some(crate::saves::Cause::Reads(5)),
            returns: true,
            ..Summary::default()
        },
    );
    let env = FromSummaries {
        sums: &sums,
        taken: BTreeSet::from([3]),
        named: &BTreeSet::new(),
        vars: &Vars::new(),
    };
    let fs = frames_for_calls(&fns, &sets, &env);
    assert!(at(&fs[&1], -8).escapes());
}

#[test]
fn an_indirect_leaf_can_observe_a_save_as_an_argument() {
    let mut b = B::default();
    b.prologue();
    b.op(Op::Insn(100));
    let caller = func(
        1,
        vec![
            (
                1,
                b,
                Edge::Call {
                    target: None,
                    ret: 2,
                },
            ),
            (2, B::default(), Edge::Return),
        ],
    );
    let leaf = func(3, vec![(3, B::default(), Edge::Return)]);
    // Plant a second target returning the caller's saved r4 in r0.
    // Comparing RAM outside the stack would miss the missing push.
    let mut c = B::default();
    let a = c.sp(8);
    let v = c.ld(a);
    c.set(0, v);
    let reader = func(4, vec![(4, c, Edge::Return)]);
    let wrapper = |entry, target| {
        func(
            entry,
            vec![
                (
                    entry,
                    B::default(),
                    Edge::Call {
                        target: Some(target),
                        ret: entry + 1,
                    },
                ),
                (entry + 1, B::default(), Edge::Return),
            ],
        )
    };
    // With r0 = 12, even this negative base reaches the saved word.
    let mut b = B::default();
    let base = b.sp(-4);
    let index = b.get(0);
    let addr = b.add(base, index);
    let value = b.ld(addr);
    b.set(0, value);
    let indexed = func(9, vec![(9, b, Edge::Return)]);
    let fns = vec![
        caller,
        leaf,
        reader,
        wrapper(5, 3),
        wrapper(7, 4),
        indexed,
        func(10, vec![]),
    ];
    let check = |targets: &[u32]| {
        let sets = Sets::from([(100, targets.iter().copied().collect())]);
        let fs = frames_for_calls(&fns, &sets, &AllFour);
        let f = &fs[&1];
        assert!(at(f, -8).saved);
        f.in_locals(&f.locals(&[])) && !at(f, -8).escapes()
    };
    assert!(check(&[3]));
    assert!(check(&[3, 5]));
    assert!(!check(&[7]));
    assert!(!check(&[9]));
    assert!(!check(&[10]));
    assert!(!check(&[3, 4]));
    assert!(!check(&[3, 99]));
    assert!(!check(&[]));
}

/// [`frames_of`] where a call to `9` never returns.
fn frames_9_never_returns(fns: &Fns) -> BTreeMap<u32, Frame> {
    struct NeverReturns;
    impl Env for NeverReturns {
        fn params(&self, _: Option<u32>, _: u32) -> u16 {
            0xf
        }
        fn returns(&self, t: Option<u32>) -> bool {
            t != Some(9)
        }
    }
    let fs: Vec<(u32, BTreeMap<u32, FBlock>)> = fns
        .iter()
        .map(|(e, bs)| {
            let m = bs
                .iter()
                .map(|(k, insts, edge)| {
                    (
                        *k,
                        FBlock {
                            insts,
                            edges: BTreeMap::from([(insts.len() - 1, edge.clone())]),
                        },
                    )
                })
                .collect();
            (*e, m)
        })
        .collect();
    frames(&fs, &NeverReturns)
}

/// The frame of a one-block function `b`, ending with `edge`.
fn one(b: B, edge: Edge) -> Frame {
    frames_of(&vec![func(1, vec![(1, b, edge)])])
        .remove(&1)
        .unwrap()
}

/// The slot at `lo` and how it escapes.
fn at(f: &Frame, lo: i32) -> &Slot {
    f.slots
        .iter()
        .find(|s| s.lo == lo)
        .unwrap_or_else(|| panic!("no slot at {lo}: {:?}", f.slots))
}

fn kinds(f: &Frame, lo: i32) -> Vec<Kind> {
    let e = at(f, lo).escapes;
    Kind::ALL
        .into_iter()
        .filter(|k| e & *k as u8 != 0)
        .collect()
}

#[test]
fn a_local_only_loaded_and_stored_through_sp_doesnt_escape() {
    let mut b = B::default();
    b.prologue();
    let a = b.sp(0); // the new sp: the entry's -16
    let x = b.get(0);
    let st = b.st(a, x).index();
    let a2 = b.sp(4);
    let ld = b.ld(a2).index();
    let r = b.k(0);
    b.set(0, r);
    let f = one(b, Edge::Return);
    assert_eq!(
        f.slots.iter().map(|s| (s.lo, s.hi)).collect::<Vec<_>>(),
        vec![(-16, -12), (-12, -8), (-8, -4), (-4, 0)]
    );
    assert!(f.slots.iter().all(|s| !s.escapes()), "{:?}", f.slots);
    assert!(at(&f, -8).saved && at(&f, -4).saved && !at(&f, -16).saved);
    assert_eq!(f.escapes_at(1, st), Some(false));
    assert_eq!(f.escapes_at(1, ld), Some(false));
    assert!(!f.lost);
}

#[test]
fn an_address_passed_to_a_callee_escapes_with_what_is_above_it() {
    let mut b = B::default();
    b.prologue();
    // A local at -12 the code writes; a pointer to -16 passed in r0.
    let a = b.sp(4);
    let x = b.k(7);
    b.st(a, x);
    let p = b.sp(0);
    b.set(0, p);
    let f = one(
        b,
        Edge::Call {
            target: Some(9),
            ret: 2,
        },
    );
    // -16 has no access of its own: only the callee writes it.
    assert_eq!((at(&f, -16).lo, at(&f, -16).hi), (-16, -16));
    assert_eq!(kinds(&f, -16), vec![Kind::Call]);
    // The object may reach -12, but not the saved registers.
    assert_eq!(kinds(&f, -12), vec![Kind::Call]);
    assert!(!at(&f, -8).escapes() && !at(&f, -4).escapes());
    assert_eq!(f.escaping(), 2);
}

/// [`frames_of`] where function 1's frame holds C variables `vars`.
fn frames_vars(fns: &Fns, vars: Vec<(i32, i32)>) -> BTreeMap<u32, Frame> {
    struct WithVars(Vec<(i32, i32)>);
    impl Env for WithVars {
        fn params(&self, _: Option<u32>, _: u32) -> u16 {
            0xf
        }
        fn vars(&self, f: u32) -> Vec<(i32, i32)> {
            if f == 1 { self.0.clone() } else { Vec::new() }
        }
    }
    let fs: Vec<(u32, BTreeMap<u32, FBlock>)> = fns
        .iter()
        .map(|(e, bs)| {
            let m = bs
                .iter()
                .map(|(k, insts, edge)| {
                    (
                        *k,
                        FBlock {
                            insts,
                            edges: BTreeMap::from([(insts.len() - 1, edge.clone())]),
                        },
                    )
                })
                .collect();
            (*e, m)
        })
        .collect();
    frames(&fs, &WithVars(vars))
}

#[test]
fn an_address_passed_inside_a_c_variable_reaches_its_end_only() {
    // As above, `f(&x)` with `x` the C variable at -16..-12: the local at
    // -12 is another variable's, and stays the frame's own.
    let make = || {
        let mut b = B::default();
        b.prologue();
        let a = b.sp(4);
        let x = b.k(7);
        b.st(a, x);
        let p = b.sp(0);
        b.set(0, p);
        let call = Edge::Call {
            target: Some(9),
            ret: 2,
        };
        vec![func(1, vec![(1, b, call)])]
    };
    let f = frames_vars(&make(), vec![(-16, -12)]).remove(&1).unwrap();
    assert_eq!(kinds(&f, -16), vec![Kind::Call]);
    assert!(!at(&f, -12).escapes(), "{:?}", f.slots);
    assert_eq!(f.escaping(), 1);
    assert_eq!(f.object_end(-16), Some(-12));
    // A variable of 8 bytes there (an array) takes -12 in.
    let f = frames_vars(&make(), vec![(-16, -8)]).remove(&1).unwrap();
    assert_eq!(kinds(&f, -12), vec![Kind::Call]);
    // One that doesn't hold the address bounds nothing.
    let f = frames_vars(&make(), vec![(-12, -8)]).remove(&1).unwrap();
    assert_eq!(kinds(&f, -12), vec![Kind::Call]);
}

#[test]
fn an_address_stored_to_memory_escapes() {
    let mut b = B::default();
    b.prologue();
    let a = b.sp(0);
    let x = b.k(1);
    b.st(a, x);
    let g = b.k(0x0300_0000);
    let p = b.sp(0);
    b.st(g, p);
    let f = one(b, Edge::Return);
    assert_eq!(kinds(&f, -16), vec![Kind::Stored]);
}

#[test]
fn an_address_stored_in_a_slot_escapes_when_that_slot_does() {
    // -12 holds a pointer to -16, and -12's address goes to a callee.
    let mut b = B::default();
    b.prologue();
    let a = b.sp(4);
    let p = b.sp(0);
    b.st(a, p);
    let q = b.sp(4);
    b.set(1, q);
    let f = one(
        b,
        Edge::Call {
            target: None,
            ret: 2,
        },
    );
    assert_eq!(kinds(&f, -16), vec![Kind::Stored]);
    // The object at -16 may reach -12 too.
    assert_eq!(kinds(&f, -12), vec![Kind::Call, Kind::Stored]);
    // A slot holding a pointer, its own address kept, keeps it.
    let mut b = B::default();
    b.prologue();
    let a = b.sp(4);
    let p = b.sp(0);
    b.st(a, p);
    let f = one(b, Edge::Return);
    assert!(f.slots.iter().all(|s| !s.escapes()), "{:?}", f.slots);
}

#[test]
fn a_pointer_spilled_and_reloaded_is_still_followed() {
    let mut b = B::default();
    b.prologue();
    let a = b.sp(4);
    let p = b.sp(0);
    b.st(a, p);
    let a2 = b.sp(4);
    let back = b.ld(a2);
    b.set(0, back);
    let f = one(
        b,
        Edge::Call {
            target: Some(9),
            ret: 2,
        },
    );
    // -12 holds the pointer; its own address didn't go anywhere, but it
    // sits above -16, inside the object the callee may reach, so what it
    // holds escapes again.
    assert_eq!(kinds(&f, -16), vec![Kind::Call, Kind::Stored]);
    assert_eq!(kinds(&f, -12), vec![Kind::Call, Kind::Stored]);
}

#[test]
fn an_address_returned_escapes() {
    let mut b = B::default();
    b.prologue();
    let p = b.sp(8); // the entry's -8: a saved register's slot
    b.set(0, p);
    let f = one(b, Edge::Return);
    assert_eq!(kinds(&f, -8), vec![Kind::Returned]);
    assert!(!at(&f, -4).escapes());
}

#[test]
fn arithmetic_the_run_cant_follow_escapes() {
    // A local array at -16..-8, indexed by r1.
    let mut b = B::default();
    b.prologue();
    let a = b.sp(0);
    let x = b.k(0);
    b.st(a, x);
    let base = b.sp(0);
    let i = b.get(1);
    let four = b.k(2);
    let off = b.op(Op::Shift {
        kind: armv4t::sem::ShiftType::Lsl,
        v: i,
        amount: four,
    });
    let p = b.add(base, off);
    let ld = b.ld(p).index();
    let f = one(b, Edge::Return);
    assert_eq!(kinds(&f, -16), vec![Kind::Arithmetic]);
    assert_eq!(f.places[&(1, ld)], Place::Through(BTreeSet::from([-16])));
    assert_eq!(f.escapes_at(1, ld), Some(true));
}

#[test]
fn a_callees_stack_arguments_escape() {
    // The caller writes an argument at its sp, the callee reads it at its
    // entry sp.
    let mut b = B::default();
    b.prologue();
    let a = b.sp(0);
    let x = b.k(5);
    b.st(a, x);
    let a = b.sp(4);
    b.st(a, x);
    let caller = func(
        1,
        vec![(
            1,
            b,
            Edge::Call {
                target: Some(9),
                ret: 2,
            },
        )],
    );
    let mut c = B::default();
    let a = c.sp(0);
    c.ld(a);
    let callee = func(9, vec![(9, c, Edge::Return)]);
    let fs = frames_of(&vec![caller, callee]);
    assert_eq!(fs[&9].args, 4);
    assert_eq!(kinds(&fs[&1], -16), vec![Kind::Args]);
    assert!(!at(&fs[&1], -12).escapes());
}

/// A caller (1) writing a word at its sp and calling 9 (`edge` of its
/// call), and 9 reading its entry sp by `callee` (a load, or with
/// `store`, a store too).
fn stack_arg_pair(edge: Edge, store: bool) -> Fns {
    let mut b = B::default();
    b.prologue();
    let a = b.sp(0);
    let x = b.k(5);
    b.st(a, x);
    let caller = func(1, vec![(1, b, edge)]);
    let mut c = B::default();
    let a = c.sp(0);
    let v = c.ld(a);
    if store {
        c.st(a, v);
    }
    vec![caller, func(9, vec![(9, c, Edge::Return)])]
}

fn call9() -> Edge {
    Edge::Call {
        target: Some(9),
        ret: 2,
    }
}

/// [`frames_of`] with [`stack_params`] taken first.
fn frames_params(fns: &Fns) -> (StackParams, BTreeMap<u32, Frame>) {
    let fs: Vec<(u32, BTreeMap<u32, FBlock>)> = fns
        .iter()
        .map(|(e, bs)| {
            let m = bs
                .iter()
                .map(|(k, insts, edge)| {
                    (
                        *k,
                        FBlock {
                            insts,
                            edges: BTreeMap::from([(insts.len() - 1, edge.clone())]),
                        },
                    )
                })
                .collect();
            (*e, m)
        })
        .collect();
    let ps = stack_params(&[], &frames(&fs, &AllFour), |_| true);
    let again = frames_with(&fs, &AllFour, &ps);
    (ps, again)
}

#[test]
fn a_callee_only_loading_its_stack_argument_takes_it_as_a_parameter() {
    let (ps, fs) = frames_params(&stack_arg_pair(call9(), false));
    assert_eq!(ps, StackParams::from([(9, vec![(0, 4)])]));
    // The caller's slot is a local now: nothing of its frame escapes.
    assert!(!at(&fs[&1], -16).escapes());
    assert!(fs[&1].locals(&[]).iter().any(|l| l.lo == -16));
    // The callee's load reads the parameter.
    let ld = fs[&9]
        .places
        .keys()
        .copied()
        .next()
        .expect("the callee's load");
    assert_eq!(fs[&9].stack_param_at(&ps[&9], ld.0, ld.1), Some((0, 0, 4)));
}

#[test]
fn a_callee_storing_to_its_callers_frame_takes_no_parameter() {
    let (ps, fs) = frames_params(&stack_arg_pair(call9(), true));
    assert!(ps.is_empty());
    assert_eq!(kinds(&fs[&1], -16), vec![Kind::Args]);
}

#[test]
fn a_tail_called_callee_takes_no_parameter() {
    let (ps, _) = frames_params(&stack_arg_pair(Edge::Tail(Some(9)), false));
    assert!(ps.is_empty());
}

#[test]
fn a_callee_whose_address_is_taken_takes_no_parameter() {
    let fns = stack_arg_pair(call9(), false);
    let fs = frames_of(&fns);
    assert!(stack_params(&9u32.to_le_bytes(), &fs, |_| true).is_empty());
    assert!(stack_params(&[], &fs, |k| k != 9).is_empty());
}

#[test]
fn an_address_passed_as_a_stack_argument_escapes() {
    // `f(1, 2, 3, 4, &x)`: the argument word at sp (-16) holds &x (-12),
    // and nothing else escapes.
    let mut b = B::default();
    b.prologue();
    let x = b.sp(4);
    let k = b.k(9);
    b.st(x, k);
    let a = b.sp(0);
    let p = b.sp(4);
    b.st(a, p);
    let caller = func(
        1,
        vec![(
            1,
            b,
            Edge::Call {
                target: Some(9),
                ret: 2,
            },
        )],
    );
    let mut c = B::default();
    let a = c.sp(0);
    c.ld(a);
    let fns = vec![caller, func(9, vec![(9, c, Edge::Return)])];
    let fs = frames_of(&fns);
    assert_eq!(kinds(&fs[&1], -16), vec![Kind::Args]);
    assert_eq!(kinds(&fs[&1], -12), vec![Kind::Stored]);

    let (_, fs) = frames_params(&fns);
    assert!(kinds(&fs[&1], -16).is_empty());
    assert_eq!(kinds(&fs[&1], -12), vec![Kind::Call]);
    assert!(fs[&1].passed_else.contains(&-12));
}

#[test]
fn stack_parameters_pass_the_current_pointer_and_its_whole_object() {
    let mut b = B::default();
    b.prologue();
    let sp = b.sp(-16);
    b.set(13, sp);
    let arg = b.sp(4);
    let old = b.sp(8);
    let array = b.sp(12);
    let next = b.sp(16);
    let k = b.k(7);
    b.st(old, k);
    b.st(array, k);
    b.st(next, k);
    b.st(arg, old);
    b.st(arg, array);
    let mut c = B::default();
    let a = c.sp(4);
    c.ld(a);
    let (_, fs) = frames_params(&vec![
        func(1, vec![(1, b, call9())]),
        func(9, vec![(9, c, Edge::Return)]),
    ]);
    let f = &fs[&1];
    assert!(kinds(f, -28).is_empty());
    assert!(kinds(f, -24).is_empty());
    assert_eq!(kinds(f, -20), vec![Kind::Call]);
    assert_eq!(kinds(f, -16), vec![Kind::Call]);
    assert!(kinds(f, -8).is_empty());
}

#[test]
fn sp_lost_escapes_every_slot() {
    let mut b = B::default();
    b.prologue();
    let a = b.sp(0);
    let x = b.k(5);
    b.st(a, x);
    let r = b.get(0);
    b.set(13, r);
    let f = one(b, Edge::Return);
    assert!(f.lost);
    assert!(f.slots.iter().all(|s| s.escapes & Kind::Lost as u8 != 0));
    // sp set from a parameter: a stack switch, at the block's start (the
    // hand-built block has no instruction marks).
    assert_eq!(f.switches, BTreeSet::from([0]));
}

#[test]
fn a_stack_switch_is_named_at_the_instruction_its_sp_came_from() {
    // A task switcher's resume: `push {r4-r11, lr}` (a store and sp
    // moved), `mov sp, r2`, `pop {r4-r11}`, which the IR folds into one
    // write of sp: r2 + 32, made at the `mov`.
    let mut b = B::default();
    b.op(Op::Insn(0x100));
    let sp = b.sp(-36);
    b.set(13, sp);
    b.op(Op::Insn(0x104));
    let r2 = b.get(2);
    b.op(Op::Insn(0x108));
    let k = b.k(32);
    let popped = b.add(r2, k);
    b.set(13, popped);
    // Arithmetic on the new sp after it is no second switch.
    b.op(Op::Insn(0x10c));
    let k = b.k(4);
    let more = b.add(popped, k);
    b.set(13, more);
    let f = one(b, Edge::Return);
    assert_eq!(f.switches, BTreeSet::from([0x104]));

    // A yield's `ldr sp, [r3]`, then its pop: at the load.
    let mut b = B::default();
    b.op(Op::Insn(0x200));
    let g = b.k(0x0300_4c94);
    let main = b.ld(g);
    b.op(Op::Insn(0x204));
    let k = b.k(36);
    let popped = b.add(main, k);
    b.set(13, popped);
    assert_eq!(one(b, Edge::Return).switches, BTreeSet::from([0x200]));
}

#[test]
fn sp_set_to_a_constant_is_a_fresh_stack() {
    // The SDK's SoftReset: `ldr r3, =0x03007ffa`, `subs r3, #250`, `mov
    // sp, r3`: a fresh stack, not a switch.
    let mut b = B::default();
    b.op(Op::Insn(0x300));
    let top = b.k(0x0300_7ffa);
    b.op(Op::Insn(0x304));
    let k = b.k(0xfa);
    let sp = b.op(Op::Bin(BinOp::Sub, top, k));
    b.op(Op::Insn(0x308));
    b.set(13, sp);
    let f = one(b, Edge::Return);
    assert!(f.switches.is_empty(), "{:?}", f.switches);
    assert_eq!(f.fresh, BTreeSet::from([0x300]));
}

#[test]
fn sp_from_the_frame_is_no_stack_switch() {
    // `sub sp, #16`, a frame pointer's `mov sp, r7` with r7 = sp + a run-time
    // amount (a variable-length array), and `add sp, #16`.
    let mut b = B::default();
    b.prologue();
    let sp = b.get(13);
    let n = b.get(0);
    let r7 = b.add(sp, n);
    b.set(7, r7);
    let r7 = b.get(7);
    b.set(13, r7);
    let up = b.sp(16);
    b.set(13, up);
    let f = one(b, Edge::Return);
    assert!(f.switches.is_empty(), "{:?}", f.switches);
    assert!(f.lost);

    // APCS's epilogue, `ldmdb r11, {r11, sp, lr}`, with r11 a copy of sp
    // the run lost the offset of (a conditional epilogue before it): the
    // sp loaded through it is a restore.
    let mut b = B::default();
    b.prologue();
    let sp = b.get(13);
    let n = b.get(0);
    let r11 = b.add(sp, n);
    let k = b.k(4);
    let slot = b.add(r11, k);
    let saved = b.ld(slot);
    b.set(13, saved);
    assert!(one(b, Edge::Return).switches.is_empty());
}

#[test]
fn two_paths_with_different_pointers_join_to_both() {
    // Block 1 puts sp-16 or sp-12 in r0 (two predecessors of block 3), and
    // block 3 passes it.
    let mut b1 = B::default();
    b1.prologue();
    let p = b1.sp(0);
    b1.set(0, p);
    let a = b1.sp(4);
    let x = b1.k(0);
    b1.st(a, x);
    let mut b2 = B::default();
    let p = b2.sp(4);
    b2.set(0, p);
    let b3 = B::default();
    let fs = frames_of(&vec![func(
        1,
        vec![
            (1, b1, Edge::Goto(vec![2, 3])),
            (2, b2, Edge::Goto(vec![3])),
            (
                3,
                b3,
                Edge::Call {
                    target: None,
                    ret: 4,
                },
            ),
        ],
    )]);
    let f = &fs[&1];
    assert_eq!(kinds(f, -16), vec![Kind::Call]);
    assert_eq!(kinds(f, -12), vec![Kind::Call]);
}

/// A caller that keeps words at -16 and -12 and calls 9, which passes on
/// the address of its stack argument at its sp + 4 (the caller's -12).
fn reaching_up() -> Fns {
    let mut b = B::default();
    b.prologue();
    let x = b.k(5);
    let a = b.sp(0);
    b.st(a, x);
    let a = b.sp(4);
    b.st(a, x);
    let caller = func(
        1,
        vec![(
            1,
            b,
            Edge::Call {
                target: Some(9),
                ret: 2,
            },
        )],
    );
    let mut c = B::default();
    let p = c.sp(4);
    c.set(0, p);
    let callee = func(
        9,
        vec![(
            9,
            c,
            Edge::Call {
                target: Some(10),
                ret: 11,
            },
        )],
    );
    vec![caller, callee]
}

#[test]
fn a_callee_passing_on_a_stack_arguments_address_reaches_up_into_the_frame() {
    let fs = frames_of(&reaching_up());
    // It reads nothing exactly, but from its sp + 4 up the object is of
    // unknown size: up to the saved registers.
    assert_eq!(fs[&9].args, 0);
    assert_eq!(kinds(&fs[&1], -12), vec![Kind::Args]);
    assert!(!at(&fs[&1], -16).escapes() && !at(&fs[&1], -8).escapes());
    assert!(fs[&1].flush.is_empty());
}

#[test]
fn before_a_callee_that_reaches_up_and_never_returns_the_locals_go_to_memory() {
    let fns = reaching_up();
    let fs = frames_9_never_returns(&fns);
    assert!(
        fs[&1].slots.iter().all(|s| !s.escapes()),
        "{:?}",
        fs[&1].slots
    );
    let exit = fns[0].1[0].1.len() - 1;
    assert_eq!(fs[&1].flush, BTreeSet::from([(1, exit)]));
}

/// `push {r4, lr}; sub sp, #8`, a word at sp (the entry's -16), then a
/// tail call to 9, which nothing here knows (a function of another
/// context), with sp at the entry's `-16 + back`.
fn tail_with_sp(back: i32) -> (Frame, usize) {
    let mut b = B::default();
    b.prologue();
    let a = b.sp(0);
    let x = b.get(0);
    b.st(a, x);
    if back != 0 {
        let sp = b.sp(back);
        b.set(13, sp);
    }
    let fns = vec![func(1, vec![(1, b, Edge::Tail(Some(9)))])];
    let exit = fns[0].1[0].1.len() - 1;
    (frames_of(&fns).remove(&1).unwrap(), exit)
}

#[test]
fn a_tail_call_with_the_frame_live_writes_the_locals_to_memory_first() {
    // m4a's SoundMain jumps into its IWRAM mixer with its frame still
    // below it; the mixer reads the frame and pops it.
    let (f, exit) = tail_with_sp(0);
    assert!(f.slots.iter().all(|s| !s.escapes()), "{:?}", f.slots);
    assert_eq!(f.flush, BTreeSet::from([(1, exit)]));
}

#[test]
fn a_call_returning_into_another_entry_writes_the_locals_to_memory_first() {
    // agb/native-entry-jump's ej_c: `push {r4, lr}`, a `bl` whose return
    // site is ej_e's entry, which pops ej_c's frame.
    let mut b = B::default();
    b.prologue();
    let a = b.sp(0);
    let x = b.get(0);
    b.st(a, x);
    let call = Edge::Call {
        target: Some(9),
        ret: 20,
    };
    let fns = vec![
        func(1, vec![(1, b, call.clone())]),
        func(20, vec![(20, B::default(), Edge::Return)]),
    ];
    let exit = fns[0].1[0].1.len() - 1;
    let f = frames_of(&fns).remove(&1).unwrap();
    assert!(f.slots.iter().all(|s| !s.escapes()), "{:?}", f.slots);
    assert_eq!(f.flush, BTreeSet::from([(1, exit)]));
    // A return site that is no function's entry (the callee never
    // returns) hands nothing on.
    let mut b = B::default();
    b.prologue();
    let fns = vec![func(1, vec![(1, b, call)])];
    assert!(frames_of(&fns)[&1].flush.is_empty());
}

#[test]
fn a_tail_call_after_the_epilogue_writes_nothing() {
    let (f, _) = tail_with_sp(16);
    assert!(f.flush.is_empty(), "{:?}", f.flush);
}

#[test]
fn locals_are_the_frames_own_slots_that_dont_escape() {
    // Words at -16 and -12, a byte at -20 and a halfword at -18 (one slot
    // of bytes, as they don't overlap: two), a word read at the entry sp
    // (the caller's), and a word stored at -30 (unaligned).
    let mut b = B::default();
    b.prologue();
    let x = b.k(5);
    let w0 = b.sp(0);
    let st0 = b.st(w0, x).index();
    let w4 = b.sp(4);
    b.st(w4, x);
    let by = b.sp(-4);
    let stb = b
        .op(Op::Store {
            width: Width::Byte,
            addr: by,
            value: x,
        })
        .index();
    let h = b.sp(-2);
    let ldh = b
        .op(Op::Load {
            width: Width::Half,
            addr: h,
        })
        .index();
    let up = b.sp(16);
    let ldu = b.ld(up).index();
    let odd = b.sp(-14);
    b.st(odd, x);
    let f = one(b, Edge::Return);
    let locals = f.locals(&[]);
    let at_lo = |lo: i32| locals.iter().find(|l| l.lo == lo).copied();
    assert_eq!(
        at_lo(-16),
        Some(Local {
            lo: -16,
            len: 4,
            word: true,
            lent: false,
        })
    );
    assert!(at_lo(-12).is_some_and(|l| l.word));
    assert!(at_lo(-20).is_some_and(|l| !l.word && l.len == 1));
    assert!(at_lo(-18).is_some_and(|l| !l.word && l.len == 2));
    // The saved registers' slots are the function's own too.
    assert!(at_lo(-8).is_some() && at_lo(-4).is_some());
    assert!(at_lo(0).is_none() && at_lo(-30).is_none());
    assert_eq!(
        f.local_at(&locals, 1, st0).map(|(l, d, n)| (l.lo, d, n)),
        Some((-16, 0, 4))
    );
    assert_eq!(
        f.local_at(&locals, 1, stb).map(|(l, d, n)| (l.lo, d, n)),
        Some((-20, 0, 1))
    );
    assert_eq!(
        f.local_at(&locals, 1, ldh).map(|(l, d, n)| (l.lo, d, n)),
        Some((-18, 0, 2))
    );
    assert_eq!(f.local_at(&locals, 1, ldu), None);
    assert!(f.in_callers(1, ldu) && !f.in_callers(1, st0));
    assert_eq!(
        Local {
            lo: -16,
            len: 4,
            word: true,
            lent: false,
        }
        .name(),
        "l16"
    );
}

/// One function whose block `b` ends in an indirect call at 0x100, its
/// frame with `named` the holes file's named sites.
fn one_named(b: B, named: &BTreeSet<u32>) -> Frame {
    let mut b = b;
    b.op(Op::Insn(0x100));
    b.exit();
    let edge = Edge::Call {
        target: None,
        ret: 2,
    };
    let fs = vec![(
        1,
        BTreeMap::from([(
            1,
            FBlock {
                insts: &b.insts,
                edges: BTreeMap::from([(b.insts.len() - 1, edge)]),
            },
        )]),
    )];
    let sums = Summaries::default();
    let env = FromSummaries {
        sums: &sums,
        taken: BTreeSet::new(),
        named,
        vars: &Vars::new(),
    };
    frames(&fs, &env).remove(&1).unwrap()
}

#[test]
fn a_stack_address_in_r8_escapes_at_a_named_pointer_call_only() {
    let make = || {
        let mut b = B::default();
        b.prologue();
        let p = b.sp(0);
        b.set(8, p);
        b
    };
    // A pointer call the holes file names passes the callee r4-r11.
    let f = one_named(make(), &BTreeSet::from([0x100]));
    assert_eq!(kinds(&f, -16), vec![Kind::Call]);
    // Any other passes r0-r3 only: nothing escapes.
    let f = one_named(make(), &BTreeSet::new());
    assert!(f.slots.iter().all(|s| !s.escapes()), "{:?}", f.slots);
}

/// [`stores`] over `fns` (their frames from [`frames`]): a store to a
/// constant in `0x04xxxxxx` is I/O's.
fn stores_of(fns: &Fns) -> BTreeMap<u32, u16> {
    let fs: Vec<(u32, BTreeMap<u32, FBlock>)> = fns
        .iter()
        .map(|(e, bs)| {
            let m = bs
                .iter()
                .map(|(k, insts, edge)| {
                    (
                        *k,
                        FBlock {
                            insts,
                            edges: BTreeMap::from([(insts.len() - 1, edge.clone())]),
                        },
                    )
                })
                .collect();
            (*e, m)
        })
        .collect();
    let frames = frames(&fs, &AllFour);
    let io = |insts: &[Inst], a: ValueId, _: u32| matches!(insts[a.index()].op, Op::Const(c) if c >> 24 == 4);
    let sfs: Vec<StoreFn> = fs
        .iter()
        .map(|(e, b)| StoreFn {
            entry: *e,
            blocks: b,
            frame: frames.get(e),
            io: &io,
        })
        .collect();
    stores(&sfs, &|_| None)
}

/// A caller (function 1) passing a pointer to its local in `reg` to
/// `callee` (function 9, or one not lifted), then running `after` on the
/// call's return; and function 9, from `body`.
fn lend(reg: u8, callee: u32, body: impl FnOnce(&mut B), after: impl FnOnce(&mut B)) -> Fns {
    let mut b = B::default();
    b.prologue();
    let p = b.sp(0);
    b.set(reg, p);
    let mut r = B::default();
    after(&mut r);
    let mut c = B::default();
    body(&mut c);
    vec![
        func(
            1,
            vec![
                (
                    1,
                    b,
                    Edge::Call {
                        target: Some(callee),
                        ret: 2,
                    },
                ),
                (2, r, Edge::Return),
            ],
        ),
        func(9, vec![(9, c, Edge::Return)]),
    ]
}

/// Stores `v` to the global at 0x03000100.
fn to_global(b: &mut B, v: ValueId) {
    let g = b.k(0x0300_0100);
    b.st(g, v);
}

#[test]
fn a_frame_lent_to_a_callee_that_writes_through_it_isnt_stored() {
    let fns = lend(
        0,
        9,
        |c| {
            let p = c.get(0);
            let x = c.k(7);
            c.st(p, x);
        },
        |_| {},
    );
    let s = stores_of(&fns);
    assert_eq!(s[&9], 0);
    assert_eq!(s[&1] & SP, 0, "{s:x?}");
    // The frame escapes all the same: the callee writes its bytes.
    assert!(frames_of(&fns)[&1].escaping() > 0);
}

#[test]
fn a_frame_lent_to_a_callee_that_stores_the_pointer_is_stored() {
    let fns = lend(
        0,
        9,
        |c| {
            let p = c.get(0);
            to_global(c, p);
        },
        |_| {},
    );
    let s = stores_of(&fns);
    assert_eq!(s[&9], 1);
    assert_ne!(s[&1] & SP, 0, "{s:x?}");
}

#[test]
fn a_pointer_handed_back_is_stored_only_if_the_caller_stores_it() {
    // memcpy's destination, returned in r0.
    let back = |c: &mut B| {
        let p = c.get(0);
        c.set(0, p);
    };
    let s = stores_of(&lend(0, 9, back, |_| {}));
    assert_eq!(s[&1] & SP, 0, "{s:x?}");
    let s = stores_of(&lend(0, 9, back, |r| {
        let v = r.get(0);
        to_global(r, v);
    }));
    assert_ne!(s[&1] & SP, 0, "{s:x?}");
}

#[test]
fn a_call_to_code_not_lifted_takes_r0_to_r3_alone() {
    // Not lifted: what it gets may be stored, r0-r3 only (all a call
    // passes); and it may hand back what it got.
    let s = stores_of(&lend(0, 77, |_| {}, |_| {}));
    assert_ne!(s[&1] & SP, 0, "{s:x?}");
    let s = stores_of(&lend(7, 77, |_| {}, |_| {}));
    assert_eq!(s[&1] & SP, 0, "{s:x?}");
}

#[test]
fn a_stack_address_stored_to_io_alone_isnt_stored() {
    // A DMA's source: the native check doesn't compare it.
    let mut b = B::default();
    b.prologue();
    let p = b.sp(0);
    let dma = b.k(0x0400_00D4);
    b.st(dma, p);
    let s = stores_of(&vec![func(1, vec![(1, b, Edge::Return)])]);
    assert_eq!(s[&1] & SP, 0, "{s:x?}");
    let mut b = B::default();
    b.prologue();
    let p = b.sp(0);
    to_global(&mut b, p);
    let s = stores_of(&vec![func(1, vec![(1, b, Edge::Return)])]);
    assert_ne!(s[&1] & SP, 0, "{s:x?}");
}

#[test]
fn a_spill_slot_reused_holds_only_what_was_last_stored() {
    // A pointer to a local spilled to a slot, then a number over it, then
    // the slot stored to a global: the number goes, not the pointer.
    let mut b = B::default();
    b.prologue();
    let slot = b.sp(4);
    let p = b.sp(0);
    b.st(slot, p);
    let slot = b.sp(4);
    let n = b.k(5);
    b.st(slot, n);
    let slot = b.sp(4);
    let v = b.ld(slot);
    to_global(&mut b, v);
    let s = stores_of(&vec![func(1, vec![(1, b, Edge::Return)])]);
    assert_eq!(s[&1] & SP, 0, "{s:x?}");
}

/// Every function takes the same argument registers, takes
/// none of r4-r11, and no caller reads a result.
struct LendRegs(u8);

impl lend::LendEnv for LendRegs {
    fn params(&self, _: u32) -> (u8, bool) {
        (self.0, true)
    }
    fn takes(&self, _: u32) -> u16 {
        0
    }
    fn read_after(&self, _: u32) -> u8 {
        0
    }
    fn taken(&self, _: u32) -> bool {
        false
    }
}

fn lends_of(fns: &Fns) -> lend::Lends {
    lends_with_regs(fns, 1)
}

fn lends_with_regs(fns: &Fns, mask: u8) -> lend::Lends {
    let fs: Vec<(u32, BTreeMap<u32, FBlock>)> = fns
        .iter()
        .map(|(e, bs)| {
            let m = bs
                .iter()
                .map(|(k, insts, edge)| {
                    (
                        *k,
                        FBlock {
                            insts,
                            edges: BTreeMap::from([(insts.len() - 1, edge.clone())]),
                        },
                    )
                })
                .collect();
            (*e, m)
        })
        .collect();
    let (stack, frames) = frames_params(fns);
    lend::lends(&fs, &frames, &stack, &LendRegs(mask))
}

/// Function 1 writes its local at -16, passes its address in r0 to `2`,
/// then reads the word at -12; `callee` is function 2's one block.
fn lender(callee: B) -> Fns {
    let mut a = B::default();
    a.prologue();
    let l = a.sp(0);
    let five = a.k(5);
    a.st(l, five);
    a.set(0, l);
    let mut b = B::default();
    let l = b.sp(4);
    b.ld(l);
    vec![
        func(
            1,
            vec![
                (
                    1,
                    a,
                    Edge::Call {
                        target: Some(2),
                        ret: 3,
                    },
                ),
                (3, b, Edge::Return),
            ],
        ),
        func(2, vec![(2, callee, Edge::Return)]),
    ]
}

#[test]
fn a_slot_passed_to_a_borrowing_callee_is_lent() {
    // The callee reads and writes through r0 + 4.
    let mut c = B::default();
    let p = c.get(0);
    let four = c.k(4);
    let q = c.add(p, four);
    let x = c.ld(q);
    c.st(q, x);
    let l = lends_of(&lender(c));
    assert_eq!(l.borrowed, BTreeMap::from([(2, 1)]));
    // It reaches bytes 4..8 of what it was passed: the slot at -12 is
    // lent; the one at -16, which the frame took to escape with it (an
    // object runs up to the saved r4 at -8), is reached by nothing.
    assert_eq!(l.lent, BTreeMap::from([(1, BTreeSet::from([-12]))]));
    // One object, the bytes reached; the call lends it from -16.
    assert_eq!(l.objects, BTreeMap::from([(1, vec![(-12, -8)])]));
    let passes: Vec<_> = l.lent_passes[&1].values().cloned().collect();
    assert_eq!(passes, vec![vec![(0, -16)]]);
}

#[test]
fn a_pointer_forwarded_as_a_stack_parameter_cannot_be_borrowed() {
    for overwrite in [None, Some(true), Some(false)] {
        let mut b = B::default();
        b.prologue();
        let p = b.get(0);
        b.ld(p);
        let arg = b.sp(0);
        b.st(arg, p);
        let zero = b.k(0);
        b.set(0, zero);
        if let Some(guarded) = overwrite {
            let guard = b.get(1);
            let i = b.st(arg, zero);
            if guarded {
                b.insts[i.index()].guard = Some(guard);
            }
        }
        let mut c = B::default();
        let a = c.sp(0);
        let ptr = c.ld(a);
        c.ld(ptr);
        let mut fns = lender(B::default());
        fns[1] = func(
            2,
            vec![
                (
                    2,
                    b,
                    Edge::Call {
                        target: Some(9),
                        ret: 4,
                    },
                ),
                (4, B::default(), Edge::Return),
            ],
        );
        fns.push(func(9, vec![(9, c, Edge::Return)]));
        assert_eq!(frames_params(&fns).0[&9], vec![(0, 4)]);
        let l = lends_of(&fns);
        // Only an unconditional overwrite makes this a private spill.
        assert_eq!(l.borrowed.contains_key(&2), overwrite == Some(false));
        assert_eq!(l.lent.contains_key(&1), overwrite == Some(false));
    }
}

#[test]
fn a_tail_call_borrows_nothing() {
    // The callee reads through r0, but function 1 reaches it by a tail
    // call: its registers come by `Regs`, which can't hold a host local.
    let mut c = B::default();
    let p = c.get(0);
    c.ld(p);
    let mut fns = lender(c);
    fns[0].1[0].2 = Edge::Tail(Some(2));
    fns[0].1.truncate(1);
    let l = lends_of(&fns);
    assert!(l.borrowed.is_empty());
    assert!(l.lent.is_empty());
}

#[test]
fn a_borrower_passing_its_pointer_on_is_a_pass() {
    // Function 2 passes r0 + 4 on to function 3, which reads it.
    let mut c = B::default();
    let p = c.get(0);
    let four = c.k(4);
    let q = c.add(p, four);
    c.set(0, q);
    let mut d = B::default();
    let p = d.get(0);
    d.ld(p);
    let mut fns = lender(B::default());
    fns[1] = func(
        2,
        vec![
            (
                2,
                c,
                Edge::Call {
                    target: Some(3),
                    ret: 4,
                },
            ),
            (4, B::default(), Edge::Return),
        ],
    );
    fns.push(func(3, vec![(3, d, Edge::Return)]));
    let l = lends_of(&fns);
    assert_eq!(l.borrowed, BTreeMap::from([(2, 1), (3, 1)]));
    assert!(l.mixed.is_empty());
    let passes: Vec<_> = l.passes[&2].values().cloned().collect();
    assert_eq!(passes, vec![vec![(0, 0, 4)]]);
    // It reaches bytes 4..8 from -16: the slot at -12.
    assert_eq!(l.objects, BTreeMap::from([(1, vec![(-12, -8)])]));
}

/// A callee whose load through r0 is guarded by `test` of what `of`
/// makes from r0 (`cmp r0, #0; bne`'s Z): whether it borrows r0.
fn borrows_under(of: impl FnOnce(&mut B, ValueId) -> ValueId, test: fn(ValueId) -> Op) -> bool {
    let mut c = B::default();
    let p = c.get(0);
    let x = of(&mut c, p);
    let z = c.op(test(x));
    c.insts.push(Inst {
        op: Op::Load {
            width: Width::Word,
            addr: p,
        },
        guard: Some(z),
    });
    lends_of(&lender(c)).borrowed.contains_key(&2)
}

#[test]
fn a_null_check_of_a_borrowed_pointer_keeps_it_borrowed() {
    // native/lift-lend-wider: a frame address is never 0 or negative.
    assert!(borrows_under(|_, p| p, Op::IsZero));
    assert!(borrows_under(|_, p| p, |p| Op::TestBit { v: p, n: 31 }));
    // `cmp r0, #0`'s carry and overflow: r0 + !0 + 1.
    let cmp = |b: &mut B, p| {
        let m = b.k(!0);
        let one = b.op(Op::Bit(true));
        b.op(Op::AdcCarry { a: p, b: m, c: one })
    };
    assert!(borrows_under(cmp, Op::BNot));
    // A test of anything else made from it is a use.
    assert!(!borrows_under(
        |b, p| {
            let four = b.k(4);
            b.add(p, four)
        },
        Op::IsZero
    ));
    assert!(!borrows_under(|_, p| p, |p| Op::TestBit { v: p, n: 3 }));
}

#[test]
fn an_access_at_an_index_reaches_to_the_saved_registers() {
    // The callee stores through r0 + a global's value: `p[gI] = 5`.
    let mut c = B::default();
    let p = c.get(0);
    let g = c.k(0x0300_0000);
    let i = c.ld(g);
    let q = c.add(p, i);
    let five = c.k(5);
    // An arbitrary byte index is safe for a byte, not a word.
    c.st(q, five);
    assert!(
        lends_of(&lender(B {
            insts: c.insts.clone()
        }))
        .lent
        .is_empty()
    );
    c.insts.pop();
    c.op(Op::Store {
        width: Width::Byte,
        addr: q,
        value: five,
    });
    let l = lends_of(&lender(c));
    assert_eq!(l.borrowed, BTreeMap::from([(2, 1)]));
    assert_eq!(l.index[&2].values().copied().collect::<Vec<_>>(), vec![i.0]);
    // Its object runs from the address lent, -16, to the saved r4 at -8:
    // the `Lent` checks the index against that.
    assert_eq!(l.lent, BTreeMap::from([(1, BTreeSet::from([-16, -12]))]));
    assert_eq!(l.objects, BTreeMap::from([(1, vec![(-16, -8)])]));
}

#[test]
fn an_index_made_from_the_pointer_is_a_use() {
    let mut c = B::default();
    let p = c.get(0);
    let three = c.k(3);
    let i = c.op(Op::Bin(BinOp::Xor, p, three));
    let q = c.add(p, i);
    c.ld(q);
    assert!(lends_of(&lender(c)).borrowed.is_empty());
}

#[test]
fn a_callee_storing_its_pointer_borrows_nothing() {
    // `*(0x03000000) = r0`: the address reaches RAM.
    let mut c = B::default();
    let p = c.get(0);
    let g = c.k(0x0300_0000);
    c.st(g, p);
    let l = lends_of(&lender(c));
    assert!(l.borrowed.is_empty());
    assert!(l.lent.is_empty());
}

#[test]
fn a_mixed_callee_borrows_only_the_local_and_cannot_keep_it() {
    for escape in [false, true] {
        let mut c = B::default();
        let p = c.get(0);
        let x = c.ld(p);
        c.st(p, x);
        if escape {
            let g = c.k(0x0300_0004);
            c.st(g, p);
        }
        let mut fns = lender(c);
        // Function 4 passes a global's address to 2.
        let mut d = B::default();
        let g = d.k(0x0300_0000);
        d.set(0, g);
        fns.push(func(
            4,
            vec![
                (
                    4,
                    d,
                    Edge::Call {
                        target: Some(2),
                        ret: 5,
                    },
                ),
                (5, B::default(), Edge::Return),
            ],
        ));
        let l = lends_of(&fns);
        if !escape {
            assert_eq!(l.borrowed, BTreeMap::from([(2, 1)]));
            assert_eq!(l.objects, BTreeMap::from([(1, vec![(-16, -12)])]));
            assert!(!l.lent_passes.contains_key(&4));
            assert_eq!(l.through[&2].len(), 2);
            assert!(l.mixed.contains(&(2, 0)));
            continue;
        }
        assert!(l.borrowed.is_empty());
        assert!(l.lent.is_empty());
    }
}
/// `native/lift-stack-typed-locals`: function 1 lends its frame from -16
/// (sp after the prologue, slot 0) in r0 to function 2, then loads the
/// word at -12; function 2 loads and stores the word at r0 + 4, or
/// passes r0 plus `on` on to function 3, which does.
fn typed_lender(on: Option<u32>) -> Fns {
    let mut a = B::default();
    a.prologue();
    let l = a.sp(0);
    a.set(0, l);
    let mut b = B::default();
    let l = b.sp(4);
    b.ld(l);
    let access = |c: &mut B, k: u32| {
        let p = c.get(0);
        let four = c.k(4 - k);
        let q = c.add(p, four);
        let x = c.ld(q);
        c.st(q, x);
    };
    let mut fns = vec![func(
        1,
        vec![
            (
                1,
                a,
                Edge::Call {
                    target: Some(2),
                    ret: 3,
                },
            ),
            (3, b, Edge::Return),
        ],
    )];
    match on {
        None => {
            let mut c = B::default();
            access(&mut c, 0);
            fns.push(func(2, vec![(2, c, Edge::Return)]));
        }
        Some(k) => {
            let mut c = B::default();
            let p = c.get(0);
            let kk = c.k(k);
            let q = c.add(p, kk);
            c.set(0, q);
            fns.push(func(
                2,
                vec![
                    (
                        2,
                        c,
                        Edge::Call {
                            target: Some(3),
                            ret: 4,
                        },
                    ),
                    (4, B::default(), Edge::Return),
                ],
            ));
            let mut d = B::default();
            access(&mut d, k);
            fns.push(func(3, vec![(3, d, Edge::Return)]));
        }
    }
    fns
}

/// The names: function 1's `p`, a `struct P` at slot 0, whose field at 4
/// is `b_ty`.
fn typed_maps(b_ty: &str) -> crate::native::fields::Maps {
    let text = format!(
        r#"
[map]
rom_sha1 = "0000000000000000000000000000000000000000"
source = "test"
format = 1

[functions]
0x00000001 = {{ name = "Lender", size = 16 }}

[locals]
0x00000001 = [
  {{ name = "p", slot = 0, from = 0x00000000, to = 0x00000100, type = "struct P" }},
]

[types."struct P"]
kind = "struct"
size = 8
fields = [
  {{ name = "a", off = 0, size = 4, type = "u32" }},
  {{ name = "b", off = 4, size = 4, type = "{b_ty}" }},
]
"#
    );
    let m =
        crate::names::SourceMap::from_texts("0000000000000000000000000000000000000000", &[&text])
            .unwrap();
    crate::native::fields::Maps {
        types: m.typed.clone(),
        locals: m.locals.clone(),
    }
}

fn typed_of(fns: &Fns, b_ty: &str) -> crate::native::lent_types::LentTypes {
    let l = lends_of(fns);
    let maps = typed_maps(b_ty);
    let bases = BTreeMap::from([(1, -16)]);
    crate::native::lent_types::of_lends(&l, &frames_of(fns), &bases, Some(&maps))
}

#[test]
fn a_lent_local_takes_its_variables_type_where_every_access_fits() {
    let fns = typed_lender(None);
    let t = typed_of(&fns, "u32");
    assert_eq!(t.untyped, 0);
    let x = &t.objects[&1][&-16];
    assert_eq!((x.var.as_str(), x.c.as_str()), ("p", "struct P"));
    assert_eq!(t.params.keys().copied().collect::<Vec<_>>(), vec![(2, 0)]);
    // As Frame::locals takes it: the variable's bytes, not the object's.
    assert_eq!(
        t.spans(&lends_of(&fns), 1, Some(&typed_maps("u32").types)),
        vec![(-16, -8)]
    );
}

#[test]
fn a_lent_local_an_access_doesnt_fit_stays_bytes() {
    // Field b is two halfwords: the word accesses at 4 are no one field.
    let t = typed_of(&typed_lender(None), "u16 [2]");
    assert_eq!(t.untyped, 1);
    assert!(t.objects.is_empty() && t.params.is_empty());
}

#[test]
fn a_typed_lent_local_passes_on_as_what_its_pointer_points_at() {
    let t = typed_of(&typed_lender(Some(0)), "u32");
    assert_eq!(t.untyped, 0);
    assert_eq!(
        t.params.keys().copied().collect::<Vec<_>>(),
        vec![(2, 0), (3, 0)]
    );
    // Passed on 4 bytes in, the pointer is to field b, a u32.
    let t = typed_of(&typed_lender(Some(4)), "u32");
    assert_eq!(t.untyped, 0);
    assert_eq!(t.params[&(3, 0)], crate::types::Ty::U32);
    // Passed on 2 bytes in, it points into field a, at no object: bytes.
    let t = typed_of(&typed_lender(Some(2)), "u32");
    assert_eq!(t.untyped, 1);
    assert!(t.params.is_empty());
}

#[test]
fn a_misaligned_word_store_cannot_borrow_even_through_a_forwarder() {
    for (forward, offset, ok) in [(0, 1, false), (1, 0, false), (1, 3, true)] {
        let mut c = B::default();
        let p = c.get(0);
        let k = c.k(forward);
        let q = c.add(p, k);
        c.set(0, q);
        let mut d = B::default();
        let p = d.get(0);
        let k = d.k(offset);
        let q = d.add(p, k);
        let value = d.k(7);
        d.st(q, value);
        let mut fns = lender(B::default());
        fns[1] = func(
            2,
            vec![
                (
                    2,
                    c,
                    Edge::Call {
                        target: Some(3),
                        ret: 4,
                    },
                ),
                (4, B::default(), Edge::Return),
            ],
        );
        fns.push(func(3, vec![(3, d, Edge::Return)]));
        let mut global = B::default();
        let g = global.k(0x0300_0000);
        global.set(0, g);
        fns.push(func(
            5,
            vec![
                (
                    5,
                    global,
                    Edge::Call {
                        target: Some(2),
                        ret: 6,
                    },
                ),
                (6, B::default(), Edge::Return),
            ],
        ));
        let l = lends_of(&fns);
        assert_eq!(l.lent.contains_key(&1), ok);
    }
}

#[test]
fn recursive_forwarding_needs_a_local_caller() {
    let mut c = B::default();
    let p = c.get(0);
    c.ld(p);
    let mut fns = lender(B::default());
    fns[1] = func(
        2,
        vec![
            (
                2,
                c,
                Edge::Call {
                    target: Some(2),
                    ret: 4,
                },
            ),
            (4, B::default(), Edge::Return),
        ],
    );
    assert_eq!(lends_of(&fns).borrowed.get(&2), Some(&1));
    fns.remove(0);
    assert!(lends_of(&fns).borrowed.is_empty());
}

/// Call helper 2 from a frame and with globals in r0 and r1.
fn mixed_callers(a: B, b: B) -> Fns {
    let mut g = B::default();
    for r in 0..2 {
        let addr = g.k(0x0300_0000 + u32::from(r) * 4);
        g.set(r, addr);
    }
    let caller = |entry, block| {
        func(
            entry,
            vec![
                (
                    entry,
                    block,
                    Edge::Call {
                        target: Some(2),
                        ret: entry + 2,
                    },
                ),
                (entry + 2, B::default(), Edge::Return),
            ],
        )
    };
    vec![
        caller(1, a),
        func(2, vec![(2, b, Edge::Return)]),
        caller(4, g),
    ]
}

#[test]
fn unaligned_caller_store_overlaps_the_lent_byte() {
    for offset in [1, 5] {
        let mut a = B::default();
        let sp = a.sp(-16);
        a.set(13, sp);
        let byte = a.sp(8);
        let zero = a.k(0);
        a.op(Op::Store {
            width: Width::Byte,
            addr: byte,
            value: zero,
        });
        let word = a.sp(8 + offset);
        let one = a.k(1);
        a.st(word, one);
        a.set(0, byte);
        let mut b = B::default();
        let addr = b.get(0);
        b.op(Op::Load {
            width: Width::Byte,
            addr,
        });
        let l = lends_of(&mixed_callers(a, b));
        assert_eq!(l.lent.contains_key(&1), offset == 5);
    }
}

#[test]
fn a_guarded_global_overwrite_can_reload_the_spilled_parameter() {
    for guarded in [false, true] {
        let mut a = B::default();
        a.prologue();
        let local = a.sp(0);
        a.set(0, local);
        let mut b = B::default();
        b.prologue();
        let p = b.get(0);
        let value = b.ld(p);
        let slot = b.sp(0);
        b.st(slot, p);
        let guard = b.get(1);
        let global = b.k(0x0300_0010);
        let store = b.st(slot, global);
        if guarded {
            b.insts[store.index()].guard = Some(guard);
        }
        let ptr = b.ld(slot);
        b.st(ptr, value);
        let l = lends_of(&mixed_callers(a, b));
        assert_eq!(l.borrowed.contains_key(&2), !guarded);
    }
}

#[test]
fn a_field_written_only_by_the_callee_has_backing_storage() {
    let mut a = B::default();
    a.prologue();
    let local = a.sp(0);
    let zero = a.k(0);
    a.st(local, zero);
    a.set(0, local);
    let mut b = B::default();
    let p = b.get(0);
    let four = b.k(4);
    let field = b.add(p, four);
    b.st(field, four);
    let l = lends_of(&mixed_callers(a, b));
    assert_eq!(l.objects[&1], vec![(-12, -8)]);
    assert_eq!(l.lent_passes[&1].values().next().unwrap(), &[(0, -16)]);
}

#[test]
fn rounded_guest_store_keeps_the_preceding_byte_in_memory() {
    // A word store at -7 also writes -8. At -3 it cannot touch -8.
    for (offset, escape, backward, can_lend) in [
        (1, false, false, false),
        (1, true, false, false),
        (5, false, false, true),
        (5, true, false, true),
        (1, true, true, false),
        (5, true, true, true),
    ] {
        let mut a = B::default();
        let sp = a.sp(-8);
        a.set(13, sp);
        let byte = a.sp(0);
        let word = a.sp(offset);
        let zero = a.k(0);
        for addr in [byte, word] {
            a.op(Op::Store {
                width: Width::Byte,
                addr,
                value: zero,
            });
        }
        a.set(0, byte);
        a.set(1, word);
        let mut b = B::default();
        let p = b.get(1);
        let one = b.k(1);
        if backward {
            let addr = b.op(Op::Bin(BinOp::Sub, p, one));
            b.op(Op::Store {
                width: Width::Byte,
                addr,
                value: one,
            });
        } else {
            b.st(p, one);
        }
        if escape {
            let global = b.k(0x0300_0010);
            b.st(global, p);
        }
        let addr = b.get(0);
        b.op(Op::Load {
            width: Width::Byte,
            addr,
        });
        let fns = mixed_callers(a, b);
        let l = lends_with_regs(&fns, 3);
        assert_eq!(l.lent.get(&1).is_some_and(|s| s.contains(&-8)), can_lend);
        assert_eq!(l.borrowed.get(&2).copied().unwrap_or(0), u8::from(can_lend));
    }
}

#[test]
fn a_signed_index_at_an_array_midpoint_can_reach_the_previous_word() {
    for masked in [false, true] {
        let mut a = B::default();
        a.prologue();
        let start = a.sp(0);
        let mid = a.sp(4);
        let zero = a.k(0);
        a.st(start, zero);
        a.st(mid, zero);
        a.set(0, mid);
        let mut g = B::default();
        let global_mid = g.k(0x0300_0004);
        g.set(0, global_mid);
        let mut b = B::default();
        let p = b.get(0);
        let global = b.k(0x0300_0010);
        let mut index = b.ld(global);
        if masked {
            let mask = b.k(3);
            index = b.op(Op::Bin(BinOp::And, index, mask));
        }
        let addr = b.add(p, index);
        let value = b.k(5);
        b.op(Op::Store {
            width: Width::Byte,
            addr,
            value,
        });
        let caller = |entry, block| {
            func(
                entry,
                vec![
                    (
                        entry,
                        block,
                        Edge::Call {
                            target: Some(2),
                            ret: entry + 2,
                        },
                    ),
                    (entry + 2, B::default(), Edge::Return),
                ],
            )
        };
        let l = lends_of(&vec![
            caller(1, a),
            func(2, vec![(2, b, Edge::Return)]),
            caller(4, g),
        ]);
        if masked {
            assert!(l.mixed.contains(&(2, 0)));
            assert_eq!(l.objects[&1], vec![(-12, -8)]);
        } else {
            assert!(l.borrowed.is_empty());
            assert!(l.guest_slots[&1].contains(&-16));
        }
    }
}

#[test]
fn a_guest_store_aliases_a_field_with_no_caller_slot() {
    for offset in [0, 8] {
        let mut a = B::default();
        let sp = a.sp(-16);
        a.set(13, sp);
        let q = a.sp(4);
        a.set(0, sp);
        a.set(1, q);
        let mut b = B::default();
        let q = b.get(1);
        let five = b.k(5);
        let addr = b.add(q, five);
        b.st(addr, five);
        let p = b.get(0);
        let k = b.k(offset);
        let field = b.add(p, k);
        b.ld(field);
        let l = lends_with_regs(&mixed_callers(a, b), 3);
        assert_eq!(l.objects.contains_key(&1), offset == 0);
    }
}

#[test]
fn a_variable_subtraction_can_store_before_the_guest_argument() {
    let mut a = B::default();
    a.prologue();
    let p = a.sp(0);
    let q = a.sp(4);
    let zero = a.k(0);
    a.st(p, zero);
    a.set(0, p);
    a.set(1, q);
    let mut b = B::default();
    let q = b.get(1);
    let global = b.k(0x0300_0010);
    let index = b.ld(global);
    let addr = b.op(Op::Bin(BinOp::Sub, q, index));
    b.op(Op::Store {
        width: Width::Byte,
        addr,
        value: index,
    });
    let addr = b.get(0);
    b.op(Op::Load {
        width: Width::Byte,
        addr,
    });
    let l = lends_with_regs(&mixed_callers(a, b), 3);
    assert!(l.guest_slots[&1].contains(&-16));
    assert!(l.borrowed.is_empty());
}

#[test]
fn partial_spill_reloads_expose_pointer_bits_until_overwritten() {
    for (width, offset, overwrite) in [
        (Width::Half, 0, false),
        (Width::Byte, 3, false),
        (Width::Half, 2, true),
    ] {
        let mut a = B::default();
        a.prologue();
        let local = a.sp(0);
        a.set(0, local);
        let mut b = B::default();
        b.prologue();
        let p = b.get(0);
        b.ld(p);
        let slot = b.sp(0);
        b.st(slot, p);
        let global = b.k(0x0300_0010);
        if overwrite {
            b.st(slot, global);
        }
        let addr = b.sp(offset);
        let bits = b.op(Op::Load { width, addr });
        b.st(global, bits);
        let l = lends_of(&mixed_callers(a, b));
        assert_eq!(l.borrowed.contains_key(&2), overwrite);
    }
}

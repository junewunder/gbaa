//! Native control flow on the checked CFG tree. Keep the planner's blocks,
//! switches (one exit with several edges), conditional exits and scopes.
//! A loop body has a continuation of its own, distinct from the merge
//! after the loop. Only a final exit inherits it, including through an
//! inline successor. In particular a guard, or a scope with more code
//! following it, cannot silently drop a jump.
//!
//! The edge contains only the transfer. Its effects (including a wait,
//! banking sp and spinning) remain with the exit in the block printer.

use crate::plan::{Edge, How, Node};

/// A loop being lowered. Rust requires a name to break across another
/// loop or a labelled block. Count even potentially labelled scopes, as
/// the printer may only discover later that a join can be elided.
pub(super) struct Loop {
    pub label: usize,
    pub after: Option<usize>,
    pub depth: usize,
    pub named: bool,
    pub ends: Vec<usize>,
}

pub(super) fn jump(stack: &mut [Loop], depth: usize, target: usize, back: bool) -> String {
    let nearest = stack
        .last()
        .is_some_and(|l| l.label == target && l.depth == depth);
    let verb = if back { "continue" } else { "break" };
    if nearest {
        return format!("{verb};");
    }
    let l = stack.iter_mut().rev().find(|l| l.label == target).unwrap();
    l.named = true;
    format!("{verb} 'l{target};")
}

/// In the native copy of the plan, falling off this sequence begins
/// the next iteration. A dispatch region has its own continuation.
pub(super) fn round_end(body: &mut [Node], header: usize, ends: &mut Vec<usize>) {
    let Some(Node::Block { node, exits }) = body.last_mut() else {
        return;
    };
    ends.push(*node);
    let Some(last) = exits.last_mut() else { return };
    for Edge { how, .. } in &mut last.edges {
        match how {
            How::Continue(l) if *l == header => *how = How::Next,
            How::Inline(s) => round_end(s, header, ends),
            _ => {}
        }
    }
}

/// A bottom test branches back on success and breaks on failure.
/// Only the failed test executes the rest of the block, which leaves
/// the loop. The successful edge's effects can therefore follow that
/// guard. Neither exit can be a switch or a call.
pub(super) fn latch(
    scope: &Loop,
    node: usize,
    outs: &[crate::plan::Out],
    xs: &[crate::func::ExitInfo],
) -> Option<usize> {
    use crate::func::Plan;
    let [.., test, done] = outs else { return None };
    let [.., x, y] = xs else { return None };
    let [edge] = &test.edges[..] else { return None };
    let [end] = &done.edges[..] else { return None };
    (edge.how == How::Continue(scope.label)
        && matches!(end.how, How::Break(l) if Some(l) == scope.after)
        && matches!(x.plan, Plan::Static(_))
        && matches!(y.plan, Plan::Static(_))
        && scope.ends.contains(&node))
    .then_some(x.index)
}

#[derive(PartialEq, Eq)]
pub(super) enum End {
    Return,
    Join,
}

/// A shared straight-line suffix between two joins. It can be attached
/// to the incoming edges instead. The destination is a merge further
/// out in the same tree. An implicit Next must become an explicit edge
/// when the suffix moves. A loop might rebind one of the registers or
/// turn that edge into a break of a different loop, so do not cross one.
pub(super) struct Suffix {
    pub next: Option<usize>,
    pub terminal: bool,
    pub bypass: bool,
    copies: usize,
}

impl Suffix {
    pub fn of(label: usize, body: &[Node], after: &[Node], outer: Option<usize>) -> Option<Self> {
        let [Node::Block { node, exits }] = after else {
            return None;
        };
        if *node != label {
            return None;
        }
        let [out] = &exits[..] else { return None };
        let next = match &out.edges[..] {
            [Edge { to, how: How::Next }] if Some(*to) == outer => Some(*to),
            [
                Edge {
                    how: How::Break(_), ..
                },
            ]
            | [] => None,
            _ => return None,
        };
        let mut incoming = 0;
        let mut bypass = false;
        let mut nested = false;
        let mut todo = vec![(body, false)];
        while let Some((seq, inside)) = todo.pop() {
            for n in seq {
                match n {
                    Node::Block { exits, .. } => {
                        for out in exits {
                            for e in &out.edges {
                                bypass |= Some(e.to) == next;
                                if e.to == label {
                                    incoming += 1;
                                    nested |= inside || out.edges.len() > 1;
                                }
                                if let How::Inline(s) = &e.how {
                                    todo.push((s, true));
                                }
                            }
                        }
                    }
                    Node::Labeled { body, .. } => todo.push((body, true)),
                    Node::Loop { .. } | Node::Region { .. } => return None,
                }
            }
        }
        // Direct guards are already ordinary if/else joins. Do not
        // distribute a suffix across a large switch.
        (nested && (2..=5).contains(&incoming)).then(|| Self {
            terminal: out.edges.is_empty(),
            bypass,
            next,
            copies: incoming - 1,
        })
    }

    /// Charge the actual statements, including any previously attached
    /// suffix. The limit fits one update and its address or conversion,
    /// and bounds growth along a chain of shared tails. A jump replaces a jump.
    /// Source notes and pc marks travel with every copy.
    pub fn fits(&self, code: &str) -> bool {
        let mut cost = 0;
        for t in code.lines().map(str::trim) {
            if t.is_empty()
                || super::joins::is_comment(t)
                || super::joins::is_pc(t)
                || t.starts_with("break 'b")
            {
                continue;
            }
            if t.len() > 240 {
                return false;
            }
            cost += t.matches(';').count().max(1);
        }
        cost <= 3 && self.copies * cost <= 4
    }
}

/// A short-circuit branch at the end of one IR block. The first test
/// selects A or the second test. The second either skips the rest too,
/// or selects between B and A. One of the
/// two destinations is the surrounding join. Keep the preparation for
/// the second test inside its operand: it may read volatile memory or
/// write registers. No block-local value can be live at either target.
pub(super) struct Decision {
    pub first: usize,
    pub second: usize,
    pub last: usize,
    /// None when both tests skip the rest of this block.
    pub taken: Option<Edge>,
    pub either: bool,
}

impl Decision {
    pub fn of(
        outs: &[crate::plan::Out],
        xs: &[crate::func::ExitInfo],
        fall: usize,
    ) -> Option<Self> {
        use crate::func::{Idle, Plan};
        let [.., a, b, c] = outs else { return None };
        let [.., x, y, z] = xs else { return None };
        let ([a], [b], [c]) = (&a.edges[..], &b.edges[..], &c.edges[..]) else {
            return None;
        };
        if y.insns.saturating_sub(x.insns) > 4
            || (a.to != c.to && a.to != b.to)
            || (a.to != fall && b.to != fall)
            || ![a, b, c]
                .iter()
                .all(|e| matches!(e.how, How::Break(_) | How::Next))
            || ![x, y, z]
                .iter()
                .all(|e| e.idle == Idle::No && matches!(e.plan, Plan::Static(_)))
        {
            return None;
        }
        let either = a.to != fall;
        Some(Self {
            first: x.index,
            second: y.index,
            last: z.index,
            taken: (a.to != b.to).then(|| if either { a } else { b }.clone()),
            either,
        })
    }

    pub fn condition(&self, left: &str, prep: &str, right: &str) -> String {
        let op = if self.either { "||" } else { "&&" };
        if prep.trim().is_empty() {
            format!("({left}) {op} ({right})")
        } else {
            format!("({left}) {op} ({{ {} {right} }})", prep.trim())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Out;

    #[test]
    fn only_the_final_edge_inherits_the_round() {
        let back = |to| Edge {
            to,
            how: How::Continue(to),
        };
        let out = |edges| Out {
            edges,
            fallback: false,
        };
        let mut body = [Node::Block {
            node: 3,
            exits: vec![out(vec![back(2)]), out(vec![back(1), back(2)])],
        }];
        round_end(&mut body, 2, &mut Vec::new());
        let Node::Block { exits, .. } = &body[0] else {
            unreachable!()
        };
        assert_eq!(exits[0].edges[0], back(2));
        assert_eq!(exits[1].edges[0], back(1));
        assert_eq!(exits[1].edges[1].how, How::Next);
    }

    #[test]
    fn crossing_a_scope_keeps_the_target() {
        let scope = |label| Loop {
            label,
            after: None,
            depth: 0,
            named: false,
            ends: vec![],
        };
        let mut stack = [scope(1), scope(2)];
        assert_eq!(jump(&mut stack, 0, 2, false), "break;");
        assert!(!stack[1].named);
        assert_eq!(jump(&mut stack, 0, 1, true), "continue 'l1;");
        assert!(stack[0].named);
        assert_eq!(jump(&mut stack, 1, 2, false), "break 'l2;");
        assert!(stack[1].named);
    }

    fn transfer(n: usize) -> crate::func::ExitInfo {
        crate::func::ExitInfo {
            index: n,
            at: n as u32 * 4,
            insns: n + 1,
            thumb: false,
            ret: None,
            plan: crate::func::Plan::Static(4),
            idle: crate::func::Idle::No,
        }
    }

    fn branch(to: usize) -> Out {
        Out {
            edges: vec![Edge {
                to,
                how: How::Break(to),
            }],
            fallback: false,
        }
    }

    #[test]
    fn short_circuit_keeps_the_second_read_conditional() {
        let outs = [branch(1), branch(2), branch(1)];
        let mut xs = [transfer(0), transfer(2), transfer(3)];
        for fall in [1, 2] {
            let d = Decision::of(&outs, &xs, fall).unwrap();
            let (a, b) = if d.either { ("a", "!b") } else { ("!a", "b") };
            let expr = d.condition(a, "let b = read();", b);
            assert_eq!(
                expr,
                if fall == 1 {
                    "(!a) && ({ let b = read(); b })"
                } else {
                    "(a) || ({ let b = read(); !b })"
                }
            );
            for x in [false, true] {
                for y in [false, true] {
                    let take = if d.either { x || !y } else { !x && y };
                    assert_eq!(
                        if take {
                            d.taken.as_ref().unwrap().to
                        } else {
                            fall
                        },
                        if x {
                            1
                        } else if y {
                            2
                        } else {
                            1
                        }
                    );
                }
            }
        }
        xs[0].idle = crate::func::Idle::Spin;
        assert!(Decision::of(&outs, &xs, 1).is_none());
        xs[0].idle = crate::func::Idle::No;
        xs[1].plan = crate::func::Plan::Call { target: 4, ret: 8 };
        assert!(Decision::of(&outs, &xs, 1).is_none());
    }

    #[test]
    fn shared_update_has_a_total_copy_budget_and_cannot_cross_a_loop() {
        let inner = Node::Block {
            node: 0,
            exits: vec![branch(2), branch(2), branch(2)],
        };
        let body = [Node::Labeled {
            label: 1,
            body: vec![inner.clone()],
        }];
        let after = [Node::Block {
            node: 2,
            exits: vec![Out {
                edges: vec![Edge {
                    to: 3,
                    how: How::Next,
                }],
                fallback: false,
            }],
        }];
        let suffix = Suffix::of(2, &body, &after, Some(3)).unwrap();
        assert_eq!(suffix.next, Some(3));
        assert!(suffix.fits("pc(0x08000000);\n// a note\nr0 = 1;\nst8(g, r1, r0);"));
        assert!(!suffix.fits("r0 = 1;\nst8(g, r1, r0);\nr2 = 3;"));
        assert!(Suffix::of(2, &body, &after, Some(4)).is_none());
        let loop_body = [Node::Loop {
            label: 0,
            body: vec![inner],
        }];
        assert!(Suffix::of(2, &loop_body, &after, Some(3)).is_none());
    }
}

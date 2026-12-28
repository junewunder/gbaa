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
}

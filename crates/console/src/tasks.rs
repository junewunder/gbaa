//! Tasks. A game may run each of some on a stack of its own, and go from one
//! to another by setting `sp`: the frames of a task stay there while its
//! scheduler goes on. Rust's frames are on the computer's stack, so each
//! task has one of those as well, kept while it waits under the `sp` that it
//! saved. What the game has for the switching is written by hand, and calls
//! these.

use crate::theirs;
use corosensei::stack::DefaultStack;
use corosensei::{Coroutine, CoroutineResult, Yielder};
use guest::{Exit, Game, R0, R1, R2, R3, Regs, enter};
use std::collections::BTreeMap;

/// r0 to r3, as they are on the other side of a switch.
type Four = [u32; 4];
type Task = Coroutine<Four, (Why, Four), Result<(), Exit>, DefaultStack>;
type Back = Yielder<Four, (Why, Four)>;

/// A task's stack: printed functions have large frames.
const STACK: usize = 1 << 20;

/// Why a task's scheduler goes on.
enum Why {
    /// The task waits under this key, and goes on through this.
    Waits(u32, *const Back),
    Over,
}

#[derive(Default)]
pub struct Tasks {
    waiting: BTreeMap<u32, (Task, *const Back)>,
    /// The running task's way back to its scheduler.
    back: Option<*const Back>,
    /// Stacks of tasks that are over.
    spare: Vec<DefaultStack>,
}

/// Ends a task where it is.
fn end(task: &mut Task) {
    // SAFETY: a printed function's frame has nothing to drop but the stack
    // it took of its own `Game`.
    unsafe { task.force_reset() };
}

impl Drop for Tasks {
    fn drop(&mut self) {
        self.waiting.values_mut().for_each(|t| end(&mut t.0));
    }
}

/// Runs the task that waits under `key` till it waits again or is over; if
/// none does, a new one from the function `start` on the stack at `sp`. It
/// gets `a` in its registers. What the task leaves in them for its scheduler.
pub fn task_resume(g: &mut Game, key: u32, start: u32, sp: u32, a: Four) -> Result<Four, Exit> {
    let (ram, host) = (g.ram, g.host);
    let tasks = &mut theirs(g).tasks;
    assert!(tasks.back.is_none(), "a task resumed by a task");
    let (mut task, back) = tasks.waiting.remove(&key).unwrap_or_else(|| {
        let stack = tasks.spare.pop();
        let stack = stack.unwrap_or_else(|| DefaultStack::new(STACK).expect("a task's stack"));
        let task = move |y: &Back, a: Four| {
            let mut g = Game { ram, sp, host };
            theirs(&mut g).tasks.back = Some(y);
            let a: Vec<_> = [R0, R1, R2, R3].into_iter().zip(a).collect();
            enter(start, &mut Regs::new(start, &a), &mut g)
        };
        (Task::with_stack(stack, task), std::ptr::null())
    });
    // A new one sets its own.
    tasks.back = (!back.is_null()).then_some(back);
    let why = task.resume(a);
    let tasks = &mut theirs(g).tasks;
    tasks.back = None;
    match why {
        CoroutineResult::Yield((Why::Waits(key, back), left)) => {
            // One that still waits under it has had its stack taken.
            if let Some((mut old, _)) = tasks.waiting.insert(key, (task, back)) {
                end(&mut old);
            }
            Ok(left)
        }
        CoroutineResult::Yield((Why::Over, left)) => {
            end(&mut task);
            tasks.spare.push(task.into_stack());
            Ok(left)
        }
        CoroutineResult::Return(Err(e)) => Err(e),
        CoroutineResult::Return(Ok(())) => {
            panic!("the task {start:#010x} returned, and nobody called it")
        }
    }
}

/// The running task waits under `key`, the `sp` it saved, and leaves its
/// scheduler `left`: what whoever resumes it passes.
pub fn task_yield(g: &mut Game, key: u32, left: Four) -> Four {
    let back = theirs(g).tasks.back.take().expect("outside a task");
    // SAFETY: the running task's, on whose stack this is.
    unsafe { (*back).suspend((Why::Waits(key, back), left)) }
}

/// The running task is over, and leaves its scheduler `left`.
pub fn task_exit(g: &mut Game, left: Four) -> ! {
    let back = theirs(g).tasks.back.take().expect("outside a task");
    // SAFETY: as above.
    unsafe { (*back).suspend((Why::Over, left)) };
    unreachable!("a task that is over goes on")
}

//! c-resume's guard and loop by hand, from `resume.s`. `bail` and `skip` go
//! back to a place inside a function that is still running, which no function
//! of Rust's can. Here they end every function up to that one, as the
//! program's own end would, and say beside it that they did: then it is that
//! function's to go on.

use game::game::*;
use guest::{Entry, R0, Regs};
use std::sync::Mutex;

pub const ALL: &[Entry] = &[
    (0x0800_0194, guard_call),
    (0x0800_01c8, |r, g| back(To::Guard, r, g)),
    (0x0800_01d8, run_list),
    (0x0800_0230, |r, g| back(To::Loop, r, g)),
];

/// `resume.s`'s literals, the same in the build of either compiler.
const GUARD: Ptr<Ptr<Arr<u32, 3>>> = Ptr::at(0x0800_0248);
const SEARCH: Ptr<u32> = Ptr::at(0x0800_024c);
const LOOP: Ptr<Ptr<Arr<u32, 5>>> = Ptr::at(0x0800_0250);
const STEP: Ptr<u32> = Ptr::at(0x0800_0254);

#[derive(PartialEq)]
enum To {
    Guard,
    Loop,
}

/// Who is gone back to, and with what in r0.
static BACK: Mutex<Option<(To, u32)>> = Mutex::new(None);

fn back(to: To, r: &mut Regs, _: &mut Game) -> Result<(), Exit> {
    *BACK.lock().unwrap() = Some((to, r.takes(R0)));
    Err(Exit)
}

/// What a call gives, returned or gone back from to `to`, whose stack is
/// then at `sp`. Any other end isn't for it.
fn or_back(called: Result<u32, Exit>, to: To, sp: u32, g: &mut Game) -> Result<u32, Exit> {
    called.or_else(|end| match BACK.lock().unwrap().take_if(|b| b.0 == to) {
        Some((_, x)) => {
            g.sp = sp;
            Ok(x)
        }
        None => Err(end),
    })
}

fn guard_call(r: &mut Regs, g: &mut Game) -> Result<(), Exit> {
    let (guard, limit) = (GUARD.load(g), r.takes(R0));
    g.sp -= 12;
    g[guard][2] = 0x0800_01bc;
    g[guard][1] = g.sp;
    let called = call(SEARCH.load(g), &[0, limit], g);
    let x = or_back(called, To::Guard, g[guard][1], g)?;
    g.sp += 12;
    r.gives(&[(R0, x)]);
    Ok(())
}

fn run_list(r: &mut Regs, g: &mut Game) -> Result<(), Exit> {
    let (kept, n) = (LOOP.load(g), r.takes(R0));
    g.sp -= 20;
    g[kept][3] = g.sp;
    g[kept][4] = n;
    let (mut i, mut sum) = (0, 0);
    while i < n {
        g[kept][0] = i;
        g[kept][1] = sum;
        let called = call(STEP.load(g), &[i], g);
        let x = or_back(called, To::Loop, g[kept][3], g)?;
        g.spin(0x0800_021c)?;
        sum += x;
        i += 1;
    }
    g.sp += 20;
    r.gives(&[(R0, sum)]);
    Ok(())
}

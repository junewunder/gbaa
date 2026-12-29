//! A probe earlier in a batch can change a later one's answer.
use analysis::discovery::STEP_CAP;
use analysis::jumptable::Engine;
use analysis::program::{Program, ROM_BASE};
use analysis::vsa::func::Bl;

#[test]
fn probes_observe_earlier_far_jump_answers_in_queue_order() {
    let mut bytes = vec![0xff; 256];
    // Shared epilogue at 0xc. Each caller pushes lr and uses bl as a jump
    // to the epilogue. The following instruction must not be reached.
    bytes[12..14].copy_from_slice(&0xbd00u16.to_le_bytes());
    let mut keys = vec![(ROM_BASE + 12, true)];
    for at in (32..224).step_by(16) {
        let off = 12 - (at as i32 + 6);
        let words = [
            0xb500u16,
            0xf7ff,
            0xf800 | ((off >> 1) as u16 & 0x7ff),
            0xbd00,
        ];
        for (i, w) in words.into_iter().enumerate() {
            bytes[at + 2 * i..at + 2 * i + 2].copy_from_slice(&w.to_le_bytes());
        }
        keys.push((ROM_BASE + at as u32, true));
    }
    let prog = Program::new(bytes, vec![], vec![]);
    let mut serial = Engine::default();
    let mut batched = Engine::default();
    batched.step_cap = Some(STEP_CAP);
    serial.run(&prog, keys.iter().copied());
    batched.run(&prog, keys.iter().copied());
    assert_eq!(batched.known(keys[0]), Bl::Jump);
    assert_eq!(batched.analyses, serial.analyses);
    for k in keys {
        assert_eq!(batched.known(k), serial.known(k));
        assert_eq!(batched.results[&k].insns, serial.results[&k].insns);
        assert_eq!(batched.results[&k].ret_sp, serial.results[&k].ret_sp);
    }
}

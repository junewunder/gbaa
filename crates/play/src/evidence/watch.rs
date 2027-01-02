//! What a case's run shows of each function. The interpreter tells of each
//! instruction; from those this keeps the functions that are in progress, on
//! the stack of each task, so that what one of them does counts for those
//! that called it too.
//!
//! Work is often put off: a function notes in RAM what to draw or copy, and
//! another does it at V-blank. So each halfword of memory keeps who wrote
//! it ([`Shadow`]), and who carries out a note acts for its writer.

use super::hardware::{self, Parts};
use super::program::{NONE, Program};
use super::shadow::{Shadow, Src};
use crate::game::{Game, Pad};
use armv4t::sem::Reg;
use runtime::debug::{Access, Debugger, Watch};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Loads remembered, to find where a stored value came from.
const LOADS: usize = 16;
/// A move of the stack pointer no push or pop makes: to another stack.
const JUMP: u32 = 0x80;
/// The least a copy to video memory must be to count as graphics, in bytes.
const GRAPHICS: u32 = 32;
/// The processor's mode in an interrupt, until its handler changes it.
const IRQ_MODE: u32 = 0x12;
/// Requests kept of one piece of graphics.
const REQUESTS: usize = 4;

/// Where the game keeps which of its objects runs (`evidence.toml`).
#[derive(Clone, Copy)]
pub struct Objects {
    /// The running one's slot, a word; not below `slots`: none runs.
    pub running: u32,
    /// Each slot's kind, a halfword.
    pub kinds: u32,
    pub slots: u32,
}

/// An object: its slot, and its kind, as a slot is used again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Object {
    pub slot: u8,
    pub kind: u16,
}

/// A function in progress, called by the one at `parent`. 0 is the root.
#[derive(Clone, Copy)]
struct Node {
    parent: u32,
    f: u16,
}

/// Who does something: a chain of calls, and the object that runs.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Context {
    node: u32,
    object: Option<Object>,
}

#[derive(Clone, Copy)]
struct Frame {
    f: u16,
    node: u32,
    /// The stack pointer at its first instruction.
    sp: u32,
}

/// What an interrupt stopped, and where that goes on.
struct Interrupted {
    stack: Vec<Frame>,
    pc: u32,
    sp: u32,
    /// As before it, of the last instruction there.
    last_sp: u32,
    called: bool,
    adjusted: bool,
}

#[derive(Clone, Copy, Default)]
struct Load {
    width: u32,
    value: u32,
    addr: u32,
}

/// Graphics: ROM data that got to video memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Graphics {
    pub to: To,
    /// The copied data's first address, or the packed data's.
    pub rom: u32,
    pub packed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum To {
    Background,
    Sprites,
    BackgroundPalette,
    SpritePalette,
}

impl To {
    fn at(addr: u32) -> Option<To> {
        Some(match addr >> 24 {
            5 if addr & 0x3ff < 0x200 => To::BackgroundPalette,
            5 => To::SpritePalette,
            6 if addr & 0x1_0000 == 0 => To::Background,
            6 => To::Sprites,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            To::Background => "background VRAM",
            To::Sprites => "sprite VRAM",
            To::BackgroundPalette => "background palette",
            To::SpritePalette => "sprite palette",
        }
    }
}

/// What is known of one piece of graphics.
#[derive(Clone, Default)]
pub struct Loaded {
    /// The most of it that was copied at once, in bytes.
    pub bytes: u32,
    pub times: u64,
    pub first: When,
    /// Who asked for it: functions, the innermost first.
    pub requests: Vec<Vec<u16>>,
}

/// A moment of a case.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct When {
    /// By the cases' order.
    pub case: u16,
    pub frame: u32,
    pub scene: u32,
}

#[derive(Clone, Copy, Default)]
pub struct Runs {
    pub frames: u32,
    pub calls: u64,
}

/// What is known of one function.
#[derive(Clone, Default)]
pub struct Seen {
    pub first: When,
    pub scenes: BTreeMap<(u16, u32), Runs>,
    /// Calls by the kind of object that ran, [`None`] for no object.
    pub kinds: BTreeMap<Option<u16>, u64>,
    pub callers: BTreeMap<u16, u64>,
    /// The calls of `scenes` that the lift counted, and the frames in which
    /// it and the interpreter did not count the same.
    pub lift: u64,
    pub differs: u32,
    /// What its own code touches, what it has others do by a note in RAM,
    /// and what the functions it calls touch.
    pub own: Parts,
    pub noted: Parts,
    pub through: Parts,
    /// By how many calls below it the copy was asked for.
    pub graphics: BTreeMap<Graphics, u32>,
}

/// What is known of a kind of object.
#[derive(Clone, Default)]
pub struct Made {
    pub first: When,
    pub times: u64,
    /// Who made it: the functions, the innermost first, and the kind of
    /// object that ran.
    pub by: BTreeMap<(Vec<u16>, Option<u16>), u64>,
}

/// A copy a loop of stores makes, so far.
#[derive(Clone, Copy, Default)]
struct Loop {
    node: u32,
    context: u32,
    src: Src,
    dst: u32,
    bytes: u32,
}

pub struct Recorder<'a> {
    program: &'a Program,
    objects: Option<Objects>,
    pub now: When,
    pub seen: HashMap<u16, Seen>,
    pub graphics: BTreeMap<Graphics, Loaded>,
    pub made: BTreeMap<u16, Made>,
    /// The calls of each function in this frame, as the interpreter counts.
    calls: HashMap<u16, u32>,
    /// The objects each function ran for, this frame and the one before.
    pub ran: [HashMap<u16, Vec<Option<Object>>>; 2],
    pub shadow: Shadow,

    nodes: Vec<Node>,
    node_of: HashMap<(u32, u16), u32>,
    contexts: Vec<Context>,
    context_of: HashMap<Context, u32>,
    context: Option<u32>,
    stack: Vec<Frame>,
    /// The functions in progress on the other stacks, by the stack pointer
    /// each was left with.
    stacks: HashMap<u32, Vec<Frame>>,
    /// Interrupts in progress, each in another.
    interrupted: Vec<Interrupted>,
    /// The instruction before was in the interrupt mode.
    irq_mode: bool,
    sp: u32,
    /// The instruction before added to or took from the stack pointer.
    adjusted: bool,
    /// The instruction before may have called.
    called: bool,
    /// The slot of the object that runs: what the game's variable says,
    /// `said`, unless an interrupt has left it as it was.
    slot: u32,
    said: u32,
    kinds: Vec<u16>,
    loads: [Load; LOADS],
    newest: usize,
    copying: Loop,
    /// The DMA registers, as last written.
    dma: [u16; 24],
    told_parts: HashMap<u32, Parts>,
    told_graphics: HashSet<(u32, Graphics)>,
}

impl<'a> Recorder<'a> {
    /// The ROM's halfword at `at`.
    pub fn in_rom(&self, at: u32) -> Option<u16> {
        let at = (at & 0x01ff_ffff) as usize;
        let bytes = self.program.rom.get(at..at + 2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    pub fn new(program: &'a Program, objects: Option<Objects>, case: u16) -> Recorder<'a> {
        let root = Node { parent: 0, f: NONE };
        let nobody = Context {
            node: 0,
            object: None,
        };
        Recorder {
            program,
            objects,
            now: When {
                case,
                ..When::default()
            },
            seen: HashMap::new(),
            graphics: BTreeMap::new(),
            made: BTreeMap::new(),
            calls: HashMap::new(),
            ran: Default::default(),
            shadow: Shadow::new(),
            nodes: vec![root],
            node_of: HashMap::new(),
            contexts: vec![nobody],
            context_of: HashMap::from([(nobody, 0)]),
            context: None,
            stack: Vec::new(),
            stacks: HashMap::new(),
            interrupted: Vec::new(),
            irq_mode: false,
            sp: 0,
            adjusted: false,
            called: false,
            slot: u32::MAX,
            said: u32::MAX,
            kinds: vec![u16::MAX; objects.map_or(0, |o| o.slots as usize)],
            loads: [Load::default(); LOADS],
            newest: 0,
            copying: Loop::default(),
            dma: [0; 24],
            told_parts: HashMap::new(),
            told_graphics: HashSet::new(),
        }
    }

    /// Play the next frame, in which the game is in `scene`.
    pub fn frame(&mut self, game: &mut Game, scene: u32) {
        self.now.frame += 1;
        self.now.scene = scene;
        self.ran.swap(0, 1);
        self.ran[0].clear();
        self.calls.clear();
        game.run_frame_debug(self);
        self.end_loop();
    }

    /// The lift counted this frame too, and its counts take the place of the
    /// interpreter's. `of` has the function of each place, and the lift may
    /// do without one that the ROM runs: that keeps its count.
    pub fn counted(&mut self, of: &[u16], counts: &[(u32, u32)]) {
        let mut lift: HashMap<u16, u32> = HashMap::new();
        for (place, n) in counts {
            *lift.entry(of[*place as usize]).or_default() += n;
        }
        lift.remove(&NONE);
        let scene = (self.now.case, self.now.scene);
        for (&f, &n) in &lift {
            let here = self.calls.get(&f).copied().unwrap_or(0);
            let seen = self.seen.entry(f).or_default();
            if seen.scenes.is_empty() {
                seen.first = self.now;
            }
            let runs = seen.scenes.entry(scene).or_default();
            runs.calls = runs.calls + u64::from(n) - u64::from(here);
            runs.frames += u32::from(here == 0);
            seen.lift += u64::from(n);
            seen.differs += u32::from(here != n);
        }
        for &f in of {
            if self.calls.contains_key(&f) && !lift.contains_key(&f) {
                self.seen.entry(f).or_default().differs += 1;
            }
        }
    }

    /// The functions of a context, the innermost first.
    pub fn chain(&self, context: u32) -> Vec<u16> {
        self.calls(self.contexts[context as usize].node).collect()
    }

    fn calls(&self, mut node: u32) -> impl Iterator<Item = u16> {
        std::iter::from_fn(move || {
            let Node { parent, f } = self.nodes[node as usize];
            let more = node != 0;
            node = parent;
            more.then_some(f)
        })
    }

    pub fn object(&self, context: u32) -> Option<Object> {
        self.contexts[context as usize].object
    }

    fn running(&self) -> Option<Object> {
        let kind = *self.kinds.get(self.slot as usize)?;
        Some(Object {
            slot: self.slot as u8,
            kind,
        })
    }

    fn node(&self) -> u32 {
        self.stack.last().map_or(0, |top| top.node)
    }

    fn context(&mut self) -> u32 {
        if let Some(context) = self.context {
            return context;
        }
        let of = Context {
            node: self.node(),
            object: self.running(),
        };
        let context = self.intern(of);
        self.context = Some(context);
        context
    }

    fn intern(&mut self, of: Context) -> u32 {
        *self.context_of.entry(of).or_insert_with(|| {
            self.contexts.push(of);
            self.contexts.len() as u32 - 1
        })
    }

    fn enter(&mut self, f: u16, sp: u32) {
        let parent = self.node();
        let nodes = &mut self.nodes;
        let node = *self.node_of.entry((parent, f)).or_insert_with(|| {
            nodes.push(Node { parent, f });
            nodes.len() as u32 - 1
        });
        self.stack.push(Frame { f, node, sp });
        self.context = None;
    }

    /// The game is in `f` now, and wasn't at the instruction before, or `f`
    /// was called again.
    fn moved(&mut self, f: u16, pc: u32, sp: u32) {
        // One that calls another has saved where to go back to, so its
        // stack pointer is lower than at its start. The others have ended.
        while self.stack.pop_if(|top| top.sp <= sp).is_some() {}
        self.context = None;
        if !self.program.starts_at(f, pc) {
            // Back from a call, or in the middle of one that we didn't see
            // start.
            if self.stack.last().is_none_or(|top| top.f != f) {
                self.enter(f, sp);
            }
            return;
        }
        let caller = self.stack.last().map(|top| top.f);
        self.enter(f, sp);
        let object = self.running();
        let seen = self.seen.entry(f).or_default();
        if seen.scenes.is_empty() {
            seen.first = self.now;
        }
        let ran = self.ran[0].entry(f).or_default();
        let runs = seen
            .scenes
            .entry((self.now.case, self.now.scene))
            .or_default();
        runs.calls += 1;
        *self.calls.entry(f).or_default() += 1;
        runs.frames += u32::from(ran.is_empty());
        *seen.kinds.entry(object.map(|o| o.kind)).or_default() += 1;
        if let Some(caller) = caller {
            *seen.callers.entry(caller).or_default() += 1;
        }
        if !ran.contains(&object) {
            ran.push(object);
        }
    }

    /// What the running function touches.
    fn touch(&mut self, parts: Parts) {
        if parts == 0 {
            return;
        }
        let node = self.node();
        let told = self.told_parts.entry(node).or_default();
        if *told & parts == parts {
            return;
        }
        *told |= parts;
        let chain: Vec<u16> = self.calls(node).collect();
        for (depth, f) in chain.into_iter().enumerate() {
            let seen = self.seen.entry(f).or_default();
            if depth == 0 {
                seen.own |= parts;
            } else {
                seen.through |= parts;
            }
        }
    }

    /// What is touched for a context that noted it in RAM.
    fn noted(&mut self, by: u32, parts: Parts) {
        let node = self.contexts[by as usize].node;
        if by == 0 || parts == 0 || node == self.node() {
            return;
        }
        let f = self.nodes[node as usize].f;
        if f != NONE {
            self.seen.entry(f).or_default().noted |= parts;
        }
    }

    /// The latest load of this value, if one of those remembered is.
    fn loaded(&self, width: u32, value: u32) -> Option<Load> {
        (0..LOADS)
            .map(|back| self.loads[(self.newest + LOADS - back) % LOADS])
            .find(|load| load.width == width && load.value == value)
    }

    /// Whom the running function acts for when it stores something: outside
    /// any object, the object that wrote what it last read from RAM.
    fn acts_for(&mut self) -> u32 {
        let here = self.context();
        if self.contexts[here as usize].object.is_some() {
            return here;
        }
        let read = (0..LOADS)
            .map(|back| self.loads[(self.newest + LOADS - back) % LOADS].addr)
            .find(|addr| matches!(addr >> 24, 2 | 3));
        let by = read.map_or(0, |addr| self.shadow.by(addr));
        match self.contexts[by as usize].object {
            Some(_) => by,
            None => here,
        }
    }

    /// A copy of `bytes` from `src` to `dst`, whose registers hold `from`.
    fn copy(&mut self, from: u32, dst: u32, bytes: u32, by_dma: bool) {
        // Who put the source's address where this was read.
        let note = self.loaded(4, from).map_or(0, |l| self.shadow.by(l.addr));
        let here = self.context();
        let by = if note == 0 { here } else { note };
        self.touch(hardware::at(dst));
        self.noted(by, hardware::at(dst));
        let mut piece = Loop::default();
        for at in (0..bytes).step_by(2) {
            let src = self.shadow.src(from + at);
            let filled = self.shadow.by(from + at);
            // A sprite's entry stays its drawer's.
            let owner = if dst >> 24 == 7 { filled } else { by };
            self.shadow.set(dst + at, src, owner);
            if !(piece.bytes > 0 && src == piece.src.plus(piece.bytes)) {
                self.end_piece(piece, by);
                piece = Loop {
                    context: filled,
                    src,
                    dst: dst + at,
                    ..Loop::default()
                };
            }
            piece.bytes += 2;
        }
        self.end_piece(piece, by);
        if by_dma && dst >> 24 == 7 {
            for at in (0..bytes).step_by(8) {
                self.noted(self.shadow.by(dst + at), hardware::at(dst));
            }
        }
    }

    /// One unbroken piece of a copy that `by` asked for, and that who filled
    /// the buffer it came from asked for too.
    fn end_piece(&mut self, piece: Loop, by: u32) {
        self.load(piece, by);
        if piece.context != 0 && piece.context != by {
            self.load(piece, piece.context);
        }
    }

    fn end_loop(&mut self) {
        let copied = std::mem::take(&mut self.copying);
        self.load(copied, copied.context);
    }

    /// Data of ROM's has got to video memory for `by`.
    fn load(&mut self, piece: Loop, by: u32) {
        let Some(to) = To::at(piece.dst) else {
            return;
        };
        let least = match to {
            To::Background | To::Sprites => GRAPHICS,
            To::BackgroundPalette | To::SpritePalette => 4,
        };
        if !piece.src.known() || piece.bytes < least {
            return;
        }
        let graphics = Graphics {
            to,
            rom: piece.src.rom,
            packed: piece.src.packed(),
        };
        let loaded = self.graphics.entry(graphics).or_insert_with(|| Loaded {
            first: self.now,
            ..Loaded::default()
        });
        loaded.times += 1;
        loaded.bytes = loaded.bytes.max(piece.bytes);
        let node = self.contexts[by as usize].node;
        if !self.told_graphics.insert((node, graphics)) {
            return;
        }
        let chain: Vec<u16> = self.calls(node).collect();
        for (depth, &f) in chain.iter().enumerate() {
            let below = self.seen.entry(f).or_default();
            let near = below.graphics.entry(graphics).or_insert(u32::MAX);
            *near = (*near).min(depth as u32);
        }
        let requests = &mut self
            .graphics
            .get_mut(&graphics)
            .expect("just there")
            .requests;
        if requests.len() < REQUESTS && !requests.contains(&chain) {
            requests.push(chain);
        }
    }

    fn bios(&mut self, number: u32, r: [u32; 3]) {
        self.touch(hardware::bios(number));
        let [src, dst, how] = r;
        match number {
            // CpuSet, CpuFastSet: bit 24 fills with one value.
            0x0b | 0x0c if how >> 24 & 1 == 0 => {
                let wide = number == 0x0c || how >> 26 & 1 == 1;
                let bytes = (how & 0x1f_ffff) * if wide { 4 } else { 2 };
                self.copy(src, dst, bytes, false);
            }
            0x0b | 0x0c => {
                let wide = number == 0x0c || how >> 26 & 1 == 1;
                let bytes = (how & 0x1f_ffff) * if wide { 4 } else { 2 };
                let here = self.context();
                self.touch(hardware::at(dst));
                for at in (0..bytes).step_by(2) {
                    self.shadow.set(dst + at, Src::default(), here);
                }
            }
            // LZ77, Huffman and run lengths, whose header has the size.
            0x11..=0x15 => self.unpack(src, dst),
            _ => {}
        }
    }

    fn unpack(&mut self, src: u32, dst: u32) {
        let Some(header) = self.program.word(src) else {
            return;
        };
        let bytes = header >> 8;
        let note = self.loaded(4, src).map_or(0, |l| self.shadow.by(l.addr));
        let by = if note == 0 { self.context() } else { note };
        self.touch(hardware::at(dst));
        self.noted(by, hardware::at(dst));
        let from = Src {
            rom: self.shadow.src(src).rom,
            at: 1,
        };
        for at in (0..bytes).step_by(2) {
            self.shadow.set(dst + at, from.plus(at), by);
        }
        let all = Loop {
            src: from,
            dst,
            bytes,
            ..Loop::default()
        };
        self.load(all, by);
    }

    /// Store to a DMA register; a channel switched on copies at once here,
    /// whatever it waits for.
    fn dma(&mut self, a: Access) {
        let (first, mut on) = ((a.addr as usize & 0xffff) - 0xb0, Vec::new());
        // A word goes to the even address below.
        let first = first & !(a.width as usize - 1);
        for i in 0..a.width as usize {
            let (place, shift) = ((first + i) / 2, 8 * ((first + i) % 2));
            let Some(register) = self.dma.get_mut(place) else {
                return;
            };
            let [old, new] = [a.old, a.new].map(|v| (v >> (8 * i)) as u8);
            *register = *register & !(0xff << shift) | u16::from(new) << shift;
            // Against what is there: the console switches a channel off
            // itself when it has copied.
            if place % 6 == 5 && shift == 8 && new >> 7 == 1 && old >> 7 == 0 {
                on.push(place);
            }
        }
        for place in on {
            let value = self.dma[place];
            let of = &self.dma[place - 5..];
            let word = |i: usize| u32::from(of[i]) | u32::from(of[i + 1]) << 16;
            let (src, dst) = (word(0), word(2));
            let most = if place / 6 == 3 { 0x1_0000 } else { 0x4000 };
            let count = match u32::from(of[4]) & (most - 1) {
                0 => most,
                n => n,
            };
            let bytes = count * if value >> 10 & 1 == 1 { 4 } else { 2 };
            // Bit 8 alone keeps the source: a fill.
            if value >> 7 & 3 == 2 {
                let here = self.context();
                self.touch(hardware::at(dst));
                for at in (0..bytes).step_by(2) {
                    self.shadow.set(dst + at, Src::default(), here);
                }
            } else if dst >> 24 != 4 {
                self.copy(src, dst, bytes, true);
            } else {
                self.touch(hardware::at(dst));
            }
        }
    }

    fn store(&mut self, a: Access) {
        if let Some(o) = self.objects {
            if a.addr == o.running {
                (self.slot, self.said) = (a.new, a.new);
                self.context = None;
            } else if let at = a.addr.wrapping_sub(o.kinds)
                && at < 2 * o.slots
                && at & 1 == 0
            {
                self.kinds[at as usize / 2] = a.new as u16;
                self.context = None;
                if a.new as u16 != u16::MAX {
                    self.make(a.new as u16);
                }
            }
        }
        let parts = hardware::at(a.addr);
        self.touch(parts);
        if (0x0400_00b0..0x0400_00e0).contains(&a.addr) {
            return self.dma(a);
        }
        let load = self.loaded(a.width, a.new);
        if parts != 0 && !self.interrupted.is_empty() {
            let last = self.loads[self.newest];
            if (last.width, last.value) == (a.width, a.new) {
                self.noted(self.shadow.by(last.addr), parts);
            }
        }
        if Shadow::slot(a.addr).is_none() {
            return;
        }
        let by = self.acts_for();
        for at in (0..a.width).step_by(2) {
            let src = load.map_or(Src::default(), |l| self.shadow.src(l.addr + at));
            self.shadow.set(a.addr + at, src, by);
            if To::at(a.addr).is_none() {
                continue;
            }
            let (c, node) = (self.copying, self.node());
            let goes_on = c.node == node
                && a.addr + at == c.dst + c.bytes
                && src.known()
                && src == c.src.plus(c.bytes);
            if !goes_on {
                self.end_loop();
                self.copying = Loop {
                    node,
                    context: by,
                    src,
                    dst: a.addr + at,
                    bytes: 0,
                };
            }
            self.copying.bytes += 2;
        }
    }

    /// The running function makes an object.
    fn make(&mut self, kind: u16) {
        let by: Vec<u16> = self.calls(self.node()).take(4).collect();
        let maker = self.running().map(|o| o.kind);
        let made = self.made.entry(kind).or_insert_with(|| Made {
            first: self.now,
            ..Made::default()
        });
        made.times += 1;
        *made.by.entry((by, maker)).or_default() += 1;
    }
}

impl Watch for Recorder<'_> {
    fn access(&mut self, a: Access) {
        if a.write {
            self.store(a);
        } else {
            self.touch(hardware::at(a.addr));
            self.newest = (self.newest + 1) % LOADS;
            self.loads[self.newest] = Load {
                width: a.width,
                value: a.old,
                addr: a.addr,
            };
        }
    }
}

impl Debugger<Pad> for Recorder<'_> {
    fn before(&mut self, game: &mut Game) {
        let (pc, sp) = (game.cpu.pc, game.cpu.r[13]);
        let irq_mode = game.cpu.cpsr & 0x1f == IRQ_MODE;
        if irq_mode && !self.irq_mode {
            // The BIOS has pushed six registers, the last where to go back.
            let back = game.bus.read32(sp + 20);
            self.interrupted.push(Interrupted {
                stack: std::mem::take(&mut self.stack),
                pc: back.wrapping_sub(4),
                sp: game.cpu.user_reg(Reg::SP),
                last_sp: self.sp,
                called: self.called,
                adjusted: self.adjusted,
            });
            // A game may run its objects in one.
            self.slot = u32::MAX;
            self.context = None;
        } else if let Some(was) = self
            .interrupted
            .pop_if(|was| !irq_mode && was.pc == pc && was.sp == sp)
        {
            self.stack = was.stack;
            (self.sp, self.called, self.adjusted) = (was.last_sp, was.called, was.adjusted);
            self.slot = self.said;
            self.context = None;
        }
        // A handler leaves the interrupt mode, and its stack, half-way.
        if irq_mode == self.irq_mode && sp.abs_diff(self.sp) >= JUMP && !self.adjusted {
            let left = std::mem::take(&mut self.stack);
            self.stacks.insert(self.sp, left);
            self.stack = self.stacks.remove(&sp).unwrap_or_default();
            self.context = None;
        }
        self.irq_mode = irq_mode;
        self.sp = sp;
        let f = self.program.at(pc);
        if f != NONE {
            let same = self.stack.last().is_some_and(|top| top.f == f);
            if !same || self.called && self.program.starts_at(f, pc) {
                self.moved(f, pc, sp);
            }
        }
        let rom = |at: u32| self.in_rom(at).unwrap_or(0);
        let half = |at: u32| match at >> 24 {
            8..=0xd => rom(at),
            _ => game.bus.read16(at),
        };
        if game.cpu.thumb() {
            let op = half(pc);
            // bl's second half; bx; add pc.
            self.called = op >> 11 == 0b11111 || op >> 8 == 0x47 || op & 0xff87 == 0x4687;
            // add sp, #n; add sp, rN.
            self.adjusted = op >> 8 == 0xb0 || op & 0xff87 == 0x4485;
            if op >> 8 == 0xdf {
                let r = game.cpu.r;
                self.bios(u32::from(op & 0xff), [r[0], r[1], r[2]]);
            }
        } else {
            let op = u32::from(half(pc + 2)) << 16 | u32::from(half(pc));
            self.called = op >> 24 & 0xf == 0xb || op & 0x0fff_fff0 == 0x012f_ff10;
            // A sum or difference of sp into sp.
            self.adjusted = op >> 26 & 3 == 0 && op >> 12 & 0xff == 0xdd;
            if op >> 24 & 0xf == 0xf {
                let r = game.cpu.r;
                self.bios(op >> 16 & 0xff, [r[0], r[1], r[2]]);
            }
        }
    }

    fn watching(&self) -> bool {
        true
    }

    fn after(&mut self, _: &mut Game) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::boot;

    const ROM: u32 = 0x0800_0000;
    /// Where the test's functions start, in halfwords.
    const STARTS: [u32; 4] = [0x80, 0x90, 0xa0, 0xb0];

    /// A game whose functions at [`STARTS`] are these, and that starts with
    /// the first. Nothing but them runs in a frame.
    fn play(code: [&[u16]; 4], objects: Option<Objects>) -> (Recorder<'static>, Box<Game>) {
        let (mut recorder, mut game) = ready(code, objects);
        recorder.frame(&mut game, 7);
        (recorder, game)
    }

    /// The same before its first frame.
    fn ready(code: [&[u16]; 4], objects: Option<Objects>) -> (Recorder<'static>, Box<Game>) {
        let mut rom = vec![0; 0x400];
        for (start, ops) in STARTS.iter().zip(code) {
            for (i, op) in ops.iter().enumerate() {
                let at = 2 * (*start as usize + i);
                rom[at..at + 2].copy_from_slice(&op.to_le_bytes());
            }
        }
        // Data for the tests to copy, and the address of some RAM.
        rom[0x300..0x304].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        rom[0x304..0x308].copy_from_slice(&0x0600_0000u32.to_le_bytes());
        for (i, word) in WORDS.iter().enumerate() {
            rom[0x308 + 4 * i..][..4].copy_from_slice(&word.to_le_bytes());
        }
        for i in 0..64 {
            rom[0x340 + i] = i as u8 + 1;
        }
        let starts = STARTS.map(|at| ROM + 2 * at).to_vec();
        let leaked: &'static [u8] = Box::leak(rom.clone().into_boxed_slice());
        let program = Program::new(leaked, starts, ROM + 0x200).unwrap();
        let mut game = boot(rom);
        game.cpu.pc = ROM + 2 * STARTS[0];
        game.cpu.cpsr |= 1 << 5;
        let recorder = Recorder::new(Box::leak(Box::new(program)), objects, 0);
        (recorder, game)
    }

    /// At 0x308: DMA 3, what to copy, 16 halfwords at once, and a map.
    const WORDS: [u32; 4] = [0x0400_00d4, ROM + 0x340, 0x8000_0010, 0x0600_0800];

    /// `ldr` of register `r` at halfword `at` from the word at `from`.
    fn ldr(at: u32, r: u16, from: u32) -> u16 {
        let pc = (2 * at + 4) & !3;
        0x4800 | r << 8 | ((from - pc) / 4) as u16
    }

    #[test]
    fn the_lifts_count_replaces_the_interpreters() {
        // 0 calls 1, and 1 calls 2.
        let [a, b] = bl(0x81, 0x90);
        let [c, d] = bl(0x91, 0xa0);
        let code: [&[u16]; 4] = [
            &[PUSH_LR, a, b, STAY],
            &[PUSH_LR, c, d, POP_PC],
            &[BX_LR],
            &[],
        ];
        let (mut r, _) = play(code, None);
        // The lift has all but 0, and a place that is no function.
        r.counted(&[1, 2, 3, NONE], &[(0, 1), (2, 4), (3, 9)]);
        let of = |f: u16| {
            let seen = &r.seen[&f];
            let Runs { frames, calls } = seen.scenes[&(0, 7)];
            (frames, calls, seen.lift, seen.differs)
        };
        assert_eq!(of(0).2, 0);
        assert_eq!(of(1), (1, 1, 1, 0));
        assert_eq!(of(2), (1, 1, 0, 1), "the lift does without it");
        assert_eq!(of(3), (1, 4, 4, 1), "only the lift saw it");
        assert!(!r.seen.contains_key(&NONE));
    }

    #[test]
    fn a_channel_that_ended_by_itself_can_copy_again() {
        // 0 has DMA 3 copy to VRAM; 1 then has it copy other data there.
        let start = |at: u32, more: u16| {
            [
                ldr(at, 1, 0x308),
                ldr(at + 1, 0, 0x30c),
                0x3000 | more, // adds r0, #more
                0x6008,        // str r0, [r1]
                ldr(at + 4, 0, 0x304),
                0x6048, // str r0, [r1, #4]
                ldr(at + 6, 0, 0x310),
                0x6088, // str r0, [r1, #8]
            ]
        };
        let mut main = vec![PUSH_LR];
        main.extend(start(0x81, 0));
        main.extend(bl(0x89, 0x90));
        main.push(STAY);
        let mut other = start(0x90, 32).to_vec();
        other.push(BX_LR);
        let (r, game) = play([&main, &other, &[], &[]], None);
        assert_eq!(game.bus.video.vram[0], 33);
        assert_eq!(r.shadow.src(0x0600_0000).rom, ROM + 0x360);
        assert_eq!(r.chain(r.shadow.by(0x0600_0000)), [1, 0]);
        assert_eq!(r.graphics.len(), 2);
    }

    #[test]
    fn one_map_entry_shown_for_one_frame_gets_its_writer_a_picture() {
        // 1 puts tile 1, which was there, at the map's third place.
        let [a, b] = bl(0x81, 0x90);
        let code: [&[u16]; 4] = [
            &[PUSH_LR, a, b, STAY],
            &[ldr(0x90, 1, 0x314), 0x2001, 0x8088, BX_LR],
            &[],
            &[],
        ];
        let (mut r, mut game) = ready(code, None);
        game.bus.write16(0x0600_0020, 1);
        game.bus.write16(0x0400_0000, 1 << 8);
        game.bus.write16(0x0400_0008, 1 << 8);
        let mut looks = crate::evidence::look::Looks::default();
        r.frame(&mut game, 7);
        looks.frame(&r, &mut game);
        assert!(r.graphics.is_empty());
        let picture = &looks.pictures[&1];
        assert_eq!(picture.when.frame, 1);
        assert_eq!(picture.boxes, [crate::evidence::look::Rect(16, 0, 24, 8)]);
        assert!(!looks.pictures.contains_key(&2));
    }

    /// `bl` from halfword `at` to halfword `to`.
    fn bl(at: u32, to: u32) -> [u16; 2] {
        let offset = to.wrapping_sub(at + 2);
        [
            0xf000 | (offset >> 11 & 0x7ff) as u16,
            0xf800 | (offset & 0x7ff) as u16,
        ]
    }

    const PUSH_LR: u16 = 0xb500;
    const POP_PC: u16 = 0xbd00;
    const BX_LR: u16 = 0x4770;
    const STAY: u16 = 0xe7fe;

    #[test]
    fn a_call_counts_for_its_caller_and_ends() {
        // 0 calls 1 twice and then 2. 1 calls 2.
        let [a, b] = bl(0x80, 0x90);
        let [c, d] = bl(0x82, 0x90);
        let [e, f] = bl(0x84, 0xa0);
        let [g, h] = bl(0x91, 0xa0);
        let (r, _) = play(
            [
                &[a, b, c, d, e, f, STAY],
                &[PUSH_LR, g, h, POP_PC],
                &[BX_LR],
                &[],
            ],
            None,
        );
        // The first one saves nothing, as it never returns, so the calls
        // start where it did and end it.
        assert_eq!(r.seen[&1].scenes[&(0, 7)].calls, 2);
        assert_eq!(r.seen[&2].scenes[&(0, 7)].calls, 3);
        assert_eq!(r.seen[&2].scenes[&(0, 7)].frames, 1);
        assert_eq!(r.seen[&2].callers[&1], 2);
        assert!(!r.seen.contains_key(&3));
    }

    #[test]
    fn an_interrupt_is_nobodys_call_and_changes_nothing() {
        // 1 waits for the word that 3, the handler, sets; then it calls 2.
        let [a, b] = bl(0x81, 0x90);
        let [c, d] = bl(0x96, 0xa0);
        let handler: Vec<u16> = [
            0xe3a0_1402u32, // mov r1, #0x02000000
            0xe581_1000,    // str r1, [r1]
            0xe280_0c02,    // add r0, r0, #0x200
            0xe3a0_2001,    // mov r2, #1
            0xe1c0_20b2,    // strh r2, [r0, #2]
            0xe12f_ff1e,    // bx lr
        ]
        .into_iter()
        .flat_map(|op| [op as u16, (op >> 16) as u16])
        .collect();
        let (mut r, mut game) = ready(
            [
                &[PUSH_LR, a, b, STAY],
                &[
                    PUSH_LR, 0x2102, 0x0609, 0x6808, 0x2800, 0xd0fc, c, d, POP_PC,
                ],
                &[BX_LR],
                &handler,
            ],
            None,
        );
        game.bus.write32(0x0300_7ffc, ROM + 2 * STARTS[3]);
        game.bus.write16(0x0400_0004, 1 << 3);
        game.bus.write16(0x0400_0200, 1);
        game.bus.write16(0x0400_0208, 1);
        for _ in 0..3 {
            r.frame(&mut game, 7);
        }
        assert!(r.seen[&3].callers.is_empty());
        assert_eq!(hardware::names(r.seen[&3].own), ["interrupts"]);
        assert!(r.interrupted.is_empty());
        assert_eq!(r.seen[&1].scenes[&(0, 7)].calls, 1);
        assert_eq!(r.seen[&2].callers, BTreeMap::from([(1, 1)]));
        let chain: Vec<u16> = r.calls(r.node()).collect();
        assert_eq!(chain, [0]);
    }

    #[test]
    fn a_copy_counts_for_all_that_called_and_knows_its_source() {
        // 0 pushes and calls 1, which calls the BIOS to copy 32 halfwords
        // from 0x08000340 to VRAM.
        let [a, b] = bl(0x81, 0x90);
        let (r, game) = play(
            [
                &[PUSH_LR, a, b, STAY],
                // ldr r1, =0x06000000 at 0x304: pc is 0x124. r0 is one
                // shifted, plus 0x340.
                &[
                    0x4978, 0x2008, 0x0600, 0x23d0, 0x009b, 0x18c0, 0x2220, 0xdf0b, BX_LR,
                ],
                &[],
                &[],
            ],
            None,
        );
        let graphics = Graphics {
            to: To::Background,
            rom: ROM + 0x340,
            packed: false,
        };
        assert_eq!(game.bus.video.vram[..4], [1, 2, 3, 4]);
        assert_eq!(r.graphics[&graphics].bytes, 64);
        assert_eq!(r.graphics[&graphics].requests, [[1, 0]]);
        assert_eq!(r.seen[&0].graphics[&graphics], 1);
        let names = hardware::names(r.seen[&1].own);
        assert_eq!(names, ["background VRAM", "BIOS copy"]);
        assert_eq!(hardware::names(r.seen[&0].through), names);
        assert_eq!(r.seen[&0].own, 0);
        let src = r.shadow.src(0x0600_0010);
        assert_eq!(src.rom, ROM + 0x350);
    }

    #[test]
    fn what_is_noted_in_ram_is_done_for_its_writer() {
        // 1 stores an address in RAM. 2 reads it and copies from there.
        let [a, b] = bl(0x81, 0x90);
        let [c, d] = bl(0x83, 0xa0);
        let (r, _) = play(
            [
                &[PUSH_LR, a, b, c, d, STAY],
                // ldr r1, =0x02000000 at 0x300; r0 = 0x08000340; str.
                &[
                    0x4977, 0x2008, 0x0600, 0x23d0, 0x009b, 0x18c0, 0x6008, BX_LR,
                ],
                // ldr r1 there, pc is 0x144; r0 = [r1]; r1 = VRAM at 0x304.
                &[0x496f, 0x6808, 0x496f, 0x2220, 0xdf0b, BX_LR],
                &[],
            ],
            None,
        );
        let loaded = r.graphics.values().next().unwrap();
        assert_eq!(loaded.requests, [[1, 0]]);
        assert_eq!(hardware::names(r.seen[&1].noted), ["background VRAM"]);
        assert!(r.seen[&2].graphics.is_empty());
    }

    #[test]
    fn a_sprite_is_the_objects_that_asked_for_it() {
        // 1 notes a 5 in RAM for object 1. 2 runs for none: it reads the
        // note, then ROM, and stores to OAM.
        let objects = Objects {
            running: 0x0200_0000,
            kinds: 0x0200_0004,
            slots: 2,
        };
        let [a, b] = bl(0x86, 0x90);
        let [c, d] = bl(0x8a, 0xa0);
        let (r, _) = play(
            [
                // As below, then r0 = -1 and str r0, [r1].
                &[
                    PUSH_LR, 0x497f, 0x2005, 0x80c8, 0x2001, 0x6008, a, b, 0x43c0, 0x6008, c, d,
                    STAY,
                ],
                // r2 = 5; str r2, [r1, #16].
                &[0x2205, 0x610a, BX_LR],
                // ldr r2, [r1, #16]; ldr r3, =0x02000000; r3 = 7 << 24;
                // strh r2, [r3].
                &[0x690a, 0x4b6f, 0x2307, 0x061b, 0x801a, BX_LR],
                &[],
            ],
            Some(objects),
        );
        let by = r.shadow.by(0x0700_0000);
        assert_eq!(r.object(by), Some(Object { slot: 1, kind: 5 }));
        assert_eq!(r.chain(by), [1, 0]);
        assert_eq!(r.seen[&2].kinds, BTreeMap::from([(None, 1)]));
    }

    #[test]
    fn a_function_runs_for_the_object_the_game_says() {
        // 0 makes slot 1 kind 5 and runs it; 1 runs for it.
        let objects = Objects {
            running: 0x0200_0000,
            kinds: 0x0200_0004,
            slots: 2,
        };
        let [a, b] = bl(0x86, 0x90);
        let (r, _) = play(
            [
                // ldr r1, =0x02000000 at 0x300, pc is 0x104; r0 = 5;
                // strh r0, [r1, #6]; r0 = 1; str r0, [r1].
                &[PUSH_LR, 0x497f, 0x2005, 0x80c8, 0x2001, 0x6008, a, b, STAY],
                &[BX_LR],
                &[],
                &[],
            ],
            Some(objects),
        );
        assert_eq!(r.seen[&1].kinds, BTreeMap::from([(Some(5), 1)]));
        assert_eq!(r.seen[&0].kinds, BTreeMap::from([(None, 1)]));
        assert_eq!(r.ran[0][&1], [Some(Object { slot: 1, kind: 5 })]);
        assert_eq!(r.made[&5].by, BTreeMap::from([((vec![0], None), 1)]));
    }
}

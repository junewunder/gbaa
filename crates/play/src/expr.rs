//! What a session names in a running game: a variable by its C name, a
//! field of it, an element, through pointers, `gSaveBlock1Ptr->pos.x`,
//! `gPlayerParty[0].level`, or an address with a type, `0x02000000:u16`;
//! and a condition on one, `gMain.callback2 == CB2_Overworld`.

use codegen::names::{Field, Item, SourceMap};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Memory a [`Place`] is read from.
pub trait Memory {
    fn read8(&self, addr: u32) -> u8;

    fn number(&self, addr: u32, size: u32) -> u32 {
        (0..size.min(4)).fold(0, |n, i| n | (self.read8(addr + i) as u32) << (8 * i))
    }
}

/// Where a value is, and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub addr: u32,
    /// Its C type, qualifiers dropped.
    pub ty: String,
    pub size: u32,
    pub(crate) bits: Option<(u32, u32)>,
    /// The type and field it is, or the global: what its value names go by.
    owner: Option<(String, String)>,
    global: Option<String>,
}

/// The key called `name`, or that was in another map.
pub fn named<'m>(items: &'m BTreeMap<u32, Item>, name: &str) -> Option<(u32, &'m Item)> {
    let is = |item: &Item| item.name == name || item.aka.iter().any(|aka| aka == name);
    items
        .iter()
        .find(|(_, item)| is(item))
        .map(|(&key, item)| (key, item))
}

/// `ty` without `const` and `volatile`.
fn plain(ty: &str) -> String {
    let mut words: Vec<&str> = ty
        .split(' ')
        .filter(|word| !word.is_empty() && *word != "const" && *word != "volatile")
        .collect();
    // `T *const [4]` is an array of pointers.
    for word in &mut words {
        *word = word.strip_suffix("const").unwrap_or(word);
    }
    words.retain(|word| !word.is_empty());
    words.join(" ")
}

/// What a pointer type points at, unless it is a function's.
fn pointee(ty: &str) -> Option<&str> {
    ty.strip_suffix('*').map(str::trim_end)
}

/// An array type's element and length: C reads `T [2][3]` as two of
/// `T [3]`. An array of no known length has length 0. Of those with a `(`,
/// only one of pointers to functions is read, `void (*[4])(void)`.
fn element(ty: &str) -> Option<(String, u32)> {
    if let Some((result, rest)) = ty.split_once("(*[")
        && let Some((n, args)) = rest.split_once("])(")
    {
        return Some((format!("{result}(*)({args}"), n.parse().ok()?));
    }
    let open = ty.find('[')?;
    if ty.contains('(') {
        return None;
    }
    let close = open + ty[open..].find(']')?;
    let rest = ty[close + 1..].trim();
    let of = ty[..open].trim();
    let of = if rest.is_empty() {
        of.to_string()
    } else {
        format!("{of} {rest}")
    };
    Some((of, ty[open + 1..close].trim().parse().unwrap_or(0)))
}

fn size_of(map: &SourceMap, ty: &str) -> u32 {
    if let Some((of, n)) = element(ty) {
        return size_of(map, &of) * n;
    }
    if ty.ends_with('*') || ty.contains('(') {
        return 4;
    }
    if let Some(def) = map.types.get(ty) {
        return def.size;
    }
    match ty {
        "u8" | "s8" | "bool8" | "char" | "signed char" | "unsigned char" => 1,
        "u16" | "s16" | "bool16" | "short" | "short int" | "short unsigned int" => 2,
        "u64" | "s64" | "long long int" | "long long unsigned int" | "double" => 8,
        _ => 4,
    }
}

fn signed(ty: &str) -> bool {
    matches!(
        ty,
        "s8" | "s16" | "s32" | "int" | "short" | "short int" | "long int" | "signed char"
    )
}

/// Memory a read makes sense in: work RAM, I/O, the display's, the ROM.
fn readable(addr: u32) -> bool {
    matches!(addr >> 24, 0x02..=0x0D)
}

fn number(text: &str) -> Option<u32> {
    let (minus, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text),
    };
    let n = match digits.strip_prefix("0x").or(digits.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => digits.parse().ok()?,
    };
    Some(if minus { n.wrapping_neg() } else { n })
}

impl Place {
    fn new(map: &SourceMap, addr: u32, ty: &str) -> Place {
        let ty = plain(ty);
        Place {
            addr,
            size: size_of(map, &ty),
            ty,
            bits: None,
            owner: None,
            global: None,
        }
    }

    /// The value at `text`, found through `mem` as it is now.
    pub fn find(map: &SourceMap, mem: &dyn Memory, text: &str) -> Result<Place, String> {
        let text = text.trim();
        let end = text.find(['.', '[', '-', ':']).unwrap_or(text.len());
        let (head, mut rest) = text.split_at(end);
        let mut here = if let Some(addr) = number(head) {
            let ty = rest.strip_prefix(':').unwrap_or("u32");
            rest = "";
            Place::new(map, addr, ty)
        } else {
            let (addr, item) = named(&map.data, head).ok_or_else(|| unknown(map, head))?;
            let mut place = match &item.proto {
                Some(ty) => Place::new(map, addr, ty),
                None => Place::new(map, addr, &format!("u8 [{}]", item.size.unwrap_or(4))),
            };
            place.global = Some(item.name.clone());
            place
        };
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix('[') {
                let (index, after) = after
                    .split_once(']')
                    .ok_or_else(|| format!("{text}: `[` with no `]`"))?;
                let index = number(index.trim())
                    .ok_or_else(|| format!("{text}: the index {index:?} is not a number"))?;
                here = here.at(map, mem, index, text)?;
                rest = after;
            } else if let Some(after) = rest.strip_prefix("->").or(rest.strip_prefix('.')) {
                let end = after.find(['.', '[', '-']).unwrap_or(after.len());
                here = here.field(map, mem, &after[..end], text)?;
                rest = &after[end..];
            } else {
                return Err(format!("{text}: cannot read {rest:?}"));
            }
        }
        Ok(here)
    }

    /// What a pointer here points at now.
    fn followed(&self, map: &SourceMap, mem: &dyn Memory, text: &str) -> Result<Place, String> {
        let to = mem.number(self.addr, 4);
        match pointee(&self.ty) {
            Some(ty) if readable(to) => Ok(Place::new(map, to, ty)),
            Some(_) => Err(format!("{text}: the pointer is {to:#010x}, nowhere, now")),
            None => Err(format!("{text}: a {} is no pointer", self.ty)),
        }
    }

    fn at(
        &self,
        map: &SourceMap,
        mem: &dyn Memory,
        index: u32,
        text: &str,
    ) -> Result<Place, String> {
        let (first, of, n) = match element(&self.ty) {
            Some((of, n)) => (self.addr, of, n),
            None => {
                let to = self.followed(map, mem, text)?;
                (to.addr, to.ty, 0)
            }
        };
        if n > 0 && index >= n {
            return Err(format!("{text}: index {index} of {n}"));
        }
        let step = size_of(map, &of);
        let addr = first.wrapping_add(index.wrapping_mul(step));
        Ok(Place {
            owner: self.owner.clone(),
            global: self.global.clone(),
            ..Place::new(map, addr, &of)
        })
    }

    fn field(
        &self,
        map: &SourceMap,
        mem: &dyn Memory,
        name: &str,
        text: &str,
    ) -> Result<Place, String> {
        let base = match pointee(&self.ty) {
            Some(_) => self.followed(map, mem, text)?,
            None => self.clone(),
        };
        let def = map
            .types
            .get(&base.ty)
            .ok_or_else(|| format!("{text}: a {} has no fields here", base.ty))?;
        let field = def.fields.iter().find(|f| f.name == name).ok_or_else(|| {
            let has: Vec<&str> = def.fields.iter().map(|f| f.name.as_str()).collect();
            format!("{text}: {} has {}, no {name:?}", base.ty, has.join(", "))
        })?;
        Ok(base.member(map, field))
    }

    fn member(&self, map: &SourceMap, field: &Field) -> Place {
        Place {
            size: field.size,
            bits: field.bits,
            owner: Some((self.ty.clone(), field.name.clone())),
            ..Place::new(map, self.addr + field.off, &field.ty)
        }
    }

    /// The number here, a small signed one sign-extended.
    pub fn number(&self, mem: &dyn Memory) -> u32 {
        let raw = mem.number(self.addr, self.size);
        let (raw, width) = match self.bits {
            Some((low, width)) if width < 32 => ((raw >> low) & ((1 << width) - 1), width),
            _ => (raw, 8 * self.size.clamp(1, 4)),
        };
        if signed(&self.ty) && width < 32 && raw >> (width - 1) & 1 == 1 {
            raw | !0 << width
        } else {
            raw
        }
    }

    fn is_scalar(&self, map: &SourceMap) -> bool {
        element(&self.ty).is_none() && map.types.get(&self.ty).is_none_or(|def| def.kind == "enum")
    }

    fn value_name<'m>(&self, map: &'m SourceMap, n: u32) -> Option<&'m str> {
        let family = map.values.values().find(|family| {
            self.owner
                .as_ref()
                .is_some_and(|owner| family.fields.contains(owner))
                || self.owner.is_none()
                    && self
                        .global
                        .as_ref()
                        .is_some_and(|global| family.globals.contains(global))
        })?;
        let named = family.names.iter().find(|(_, value)| *value == n)?;
        Some(&named.0)
    }

    /// The value in words: a number with its name, a string, or a struct's
    /// fields one level deep.
    pub fn show(&self, map: &SourceMap, mem: &dyn Memory) -> String {
        if self.is_scalar(map) {
            let n = self.number(mem);
            if self.ty.contains('(') || self.ty.ends_with('*') {
                return pointer(map, n);
            }
            let mut out = if signed(&self.ty) {
                format!("{}", n as i32)
            } else {
                format!("{n}")
            };
            if n > 9 {
                let _ = write!(out, " ({n:#x})");
            }
            if let Some(name) = self.value_name(map, n) {
                let _ = write!(out, " {name}");
            }
            return out;
        }
        if let Some((of, n)) = element(&self.ty) {
            let step = size_of(map, &of).max(1);
            if of == "u8"
                && let Some(text) = self.text(map, mem, n)
            {
                return format!("{text:?}");
            }
            let shown = n.clamp(1, 32);
            let one = |i: u32| Place::new(map, self.addr + i * step, &of);
            if !one(0).is_scalar(map) {
                return format!(
                    "{} at {:#010x}: name an element, [0] on",
                    self.ty, self.addr
                );
            }
            let all: Vec<String> = (0..shown)
                .map(|i| match one(i).number(mem) {
                    n if signed(&of) => format!("{}", n as i32),
                    n => format!("{n:#x}"),
                })
                .collect();
            let more = if n > shown { ", …" } else { "" };
            return format!("[{}{more}]", all.join(", "));
        }
        let def = &map.types[&self.ty];
        let mut out = format!("{} at {:#010x}", self.ty, self.addr);
        for field in &def.fields {
            let member = self.member(map, field);
            let value = if member.is_scalar(map) || element(&member.ty).is_some() {
                member.show(map, mem)
            } else {
                format!("{{ {} }}", member.ty)
            };
            let _ = write!(out, "\n    .{} = {value}", field.name);
        }
        out
    }

    /// The game's text in `n` bytes here, when they all are.
    fn text(&self, map: &SourceMap, mem: &dyn Memory, n: u32) -> Option<String> {
        let bytes: Vec<u8> = (0..n.min(codegen::text::MAX_BYTES as u32))
            .map(|i| mem.read8(self.addr + i))
            .collect();
        Some(map.text.as_ref()?.decode(&bytes)?.0)
    }
}

/// An address with the name of what is there.
pub fn pointer(map: &SourceMap, n: u32) -> String {
    match name_at(map, n) {
        Some(name) => format!("{n:#010x} {name}"),
        None => format!("{n:#010x}"),
    }
}

/// The function or datum at or around `addr`, with how far into it.
pub fn name_at(map: &SourceMap, addr: u32) -> Option<String> {
    let inside = |at: u32, size: Option<u64>| {
        u64::from(addr & !1) < u64::from(at) + size.unwrap_or(0).max(4)
    };
    if let Some((&key, item)) = map.functions.range(..=addr | 1).next_back()
        && inside(key & !1, item.size)
    {
        let into = (addr & !1) - (key & !1);
        return Some(match into {
            0 => item.name.clone(),
            into => format!("{}+{into:#x}", item.name),
        });
    }
    let (&at, item) = map.data.range(..=addr).next_back()?;
    inside(at, item.size).then(|| match addr - at {
        0 => item.name.clone(),
        into => format!("{}+{into:#x}", item.name),
    })
}

/// No such name, and the ones that hold the text.
pub fn unknown(map: &SourceMap, name: &str) -> String {
    if map.functions.is_empty() {
        return format!(
            "{name:?}: this game has no names map, so give an address, `0x02000000:u16`"
        );
    }
    let want = name.to_lowercase();
    let near: Vec<&str> = map
        .data
        .values()
        .chain(map.functions.values())
        .map(|item| item.name.as_str())
        .filter(|name| !want.is_empty() && name.to_lowercase().contains(&want))
        .take(8)
        .collect();
    if near.is_empty() {
        format!("nothing in the names map is called {name:?}")
    } else {
        format!(
            "no variable is called {name:?}; near it: {}",
            near.join(", ")
        )
    }
}

/// When to stop, or what to say of a frame: a comparison.
#[derive(Clone, Debug)]
pub struct Condition {
    pub text: String,
    pub(crate) left: String,
    op: Op,
    right: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Le,
    Ge,
    Lt,
    Gt,
    And,
}

impl Condition {
    /// `LEFT OP VALUE`: VALUE a number, a function or datum by name, or a
    /// named value of the map's (`BATTLE_TYPE_DOUBLE`).
    pub fn parse(map: &SourceMap, text: &str) -> Result<Condition, String> {
        const OPS: [(&str, Op); 7] = [
            (" == ", Op::Eq),
            (" != ", Op::Ne),
            (" <= ", Op::Le),
            (" >= ", Op::Ge),
            (" < ", Op::Lt),
            (" > ", Op::Gt),
            (" & ", Op::And),
        ];
        let (left, op, right) = OPS
            .iter()
            .find_map(|&(word, op)| {
                let (left, right) = text.split_once(word)?;
                Some((left.trim(), op, right.trim()))
            })
            .ok_or_else(|| {
                format!("{text:?} is no condition: write `gMain.callback2 == CB2_Overworld`, with one of == != < > <= >= & between spaces")
            })?;
        let right = number(right)
            .or_else(|| Some(named(&map.functions, right).or(named(&map.data, right))?.0))
            .or_else(|| {
                let mut names = map.values.values().flat_map(|family| &family.names);
                Some(names.find(|(name, _)| name == right)?.1)
            })
            .ok_or_else(|| unknown(map, right))?;
        Ok(Condition {
            text: text.trim().to_string(),
            left: left.to_string(),
            op,
            right,
        })
    }

    /// Whether it holds now. A pointer that leads nowhere yet makes it
    /// false: a game sets those up as it goes.
    pub fn holds(&self, map: &SourceMap, mem: &dyn Memory) -> bool {
        let Ok(place) = Place::find(map, mem, &self.left) else {
            return false;
        };
        let (left, right) = (place.number(mem), self.right);
        let order = if signed(&place.ty) {
            (left as i32).cmp(&(right as i32))
        } else {
            left.cmp(&right)
        };
        match self.op {
            Op::Eq => left == right,
            Op::Ne => left != right,
            Op::Le => order.is_le(),
            Op::Ge => order.is_ge(),
            Op::Lt => order.is_lt(),
            Op::Gt => order.is_gt(),
            Op::And => left & right != 0,
        }
    }

    /// Refused now rather than after a minute of play: a name that isn't
    /// there, a field the type lacks.
    pub fn check(&self, map: &SourceMap, mem: &dyn Memory) -> Result<(), String> {
        match Place::find(map, mem, &self.left) {
            Err(why) if !why.contains("nowhere, now") => Err(why),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = r#"
[map]
rom_sha1 = "00"
[functions]
0x08000101 = { name = "CB2_Field", size = 16 }
[data]
0x02000000 = { name = "gMain", size = 12, type = "struct Main" }
0x02000100 = { name = "gParty", size = 8, type = "struct Mon [2]" }
0x02000200 = { name = "gPartyPtr", size = 4, type = "const struct Mon *const" }
0x02000300 = { name = "gGrid", size = 6, type = "u8 [2][3]" }
[types."struct Main"]
kind = "struct"
size = 12
fields = [
  { name = "callback", off = 0, size = 4, type = "void (*)(void)" },
  { name = "low", off = 4, size = 1, type = "u8", bits = [0, 3] },
  { name = "high", off = 4, size = 1, type = "s8", bits = [3, 5] },
  { name = "mode", off = 5, size = 1, type = "u8" },
]
[types."struct Mon"]
kind = "struct"
size = 4
fields = [
  { name = "level", off = 0, size = 1, type = "u8" },
  { name = "x", off = 2, size = 2, type = "s16" },
]
[values."MODE"]
file = "modes.h"
fields = ["struct Main.mode"]
names = [{ name = "MODE_WALK", value = 0 }, { name = "MODE_BIKE", value = 2 }]
"#;

    struct Ram(Vec<u8>);

    impl Memory for Ram {
        fn read8(&self, addr: u32) -> u8 {
            self.0
                .get((addr - 0x0200_0000) as usize)
                .copied()
                .unwrap_or(0)
        }
    }

    fn game() -> (SourceMap, Ram) {
        let mut ram = vec![0; 0x400];
        ram[..6].copy_from_slice(&[0x01, 0x01, 0x00, 0x08, 0b1111_1101, 2]);
        ram[0x100] = 5;
        ram[0x104] = 77;
        ram[0x106..0x108].copy_from_slice(&(-3i16).to_le_bytes());
        ram[0x200..0x204].copy_from_slice(&0x0200_0104u32.to_le_bytes());
        ram[0x305] = 9;
        (SourceMap::from_texts("00", &[MAP]).unwrap(), Ram(ram))
    }

    fn shown(text: &str) -> String {
        let (map, ram) = game();
        match Place::find(&map, &ram, text) {
            Ok(place) => place.show(&map, &ram),
            Err(why) => format!("error: {why}"),
        }
    }

    #[test]
    fn an_element_of_an_array_of_functions_is_a_pointer_to_one() {
        let of = element("void (*[4])(void)");
        assert_eq!(of, Some(("void (*)(void)".into(), 4)));
        assert_eq!(element("void (*)(u8 [4])"), None);
    }

    #[test]
    fn fields_elements_and_pointers_are_followed() {
        assert_eq!(shown("gParty[1].level"), "77 (0x4d)");
        assert_eq!(shown("gParty[1].x"), "-3 (0xfffffffd)");
        assert_eq!(shown("gPartyPtr->level"), "77 (0x4d)");
        assert_eq!(shown("gPartyPtr[0].level"), "77 (0x4d)");
        assert_eq!(shown("gGrid[1][2]"), "9");
        assert_eq!(shown("0x02000104:u8"), "77 (0x4d)");
        assert_eq!(shown("0x02000104"), "4294770765 (0xfffd004d)");
    }

    #[test]
    fn bitfields_names_and_functions_are_told() {
        assert_eq!(shown("gMain.low"), "5");
        assert_eq!(shown("gMain.high"), "-1 (0xffffffff)");
        assert_eq!(shown("gMain.mode"), "2 MODE_BIKE");
        assert_eq!(shown("gMain.callback"), "0x08000101 CB2_Field");
        assert!(shown("gMain").contains("\n    .mode = 2 MODE_BIKE"));
    }

    #[test]
    fn a_wrong_name_says_what_there_is() {
        assert!(shown("party").contains("gParty, gPartyPtr"));
        assert!(shown("gMain.mod").contains("has callback, low, high, mode"));
        assert!(shown("gParty[2]").contains("index 2 of 2"));
        assert!(shown("gMain.mode.x").contains("no fields"));
    }

    #[test]
    fn conditions_compare_with_names_numbers_and_functions() {
        let (map, ram) = game();
        let holds = |text: &str| Condition::parse(&map, text).unwrap().holds(&map, &ram);
        assert!(holds("gMain.callback == CB2_Field"));
        assert!(holds("gMain.mode == MODE_BIKE"));
        assert!(holds("gParty[1].x < 0"));
        assert!(holds("gParty[0].level & 4"));
        assert!(!holds("gParty[0].level > 5"));
        assert!(Condition::parse(&map, "gMain.mode").is_err());
        assert!(Condition::parse(&map, "gMain.mode == NOWHERE").is_err());
        let wrong = Condition::parse(&map, "gMain.nothing == 1").unwrap();
        assert!(wrong.check(&map, &ram).is_err());
    }

    #[test]
    fn code_is_named_by_the_function_it_is_in() {
        let (map, _) = game();
        assert_eq!(name_at(&map, 0x0800_0100).unwrap(), "CB2_Field");
        assert_eq!(name_at(&map, 0x0800_0108).unwrap(), "CB2_Field+0x8");
        assert_eq!(name_at(&map, 0x0800_0110), None);
        assert_eq!(name_at(&map, 0x0200_0102).unwrap(), "gParty+0x2");
    }
}

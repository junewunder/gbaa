//! `route-check --lift-mod-run [--out DIR] [--sides N] REF PROG... ROUTE.toml`:
//! a lift mod's frames beside the stock lift's (`just lift-mod-run`, unit
//! `native/lift-mod-run`; the retired mod view's `--mod-run`, for the
//! lift). REF and each PROG are native programs (each a binary, optionally
//! followed by its flags; `LABEL=` before it names it, else REF is
//! `stock` and the rest `mod`, `mod-2`, …), run headless along the route
//! as the native check runs them ([`crate::native::runner`]), every frame
//! hashed. For each PROG it lists the frames whose pictures differ from
//! REF's, as runs (`31-600`), then runs both again dumping up to N of
//! them (`--sides`, default [`SIDES`]: the first of each run, then spread
//! over the rest) and writes `DIR/<label>/side-N.png` for each: REF, the
//! program, and REF dimmed with the differing pixels in red. For each it
//! prints the differing pixels' bounding box and writes `zoom-N.png`:
//! that box (and a margin of [`MARGIN`]) cut from both, scaled up
//! (native/lift-mod-run-zoom; a 4-digit HUD edit is a few dozen pixels).
//! DIR is `out/lift-mod-run/<route>` unless `--out` says. Several PROGs
//! show a mod and its switch flipped against stock in one run
//! (native/lift-mod-run-ab). Each run also records its RAM
//! (`--native-record`); for each PROG it names the first RAM field to
//! differ from REF's, the frame, and both values
//! (`frame 1661: IWRAM 0x03002ab4 gKirbys[0].base.xspeed: 332 stock, 352
//! mod`, unit `native/lift-mod-run-ram-field`), by the names files a lift
//! of the route's ROM takes by default (`$GBAA_DATA/names` and the repo's
//! `names/`, walked as the per-function check's `ram_name` walks them),
//! and the first differing byte before it if no name holds that one (the
//! stack). A view, not a check: it fails only when a program can't run.

use crate::native::runner;
use crate::{Stop, Stop::*};
use codegen::names::{SourceMap, files_for, sha1_hex};
use codegen::native::fn_check_names::{Place, RamNames};
use native_record::{Reader, Region};
use route::{Route, Vars};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};

/// The gap between panels, in pixels, and its grey.
const GAP: usize = 4;
const GAP_GREY: u8 = 0x40;

/// How many side-by-side PNGs to write unless `--sides` says.
pub const SIDES: usize = 16;

/// Pixels of context kept around the differing pixels' box in a zoom.
const MARGIN: u32 = 4;

/// A zoom's panels are scaled up to about this many pixels on their
/// longer side, by a whole factor of 1 to [`ZOOM_MAX`].
const ZOOM_TO: u32 = 240;
const ZOOM_MAX: u32 = 16;

/// The programs' labels and commands: `LABEL=CMD`, or by place `stock`,
/// `mod`, `mod-2`, …. A label is a file name: no `/`, `.`, space or `=`.
pub fn labelled(progs: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (i, p) in progs.iter().enumerate() {
        let (l, c) = match p.split_once('=') {
            Some((l, c)) if !l.is_empty() && !l.contains(['/', ' ', '.']) => {
                (l.to_string(), c.to_string())
            }
            _ => (
                match i {
                    0 => "stock".to_string(),
                    1 => "mod".to_string(),
                    _ => format!("mod-{i}"),
                },
                p.clone(),
            ),
        };
        if out.iter().any(|(o, _)| *o == l) {
            return Err(format!("two programs are labelled {l}"));
        }
        out.push((l, c));
    }
    Ok(out)
}

pub fn run(
    progs: &[(String, String)],
    out: Option<&Path>,
    sides: usize,
    route: &str,
    vars: &Vars,
) -> Result<String, Stop> {
    let r = Route::read(Path::new(route), vars).map_err(Bad)?;
    if r.state.is_some() {
        return Err(Bad(format!(
            "{route} starts from a save state, which a native program can't load"
        )));
    }
    let [(rl, rc), rest @ ..] = progs else {
        return Err(Bad("no programs".into()));
    };
    if rest.is_empty() {
        return Err(Bad("only a reference: nothing to compare it with".into()));
    }
    let name = Path::new(route)
        .file_stem()
        .map_or(String::new(), |s| s.to_string_lossy().into_owned());
    let out = out.map_or_else(
        || PathBuf::from("out/lift-mod-run").join(&name),
        Path::to_path_buf,
    );
    if out.exists() {
        std::fs::remove_dir_all(&out).map_err(|e| Unrun(format!("{}: {e}", out.display())))?;
    }
    std::fs::create_dir_all(&out).map_err(|e| Unrun(format!("{}: {e}", out.display())))?;
    let map = names(&r.rom, &vars.data);
    let data = map.as_ref().map(SourceMap::data_sizes).unwrap_or_default();
    let ram_names = RamNames::new(&data, map.as_ref().map(|m| &m.typed));
    runner(&out, rl, rc, &r, &[], true)?;
    let hr = hashes(&out.join(format!("{rl}-hashes.txt")))?;
    let mut lines = Vec::new();
    for (l, c) in rest {
        let mut says = compare(&out, (rl, rc, &hr), (l, c), sides, &r)?;
        let rec = |l: &str| out.join(format!("{l}.rec"));
        let ram = first_ram(&rec(rl), &rec(l), (rl, l), &ram_names)?;
        for m in &ram.lines {
            println!("{l}: {m}");
        }
        says += &format!("; {}", ram.summary);
        // A record is the RAM of every frame: hundreds of MB on a long route.
        let _ = std::fs::remove_file(rec(l));
        let line = format!("{l} against {rl}: {says}");
        println!("{name}: {line}");
        lines.push(line);
    }
    let _ = std::fs::remove_file(out.join(format!("{rl}.rec")));
    Ok(lines.join("; "))
}

/// The names files a lift of `rom` takes by default (gbaa-lift's
/// `--names`: `DATA/names`, then the repo's `names/` over it). None, with
/// a line saying why, when they can't be read: the RAM goes unnamed.
fn names(rom: &Path, data: &str) -> Option<SourceMap> {
    let load = || -> Result<SourceMap, String> {
        let bytes = std::fs::read(rom).map_err(|e| format!("{}: {e}", rom.display()))?;
        let sha = sha1_hex(&bytes);
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../names");
        let mut files = Vec::new();
        for d in [Path::new(data).join("names"), repo] {
            files.extend(files_for(&d, &sha).map_err(|e| format!("{}: {e}", d.display()))?);
        }
        SourceMap::load(&sha, &files)
    };
    load()
        .inspect_err(|e| println!("RAM unnamed: the names files: {e}"))
        .ok()
}

/// What [`first_ram`] found: lines to print and a summary for the result.
struct RamDiff {
    lines: Vec<String>,
    summary: String,
}

/// How many more named places differing in the first named frame to list.
const ALSO: usize = 8;

/// The first RAM (EWRAM, IWRAM) to differ between two records, frame by
/// frame: the first differing byte, and the first a name holds with both
/// sides' values and the other named places that frame changes.
fn first_ram(
    a: &Path,
    b: &Path,
    (la, lb): (&str, &str),
    names: &RamNames,
) -> Result<RamDiff, Stop> {
    let open = |p: &Path| Reader::open(p).map_err(|e| Unrun(format!("{}: {e}", p.display())));
    let (mut ra, mut rb) = (open(a)?, open(b)?);
    let read_err = |p: &Path, e: std::io::Error| Unrun(format!("{}: {e}", p.display()));
    let mut lines = Vec::new();
    let mut first_byte = None;
    loop {
        let fa = ra.read_frame().map_err(|e| read_err(a, e))?;
        let fb = rb.read_frame().map_err(|e| read_err(b, e))?;
        let (Some(fa), Some(fb)) = (fa, fb) else {
            break;
        };
        let f = fa.frame;
        let differ = ram_differ(fa, fb);
        if differ.is_empty() {
            continue;
        }
        let bytes = |r: &native_record::Frame, p: &Place| -> Vec<u8> {
            let (reg, o) = region_of(p.start);
            let n = p.size.max(1) as usize;
            r.region(reg).get(o..o + n).unwrap_or(&[0; 4][..n]).to_vec()
        };
        // Each named place differing this frame, once, by address.
        let mut places: Vec<Place> = Vec::new();
        for &x in &differ {
            if let Some(p) = names.name(x)
                && places
                    .last()
                    .is_none_or(|q| q.start != p.start || q.path != p.path)
            {
                places.push(p);
            }
        }
        if first_byte.is_none() {
            let x = differ[0];
            let (reg, o) = region_of(x);
            let (va, vb) = (fa.region(reg)[o], fb.region(reg)[o]);
            let say = format!(
                "RAM first differs at frame {f}: {} {x:#010x}{}: {va:#04x} {la}, {vb:#04x} {lb}",
                region_name(reg),
                names
                    .name(x)
                    .map_or(" (no name holds it)".into(), |p| format!(" in {}", p.path))
            );
            lines.push(say);
            first_byte = Some((f, x));
        }
        let Some(p) = places.first() else {
            continue;
        };
        let (reg, _) = region_of(p.start);
        let (va, vb) = (value(&bytes(fa, p), p), value(&bytes(fb, p), p));
        let head = format!(
            "{} {:#010x} {}: {va} {la}, {vb} {lb}",
            region_name(reg),
            p.start,
            p.path
        );
        lines.push(format!("first RAM field to differ: frame {f}: {head}"));
        if places.len() > 1 {
            let more: Vec<String> = places[1..]
                .iter()
                .take(ALSO)
                .map(|p| {
                    format!(
                        "{} ({} {la}, {} {lb})",
                        p.path,
                        value(&bytes(fa, p), p),
                        value(&bytes(fb, p), p)
                    )
                })
                .collect();
            let rest = places.len() - 1 - more.len();
            lines.push(format!(
                "frame {f} also changes {}{}",
                more.join(", "),
                if rest > 0 {
                    format!(" and {rest} more named places")
                } else {
                    String::new()
                }
            ));
        }
        return Ok(RamDiff {
            lines,
            summary: format!("first RAM field to differ: frame {f}: {head}"),
        });
    }
    let summary = match first_byte {
        None => "RAM never differs".to_string(),
        Some((f, x)) => {
            format!("RAM first differs at frame {f} ({x:#010x}), where no name holds a byte")
        }
    };
    if first_byte.is_some() {
        lines.push(summary.clone());
    }
    Ok(RamDiff { lines, summary })
}

/// The RAM addresses whose bytes differ between two frames' records, in
/// order (EWRAM, then IWRAM).
fn ram_differ(a: &native_record::Frame, b: &native_record::Frame) -> Vec<u32> {
    let mut out = Vec::new();
    for reg in [Region::Ewram, Region::Iwram] {
        let (x, y) = (a.region(reg), b.region(reg));
        if x == y {
            continue;
        }
        out.extend(
            x.iter()
                .zip(y)
                .enumerate()
                .filter(|(_, (p, q))| p != q)
                .map(|(i, _)| reg.base() + i as u32),
        );
    }
    out
}

/// The RAM region holding address `x` and its offset in it.
fn region_of(x: u32) -> (Region, usize) {
    let reg = if x >= Region::Iwram.base() {
        Region::Iwram
    } else {
        Region::Ewram
    };
    (reg, (x - reg.base()) as usize % reg.size())
}

fn region_name(r: Region) -> &'static str {
    match r {
        Region::Ewram => "EWRAM",
        _ => "IWRAM",
    }
}

/// A place's value in its bytes: an integer in decimal (signed if its
/// type is), else the byte in hex.
fn value(bytes: &[u8], p: &Place) -> String {
    match (p.size, p.signed) {
        (1, false) => bytes[0].to_string(),
        (1, true) => (bytes[0] as i8).to_string(),
        (2, false) => u16::from_le_bytes([bytes[0], bytes[1]]).to_string(),
        (2, true) => i16::from_le_bytes([bytes[0], bytes[1]]).to_string(),
        (4, s) => {
            let w = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if s {
                (w as i32).to_string()
            } else {
                w.to_string()
            }
        }
        _ => format!("{:#04x}", bytes[0]),
    }
}

/// One program's frames against the reference's (its label, command and
/// hashes): what differs, with its PNGs in `out/<label>/`.
fn compare(
    out: &Path,
    (rl, rc, hr): (&str, &str, &BTreeMap<u64, String>),
    (l, c): (&str, &str),
    sides: usize,
    r: &Route,
) -> Result<String, Stop> {
    let name = l;
    runner(out, l, c, r, &[], true)?;
    let hm = hashes(&out.join(format!("{l}-hashes.txt")))?;
    let frames = r.frames();
    let differ: Vec<u64> = (1..=frames)
        .filter(|f| !hr.contains_key(f) || hr.get(f) != hm.get(f))
        .collect();
    if let Some(f) = differ
        .iter()
        .find(|f| !hr.contains_key(f) || !hm.contains_key(f))
    {
        return Err(Fail(format!(
            "frame {f}: {} presented no such frame ({} hashes)",
            if hr.contains_key(f) { l } else { rl },
            out.display()
        )));
    }
    if differ.is_empty() {
        return Ok(format!("no frame differs, of {frames}"));
    }
    let runs = ranges(&differ);
    println!(
        "{name}: {} of {frames} frames differ from {rl}'s: {}",
        differ.len(),
        runs.join(", ")
    );
    let pick = picks(&differ, sides);
    let at: Vec<String> = pick.iter().map(u64::to_string).collect();
    let dir = out.join(l);
    let (ds, dm) = (dir.join(rl), dir.join(l));
    let with_dump = |cmd: &str, dir: &Path| {
        format!(
            "{cmd} --dump-at {} --dump-dir {}",
            at.join(","),
            dir.display()
        )
    };
    if !pick.is_empty() {
        runner(
            out,
            &format!("{l}-{rl}-dump"),
            &with_dump(rc, &ds),
            r,
            &[],
            false,
        )?;
        runner(out, &format!("{l}-dump"), &with_dump(c, &dm), r, &[], false)?;
    }
    for &f in &pick {
        let png = format!("frame-{f}.png");
        let (ws, hgt, ps) = read(&ds.join(&png))?;
        let (wm, hm, pm) = read(&dm.join(&png))?;
        if (ws, hgt) != (wm, hm) {
            return Err(Unrun(format!(
                "frame {f}: {rl} is {ws}x{hgt} but {l} {wm}x{hm}"
            )));
        }
        let n = ps
            .chunks(3)
            .zip(pm.chunks(3))
            .filter(|(a, b)| a != b)
            .count();
        let side = dir.join(format!("side-{f}.png"));
        let (w, h, px) = side_by_side(ws, hgt, &ps, &pm);
        write(&side, w, h, &px)?;
        println!("{name} frame {f}: {n} pixels differ: {}", side.display());
        if let Some(b) = bbox(ws, hgt, &ps, &pm) {
            let z = dir.join(format!("zoom-{f}.png"));
            let (zw, zh, zx, k) = zoom(ws, hgt, &ps, &pm, b);
            write(&z, zw, zh, &zx)?;
            let (x0, y0, x1, y1) = b;
            println!(
                "{name} frame {f}: they differ in x {x0}-{x1}, y {y0}-{y1} ({}x{}): {} at {k}x",
                x1 - x0 + 1,
                y1 - y0 + 1,
                z.display()
            );
        }
    }
    Ok(format!(
        "{} of {frames} frames differ: {}; side-by-side PNGs of {} in {}",
        differ.len(),
        runs.join(", "),
        pick.len(),
        dir.display()
    ))
}

/// The box holding every pixel where two `w`x`h` RGB images differ:
/// `(x0, y0, x1, y1)`, inclusive. None when they are the same.
fn bbox(w: u32, h: u32, a: &[u8], b: &[u8]) -> Option<(u32, u32, u32, u32)> {
    let mut bx: Option<(u32, u32, u32, u32)> = None;
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 3) as usize;
            if a[i..i + 3] != b[i..i + 3] {
                bx = Some(match bx {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    bx
}

/// Box `b` grown by [`MARGIN`] (inside the frame), cut from stock and the
/// mod and scaled up by a whole factor, side by side with a grey gap: the
/// zoom's width, height, bytes and factor.
fn zoom(
    w: u32,
    h: u32,
    stock: &[u8],
    modded: &[u8],
    b: (u32, u32, u32, u32),
) -> (u32, u32, Vec<u8>, u32) {
    let x0 = b.0.saturating_sub(MARGIN);
    let y0 = b.1.saturating_sub(MARGIN);
    let x1 = (b.2 + MARGIN).min(w - 1);
    let y1 = (b.3 + MARGIN).min(h - 1);
    let (cw, ch) = (x1 - x0 + 1, y1 - y0 + 1);
    let k = (ZOOM_TO / cw.max(ch)).clamp(1, ZOOM_MAX);
    let (pw, ph) = (cw * k, ch * k);
    let wide = 2 * pw + GAP as u32;
    let mut px = Vec::with_capacity((wide * ph * 3) as usize);
    for y in 0..ph {
        let sy = y0 + y / k;
        for (n, img) in [stock, modded].into_iter().enumerate() {
            if n == 1 {
                px.extend([GAP_GREY; 3 * GAP]);
            }
            for x in 0..pw {
                let i = ((sy * w + x0 + x / k) * 3) as usize;
                px.extend(&img[i..i + 3]);
            }
        }
    }
    (wide, ph, px, k)
}

/// A `--frame-hashes` file's hashes by frame.
fn hashes(path: &Path) -> Result<BTreeMap<u64, String>, Stop> {
    let text =
        std::fs::read_to_string(path).map_err(|e| Unrun(format!("{}: {e}", path.display())))?;
    let mut m = BTreeMap::new();
    for l in text.lines() {
        let mut w = l.split_whitespace();
        if let (Some("frame"), Some(n), Some("hash"), Some(h)) =
            (w.next(), w.next(), w.next(), w.next())
            && let Ok(n) = n.parse()
        {
            m.insert(n, h.to_string());
        }
    }
    Ok(m)
}

/// Sorted frames as runs: `31-40`, `52`.
fn ranges(frames: &[u64]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < frames.len() {
        let mut j = i;
        while j + 1 < frames.len() && frames[j + 1] == frames[j] + 1 {
            j += 1;
        }
        out.push(if i == j {
            frames[i].to_string()
        } else {
            format!("{}-{}", frames[i], frames[j])
        });
        i = j + 1;
    }
    out
}

/// Up to `n` of the sorted frames `differ` to draw: the first of each run,
/// then the rest spread evenly over what's left; sorted.
fn picks(differ: &[u64], n: usize) -> Vec<u64> {
    let mut pick: Vec<u64> = differ
        .iter()
        .enumerate()
        .filter(|&(i, &f)| i == 0 || differ[i - 1] + 1 != f)
        .map(|(_, &f)| f)
        .take(n)
        .collect();
    let rest: Vec<u64> = differ
        .iter()
        .copied()
        .filter(|f| !pick.contains(f))
        .collect();
    let room = n - pick.len();
    if rest.len() <= room {
        pick.extend(&rest);
    } else {
        pick.extend((1..=room).map(|k| rest[k * rest.len() / room - 1]));
    }
    pick.sort_unstable();
    pick
}

/// Stock, the mod, and stock dimmed with the differing pixels in red, as
/// one RGB image with a grey gap between panels: its width, height and
/// bytes.
fn side_by_side(w: u32, h: u32, stock: &[u8], modded: &[u8]) -> (u32, u32, Vec<u8>) {
    let (w, h) = (w as usize, h as usize);
    let wide = 3 * w + 2 * GAP;
    let mut px = Vec::with_capacity(wide * h * 3);
    let gap = [GAP_GREY; 3 * GAP];
    for y in 0..h {
        let row = |p: &[u8]| -> Vec<u8> { p[y * w * 3..(y + 1) * w * 3].to_vec() };
        let (s, m) = (row(stock), row(modded));
        px.extend(&s);
        px.extend(gap);
        px.extend(&m);
        px.extend(gap);
        for (a, b) in s.chunks(3).zip(m.chunks(3)) {
            if a == b {
                let grey = ((a[0] as u32 + a[1] as u32 + a[2] as u32) / 9 + 40) as u8;
                px.extend([grey; 3]);
            } else {
                px.extend([255, 0, 0]);
            }
        }
    }
    (wide as u32, h as u32, px)
}

/// An RGB PNG's width, height and bytes.
fn read(path: &Path) -> Result<(u32, u32, Vec<u8>), Stop> {
    let err = |e: &dyn std::fmt::Display| Unrun(format!("{}: {e}", path.display()));
    let mut dec = png::Decoder::new(BufReader::new(File::open(path).map_err(|e| err(&e))?));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().map_err(|e| err(&e))?;
    let mut buf = vec![0; r.output_buffer_size().ok_or_else(|| err(&"too large"))?];
    let info = r.next_frame(&mut buf).map_err(|e| err(&e))?;
    if info.color_type != png::ColorType::Rgb {
        return Err(err(&"not an RGB image"));
    }
    buf.truncate(info.buffer_size());
    Ok((info.width, info.height, buf))
}

fn write(path: &Path, w: u32, h: u32, px: &[u8]) -> Result<(), Stop> {
    let err = |e: &dyn std::fmt::Display| Unrun(format!("{}: {e}", path.display()));
    let mut enc = png::Encoder::new(
        BufWriter::new(File::create(path).map_err(|e| err(&e))?),
        w,
        h,
    );
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| err(&e))?;
    wr.write_image_data(px).map_err(|e| err(&e))?;
    wr.finish().map_err(|e| err(&e))
}

#[cfg(test)]
mod tests {
    use super::{
        GAP, GAP_GREY, MARGIN, RamNames, bbox, first_ram, labelled, picks, ranges, side_by_side,
        zoom,
    };
    use native_record::{Frame, Region, Writer};
    use std::collections::BTreeMap;

    #[test]
    fn the_first_named_ram_field_to_differ_with_both_values() {
        let text = r#"[map]
rom_sha1 = "0000000000000000000000000000000000000000"
[data]
0x03001000 = { name = "gKirbys", size = 8, type = "struct Kirby [2]" }
[types."struct Kirby"]
kind = "struct"
size = 4
fields = [
  { name = "hp", off = 0, size = 2, type = "u16" },
  { name = "xspeed", off = 2, size = 2, type = "s16" },
]
"#;
        let m = codegen::names::SourceMap::from_texts(
            "0000000000000000000000000000000000000000",
            &[text],
        )
        .unwrap();
        let data = m.data_sizes();
        let names = RamNames::new(&data, Some(&m.typed));
        let dir = std::env::temp_dir().join(format!("lift-mod-run-ram-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Frame 1 the same; frame 2 the stack (unnamed) differs; frame 3
        // gKirbys[1].xspeed (332 against -20) and gKirbys[0].hp too.
        let write = |p: &std::path::Path, speed: i16, hp: u16| {
            let mut w = Writer::create(p).unwrap();
            let mut f = Frame::new();
            for n in 1..=3u64 {
                f.frame = n;
                if n >= 2 {
                    f.region_mut(Region::Iwram)[0x7f00] = speed as u8;
                }
                if n == 3 {
                    let i = f.region_mut(Region::Iwram);
                    i[0x1006..0x1008].copy_from_slice(&speed.to_le_bytes());
                    i[0x1000..0x1002].copy_from_slice(&hp.to_le_bytes());
                }
                w.write(&f).unwrap();
            }
            w.flush().unwrap();
        };
        let (a, b) = (dir.join("stock.rec"), dir.join("mod.rec"));
        write(&a, 332, 5);
        write(&b, -20, 6);
        let got = first_ram(&a, &b, ("stock", "mod"), &names)
            .ok()
            .expect("records read");
        assert_eq!(
            got.summary,
            "first RAM field to differ: frame 3: IWRAM 0x03001000 gKirbys[0].hp: 5 stock, 6 mod"
        );
        assert_eq!(
            got.lines,
            [
                "RAM first differs at frame 2: IWRAM 0x03007f00 (no name holds it): 0x4c stock, 0xec mod",
                "first RAM field to differ: frame 3: IWRAM 0x03001000 gKirbys[0].hp: 5 stock, 6 mod",
                "frame 3 also changes gKirbys[1].xspeed (332 stock, -20 mod)",
            ]
        );
        // No names: the first byte alone.
        let none = BTreeMap::new();
        let bare = RamNames::new(&none, None);
        write(&a, 1, 1);
        write(&b, 1, 1);
        let same = first_ram(&a, &b, ("stock", "mod"), &bare)
            .ok()
            .expect("records read");
        assert_eq!(same.summary, "RAM never differs");
        assert!(same.lines.is_empty());
        write(&b, 2, 1);
        let got = first_ram(&a, &b, ("stock", "mod"), &bare)
            .ok()
            .expect("records read");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            got.summary,
            "RAM first differs at frame 2 (0x03007f00), where no name holds a byte"
        );
    }

    #[test]
    fn programs_take_a_label_or_one_by_place() {
        let p = |v: &[&str]| labelled(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let got = p(&["bin/a --x=1", "set=bin/b", "bin/c"]).unwrap();
        let want = [
            ("stock", "bin/a --x=1"),
            ("set", "bin/b"),
            ("mod-2", "bin/c"),
        ];
        for ((l, c), (wl, wc)) in got.iter().zip(want) {
            assert_eq!((l.as_str(), c.as_str()), (wl, wc));
        }
        assert!(p(&["a", "stock=b"]).is_err());
    }

    #[test]
    fn the_box_holds_every_differing_pixel() {
        // 4x3 images: (1, 0) and (2, 2) differ.
        let a = vec![0u8; 4 * 3 * 3];
        let mut b = a.clone();
        b[3] = 1;
        b[(2 * 4 + 2) * 3 + 2] = 9;
        assert_eq!(bbox(4, 3, &a, &b), Some((1, 0, 2, 2)));
        assert_eq!(bbox(4, 3, &a, &a), None);
    }

    #[test]
    fn the_zoom_scales_the_box_and_its_margin() {
        // A 40x30 frame differing at one pixel, (20, 10): the box grows
        // to 9x9, scaled by 240 / 9 = 26, held to 16.
        let (w, h) = (40u32, 30u32);
        let a = vec![0u8; (w * h * 3) as usize];
        let mut b = a.clone();
        let i = ((10 * w + 20) * 3) as usize;
        b[i..i + 3].copy_from_slice(&[255, 255, 255]);
        let (zw, zh, px, k) = zoom(w, h, &a, &b, (20, 10, 20, 10));
        let side = (2 * MARGIN + 1) * 16;
        assert_eq!((zw, zh, k), (2 * side + GAP as u32, side, 16));
        assert_eq!(px.len(), (zw * zh * 3) as usize);
        // The mod's panel has the white pixel in its middle, 16x16.
        let at = |x: u32, y: u32| {
            let i = ((y * zw + x) * 3) as usize;
            px[i]
        };
        let m = side + GAP as u32;
        assert_eq!(at(m + MARGIN * 16, MARGIN * 16), 255);
        assert_eq!(at(m + MARGIN * 16 + 15, MARGIN * 16 + 15), 255);
        assert_eq!(at(m + MARGIN * 16 + 16, MARGIN * 16), 0);
        assert_eq!(at(MARGIN * 16, MARGIN * 16), 0);
        // A box at the frame's corner keeps the margin inside it.
        let (zw, zh, _, k) = zoom(w, h, &a, &a, (0, 0, 0, 0));
        assert_eq!((zw, zh, k), (2 * 5 * 16 + GAP as u32, 5 * 16, 16));
    }

    #[test]
    fn frames_list_as_runs() {
        assert_eq!(ranges(&[3, 4, 5, 9, 11, 12]), ["3-5", "9", "11-12"]);
        assert!(ranges(&[]).is_empty());
    }

    #[test]
    fn picks_take_each_run_first_then_spread() {
        // One run of 570: its first, then 15 more spread over the rest.
        let all: Vec<u64> = (31..=600).collect();
        let p = picks(&all, 16);
        assert_eq!(p.len(), 16);
        assert_eq!(p[0], 31);
        assert!(*p.last().unwrap() > 560);
        // Fewer than asked: all of them.
        assert_eq!(picks(&[5, 9], 16), [5, 9]);
        // More runs than room: the first runs' starts.
        assert_eq!(picks(&[1, 3, 5, 7], 2), [1, 3]);
        assert!(picks(&[1, 2], 0).is_empty());
    }

    #[test]
    fn three_panels_with_the_difference_in_red() {
        // 2x1 images: the second pixel differs.
        let stock = [10, 10, 10, 1, 2, 3];
        let modded = [10, 10, 10, 9, 9, 9];
        let (w, h, px) = side_by_side(2, 1, &stock, &modded);
        assert_eq!((w, h), (6 + 2 * GAP as u32, 1));
        assert_eq!(px.len(), w as usize * 3);
        assert_eq!(&px[..6], &stock);
        assert_eq!(&px[6..6 + 3 * GAP], &[GAP_GREY; 3 * GAP]);
        let m = 6 + 3 * GAP;
        assert_eq!(&px[m..m + 6], &modded);
        let d = m + 6 + 3 * GAP;
        assert_eq!(&px[d..d + 3], &[43; 3]);
        assert_eq!(&px[d + 3..d + 6], &[255, 0, 0]);
    }
}

//! A game's own prototype file (unit `native/lift-proto-overrides`;
//! docs/native-port-design.md, "Signatures"): `mods/<game>/protos.toml`,
//! a test program's `protos/<name>.toml`, passed as `gbaa-lift --protos
//! FILE`.
//!
//! ```toml
//! [[proto]]
//! fn = "step_world"          # a name the names files give, or a key: 0x080003c5
//! proto = "void step_world(struct Ctx *ctx, struct Body *bodies)"
//! why = "n is always 4: the rewrite drops it"
//! ```
//!
//! Each is read as the names files' prototype of its function and wins
//! over theirs (and their other forms). It sets the function's shape as
//! any prototype does ([`super::shape`]), but a refusal (the summaries
//! prove it wrong) fails the lift and names the read
//! ([`super::Holes::proto_overrides`]): someone asked for that shape.

/// Which function an entry names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FnRef {
    Key(u32),
    Name(String),
}

/// One `[[proto]]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Override {
    pub func: FnRef,
    pub proto: String,
    pub why: String,
}

/// The file's entries, in order.
pub fn parse(text: &str) -> Result<Vec<Override>, String> {
    let t: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
    let mut out = Vec::new();
    for (k, v) in &t {
        if k != "proto" {
            return Err(format!("{k}: not a protos file's table ([[proto]] only)"));
        }
        let list = v.as_array().ok_or("proto: not a list of tables")?;
        for e in list {
            let e = e.as_table().ok_or("proto: not a table")?;
            for k in e.keys() {
                if !matches!(k.as_str(), "fn" | "proto" | "why") {
                    return Err(format!("proto: {k}: not fn, proto or why"));
                }
            }
            let s = |k: &str| -> Result<String, String> {
                e.get(k)
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .ok_or(format!("proto: missing {k} (a string)"))
            };
            let func = match e.get("fn") {
                Some(toml::Value::Integer(i)) => FnRef::Key(*i as u32),
                Some(toml::Value::String(n)) => FnRef::Name(n.clone()),
                _ => return Err("proto: missing fn (a name or a key)".into()),
            };
            let proto = s("proto")?;
            if crate::saves::proto_name(&proto).is_none() {
                return Err(format!("proto: {proto:?}: no function name before its '('"));
            }
            let why = s("why")?;
            if why.trim().is_empty() {
                return Err("proto: why is empty".into());
            }
            out.push(Override { func, proto, why });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_by_name_and_by_key() {
        let t = "[[proto]]\nfn = \"step\"\nproto = \"void step(u32 a)\"\nwhy = \"w\"\n\
                 [[proto]]\nfn = 0x08000101\nproto = \"u32 f(void)\"\nwhy = \"x\"\n";
        let o = parse(t).unwrap();
        assert_eq!(o[0].func, FnRef::Name("step".into()));
        assert_eq!(o[1].func, FnRef::Key(0x0800_0101));
        assert_eq!(o[1].proto, "u32 f(void)");
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        assert!(parse("[[proto]]\nfn = \"a\"\nproto = \"void a(void)\"\n").is_err());
        assert!(parse("[[proto]]\nfn = \"a\"\nproto = \"no parens\"\nwhy = \"w\"\n").is_err());
        assert!(parse("[[proto]]\nproto = \"void a(void)\"\nwhy = \"w\"\n").is_err());
        assert!(
            parse("[[proto]]\nfn = \"a\"\nproto = \"void a(void)\"\nwhy = \"w\"\nx = 1\n").is_err()
        );
        assert!(parse("[[standin]]\nentry = 1\n").is_err());
    }
}

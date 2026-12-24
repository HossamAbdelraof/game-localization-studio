//! Unreal `.locres` v2/v3 parser and hash-preserving rebuilder.
use crate::pak::{Cur, write_fstring};
use std::collections::HashMap;

const MAGIC: [u8; 16] = [
    0x0e, 0x14, 0x74, 0x75, 0x67, 0x4a, 0x03, 0xfc, 0x4a, 0x15, 0x90, 0x9d, 0xc3, 0x37, 0x7f, 0x1b,
];

pub struct LocRes<'a> {
    prefix: &'a [u8],
    /// Full key (`namespace::key`) and the index of its string.
    keys: Vec<(String, usize)>,
    strings: Vec<(String, i32)>,
}

impl<'a> LocRes<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, String> {
        let mut cur = Cur::new(data, 0);
        if cur.take(16)? != MAGIC {
            return Err("not a supported .locres file".into());
        }
        let version = cur.u8()?;
        if !matches!(version, 2 | 3) {
            return Err(format!("unsupported .locres version {version}"));
        }
        let strings_at = usize::try_from(cur.u64()?).map_err(|_| "corrupt .locres")?;
        cur.u32()?;
        let mut keys = Vec::new();
        for _ in 0..cur.u32()? {
            cur.u32()?;
            let namespace = cur.fstring()?;
            for _ in 0..cur.u32()? {
                cur.u32()?;
                let key = cur.fstring()?;
                cur.u32()?;
                let index = cur.i32()?;
                let full = if namespace.is_empty() { key } else { format!("{namespace}::{key}") };
                keys.push((full, usize::try_from(index).unwrap_or(usize::MAX)));
            }
        }
        let mut cur = Cur::new(data, strings_at);
        let mut strings = Vec::new();
        for _ in 0..cur.u32()? {
            strings.push((cur.fstring()?, cur.i32()?));
        }
        Ok(Self { prefix: &data[..strings_at], keys, strings })
    }

    pub fn lines(&self) -> impl Iterator<Item = (&str, &str)> {
        self.keys.iter().filter_map(|(key, index)| {
            self.strings.get(*index).map(|(text, _)| (key.as_str(), text.as_str()))
        })
    }

    pub fn rebuild(&self, updates: &HashMap<&str, String>) -> Vec<u8> {
        let mut strings: Vec<(&str, i32)> =
            self.strings.iter().map(|(text, refs)| (text.as_str(), *refs)).collect();
        for (key, index) in &self.keys {
            if let (Some(text), Some(slot)) = (updates.get(key.as_str()), strings.get_mut(*index)) {
                slot.0 = text;
            }
        }
        let mut out = self.prefix.to_vec();
        out.extend((strings.len() as u32).to_le_bytes());
        for (text, refs) in strings {
            write_fstring(&mut out, text);
            out.extend(refs.to_le_bytes());
        }
        out
    }
}

#[cfg(test)]
pub(crate) fn sample(lines: &[(&str, &str)]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.push(2);
    out.extend(0u64.to_le_bytes());
    out.extend((lines.len() as u32).to_le_bytes());
    out.extend(1u32.to_le_bytes());
    out.extend(7u32.to_le_bytes());
    write_fstring(&mut out, "");
    out.extend((lines.len() as u32).to_le_bytes());
    for (index, (key, _)) in lines.iter().enumerate() {
        out.extend(9u32.to_le_bytes());
        write_fstring(&mut out, key);
        out.extend(5u32.to_le_bytes());
        out.extend((index as u32).to_le_bytes());
    }
    let at = out.len() as u64;
    out[17..25].copy_from_slice(&at.to_le_bytes());
    out.extend((lines.len() as u32).to_le_bytes());
    for (_, text) in lines {
        write_fstring(&mut out, text);
        out.extend(1i32.to_le_bytes());
    }
    out
}

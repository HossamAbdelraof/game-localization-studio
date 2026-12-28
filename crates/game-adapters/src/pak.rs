//! Unreal Engine `.pak` index reader (v3-v11) and uncompressed v7 `~mods` writer.
use sha1::{Digest, Sha1};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const MAGIC: u32 = 0x5A6F_12E1;
const MAX_INDEX_BYTES: u64 = 1 << 30;

/// Bounds-checked little-endian reader; damaged files must fail, not panic.
pub(crate) struct Cur<'a> {
    pub data: &'a [u8],
    pub pos: usize,
}

impl<'a> Cur<'a> {
    pub fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }
    pub fn take(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(len).ok_or("corrupt data")?;
        let out = self.data.get(self.pos..end).ok_or("unexpected end of data")?;
        self.pos = end;
        Ok(out)
    }
    pub fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    pub fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    pub fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub fn fstring(&mut self) -> Result<String, String> {
        let len = self.i32()?;
        let text = if len < 0 {
            let raw = self.take(len.unsigned_abs() as usize * 2)?;
            let units: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            String::from_utf8_lossy(self.take(len as usize)?).into_owned()
        };
        Ok(text.trim_end_matches('\0').to_owned())
    }
}

pub(crate) fn write_fstring(out: &mut Vec<u8>, text: &str) {
    if text.is_empty() {
        out.extend(0i32.to_le_bytes());
    } else if text.is_ascii() {
        out.extend((text.len() as i32 + 1).to_le_bytes());
        out.extend(text.as_bytes());
        out.push(0);
    } else {
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        out.extend((-(units.len() as i32)).to_le_bytes());
        out.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    }
}

#[derive(Clone, Debug)]
pub struct PakEntry {
    offset: u64,
    pub uncompressed_size: u64,
    encrypted: bool,
}

pub struct PakReader {
    file: File,
    version: u32,
    pub mount_point: String,
    methods: Vec<String>,
    pub entries: BTreeMap<String, PakEntry>,
}

fn read_at(file: &mut File, offset: u64, len: u64) -> Result<Vec<u8>, String> {
    if len > MAX_INDEX_BYTES {
        return Err("pak section is too large".into());
    }
    file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    file.take(len).read_to_end(&mut out).map_err(|e| e.to_string())?;
    if out.len() as u64 != len {
        return Err("unexpected end of pak".into());
    }
    Ok(out)
}

fn normalize(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches('/').to_owned()
}

impl PakReader {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        let tail_len = size.min(256);
        let tail = read_at(&mut file, size - tail_len, tail_len)?;
        let at = tail
            .windows(4)
            .rposition(|w| w == MAGIC.to_le_bytes())
            .ok_or("not an Unreal pak")?;
        let mut footer = Cur::new(&tail, at + 4);
        let version = footer.u32()?;
        let (index_offset, index_size) = (footer.u64()?, footer.u64()?);
        footer.take(20)?;
        if version >= 4 && at >= 1 && tail[at - 1] != 0 {
            return Err("encrypted pak".into());
        }
        let mut methods = vec![String::new()];
        if version >= 8 {
            while let Ok(raw) = footer.take(32) {
                let name = raw.split(|b| *b == 0).next().unwrap_or_default();
                if !name.is_empty() {
                    methods.push(String::from_utf8_lossy(name).into_owned());
                }
            }
        } else {
            methods.extend(["Zlib".into(), "Gzip".into(), "Custom".into()]);
        }
        let index = read_at(&mut file, index_offset, index_size)?;
        let mut cur = Cur::new(&index, 0);
        let mount_point = cur.fstring()?;
        let count = cur.i32()?;
        let mut reader = Self { file, version, mount_point, methods, entries: BTreeMap::new() };
        if version >= 10 {
            reader.read_directory_index(cur)?;
        } else {
            reader.read_legacy_index(cur, count)?;
        }
        Ok(reader)
    }

    fn read_legacy_index(&mut self, mut cur: Cur, count: i32) -> Result<(), String> {
        for _ in 0..count {
            let name = normalize(&cur.fstring()?);
            let (offset, _size, uncompressed_size) = (cur.u64()?, cur.u64()?, cur.u64()?);
            let method = cur.u32()?;
            cur.take(20)?;
            if self.version >= 3 && method != 0 {
                let blocks = cur.u32()? as usize;
                cur.take(blocks.checked_mul(16).ok_or("corrupt pak index")?)?;
            }
            let encrypted = self.version >= 4 && cur.u8()? & 1 != 0;
            if self.version >= 4 {
                cur.u32()?;
            }
            self.entries.insert(name, PakEntry { offset, uncompressed_size, encrypted });
        }
        Ok(())
    }

    fn read_directory_index(&mut self, mut cur: Cur) -> Result<(), String> {
        cur.u64()?; // path hash seed
        if cur.i32()? != 0 {
            cur.take(8 + 8 + 20)?;
        }
        if cur.i32()? == 0 {
            return Err("pak has no directory index".into());
        }
        let (offset, size) = (cur.u64()?, cur.u64()?);
        cur.take(20)?;
        let encoded_len = cur.i32()?.max(0) as usize;
        let encoded = cur.take(encoded_len)?;
        let directory = read_at(&mut self.file, offset, size)?;
        let mut dir = Cur::new(&directory, 0);
        for _ in 0..dir.i32()? {
            let folder = dir.fstring()?;
            for _ in 0..dir.i32()? {
                let name = dir.fstring()?;
                let Ok(at) = usize::try_from(dir.i32()?) else { continue };
                let mut entry = Cur::new(encoded, at);
                let flags = entry.u32()?;
                let mut number = |bit: u32| -> Result<u64, String> {
                    if flags >> bit & 1 != 0 { entry.u32().map(u64::from) } else { entry.u64() }
                };
                let (offset, uncompressed_size) = (number(31)?, number(30)?);
                let encrypted = flags >> 22 & 1 != 0;
                self.entries.insert(
                    normalize(&format!("{folder}{name}")),
                    PakEntry { offset, uncompressed_size, encrypted },
                );
            }
        }
        Ok(())
    }

    pub fn read(&mut self, name: &str) -> Result<Vec<u8>, String> {
        let entry = self.entries.get(name).cloned().ok_or_else(|| format!("not in pak: {name}"))?;
        if entry.encrypted {
            return Err(format!("encrypted inside the pak: {name}"));
        }
        let header = read_at(&mut self.file, entry.offset, 48)?;
        let method = Cur::new(&header, 24).u32()? as usize;
        let mut data_at = entry.offset + 48;
        let mut blocks = Vec::new();
        if method != 0 && self.version >= 3 {
            let count = Cur::new(&read_at(&mut self.file, data_at, 4)?, 0).u32()?;
            let raw = read_at(&mut self.file, data_at + 4, u64::from(count) * 16)?;
            let mut cur = Cur::new(&raw, 0);
            for _ in 0..count {
                blocks.push((cur.u64()?, cur.u64()?));
            }
        }
        if self.version >= 4 {
            data_at += 5;
        }
        if method == 0 {
            return read_at(&mut self.file, data_at, entry.uncompressed_size);
        }
        let name_of = self.methods.get(method).map(String::as_str).unwrap_or("unknown");
        if name_of.eq_ignore_ascii_case("oodle") {
            return Err(format!("compressed with Oodle, which is not supported (only zlib or uncompressed paks): {name}"));
        }
        if !name_of.eq_ignore_ascii_case("zlib") {
            return Err(format!("unsupported pak compression ({name_of}): {name}"));
        }
        let mut out = Vec::new();
        for (start, end) in blocks {
            let base = if self.version >= 5 { entry.offset } else { 0 };
            let len = end.checked_sub(start).ok_or("corrupt pak block")?;
            let chunk = read_at(&mut self.file, base + start, len)?;
            flate2::read::ZlibDecoder::new(&chunk[..])
                .take(entry.uncompressed_size + 1)
                .read_to_end(&mut out)
                .map_err(|e| format!("{name}: {e}"))?;
        }
        if out.len() as u64 != entry.uncompressed_size {
            return Err(format!("corrupt pak entry: {name}"));
        }
        Ok(out)
    }
}

/// Build an uncompressed v7 pak that Unreal loads from `Paks/~mods/*_P.pak`.
pub fn write_pak(files: &BTreeMap<String, Vec<u8>>, mount_point: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut index = Vec::new();
    write_fstring(&mut index, mount_point);
    index.extend((files.len() as i32).to_le_bytes());
    for (name, data) in files {
        let offset = out.len() as u64;
        let mut record = Vec::new();
        record.extend((data.len() as u64).to_le_bytes());
        record.extend((data.len() as u64).to_le_bytes());
        record.extend(0u32.to_le_bytes());
        record.extend(Sha1::digest(data));
        record.extend([0u8; 5]); // flags and compression block size
        out.extend(0u64.to_le_bytes());
        out.extend(&record);
        out.extend(data);
        write_fstring(&mut index, &normalize(name));
        index.extend(offset.to_le_bytes());
        index.extend(&record);
    }
    let index_offset = out.len() as u64;
    out.extend(&index);
    out.extend([0u8; 17]); // encryption key guid and encrypted-index flag
    out.extend(MAGIC.to_le_bytes());
    out.extend(7u32.to_le_bytes());
    out.extend(index_offset.to_le_bytes());
    out.extend((index.len() as u64).to_le_bytes());
    out.extend(Sha1::digest(&index));
    out
}

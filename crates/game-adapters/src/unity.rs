//! Unity text: TextAssets inside serialized files (2017.1 and later) and LZ4
//! bundles, including the encrypted sheets of Hollow Knight: Silksong.
use crate::pak::Cur;
use aes::{
    Aes256, Block,
    cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit},
};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const SILKSONG_KEY: &[u8; 32] = b"UKu52ePUBwetZ9wNX88o54dnfKRu0T1l";
const MAX_META_BYTES: u64 = 256 << 20;
const MAX_TEXT_BYTES: usize = 32 << 20;
const MAX_BUNDLE_BYTES: u64 = 2 << 30;
const TEXT_ASSET: i32 = 49;
pub(crate) const MONO_BEHAVIOUR: i32 = 114;

fn be32(data: &[u8], at: usize) -> Result<u32, String> {
    let raw = data.get(at..at + 4).ok_or("unexpected end of data")?;
    Ok(u32::from_be_bytes(raw.try_into().unwrap()))
}

fn be64(data: &[u8], at: usize) -> Result<u64, String> {
    Ok((be32(data, at)? as u64) << 32 | be32(data, at + 4)? as u64)
}

pub(crate) struct Object {
    pub id: i64,
    pub class: i32,
    /// Where the object's position is stored in the object table.
    entry: usize,
    start: u64,
    size: usize,
}

/// Object table of a serialized file (`.assets`, or a `CAB-…` in a bundle).
pub(crate) struct Assets {
    version: u32,
    data_offset: u64,
    pub objects: Vec<Object>,
}

type ReadAt<'a> = dyn FnMut(u64, usize) -> Result<Vec<u8>, String> + 'a;

fn slice(data: &[u8], at: u64, len: usize) -> Result<Vec<u8>, String> {
    let at = usize::try_from(at).map_err(|e| e.to_string())?;
    let end = at.checked_add(len).ok_or("corrupt data")?;
    Ok(data.get(at..end).ok_or("unexpected end of data")?.to_vec())
}

impl Assets {
    fn read(read: &mut ReadAt) -> Result<Self, String> {
        let head = read(0, 20)?;
        let version = be32(&head, 8)?;
        if !(17..=30).contains(&version) {
            return Err(format!("unsupported Unity file version {version}"));
        }
        let (start, endian, data_offset) = if version >= 22 {
            let head = read(0, 48)?;
            (48, head[16], be64(&head, 32)?)
        } else {
            (20, head[16], be32(&head, 12)? as u64)
        };
        if endian != 0 || data_offset > MAX_META_BYTES {
            return Err("unsupported Unity file layout".into());
        }
        let meta = read(0, data_offset as usize)?;
        let text_end = meta.get(start..).and_then(|m| m.iter().position(|b| *b == 0)).ok_or("corrupt data")?;
        let mut cur = Cur::new(&meta, start + text_end + 1);
        cur.u32()?; // target platform
        let has_tree = cur.u8()? != 0;
        let mut classes = Vec::new();
        for _ in 0..cur.u32()? {
            let class = cur.i32()?;
            cur.take(3)?; // stripped flag and script index
            cur.take(if class == MONO_BEHAVIOUR || class < 0 { 32 } else { 16 })?;
            if has_tree {
                let (nodes, strings) = (cur.u32()? as usize, cur.u32()? as usize);
                cur.take(nodes * if version >= 19 { 32 } else { 24 } + strings)?;
                if version >= 21 {
                    let dependencies = cur.u32()? as usize;
                    cur.take(dependencies * 4)?;
                }
            }
            classes.push(class);
        }
        let mut objects = Vec::new();
        for _ in 0..cur.u32()? {
            cur.pos = cur.pos.next_multiple_of(4);
            let id = cur.u64()? as i64;
            let entry = cur.pos;
            let start = if version >= 22 { cur.u64()? } else { cur.u32()? as u64 };
            let size = cur.u32()? as usize;
            let class = *classes.get(cur.u32()? as usize).ok_or("corrupt object table")?;
            objects.push(Object { id, class, entry, start, size });
        }
        Ok(Self { version, data_offset, objects })
    }

    pub fn parse(data: &[u8]) -> Result<Self, String> {
        Self::read(&mut |at, len| slice(data, at, len))
    }

    pub fn object<'a>(&self, data: &'a [u8], object: &Object) -> Result<&'a [u8], String> {
        let start = (self.data_offset + object.start) as usize;
        data.get(start..start + object.size).ok_or_else(|| "object is outside the file".into())
    }

    /// Appends the new content and points the object at it. Everything else
    /// keeps its place, so the patch in the pack stays small.
    pub fn replace(&self, data: &mut Vec<u8>, object: &Object, content: &[u8]) -> Result<(), String> {
        let offset = self.data_offset as usize;
        let start = (data.len() - offset).next_multiple_of(16);
        data.resize(offset + start, 0);
        data.extend(content);
        let size = u32::try_from(content.len()).map_err(|e| e.to_string())?.to_le_bytes();
        let total = data.len();
        let at = object.entry;
        if self.version >= 22 {
            data[at..at + 8].copy_from_slice(&(start as u64).to_le_bytes());
            data[at + 8..at + 12].copy_from_slice(&size);
            data[24..32].copy_from_slice(&(total as u64).to_be_bytes());
        } else {
            let (start, total) = (u32::try_from(start), u32::try_from(total));
            data[at..at + 4].copy_from_slice(&start.map_err(|e| e.to_string())?.to_le_bytes());
            data[at + 4..at + 8].copy_from_slice(&size);
            data[4..8].copy_from_slice(&total.map_err(|e| e.to_string())?.to_be_bytes());
        }
        Ok(())
    }

    /// TextAssets as `(unique name, content, object index)`.
    fn texts(&self, read: &mut ReadAt, seen: &mut HashMap<String, usize>) -> Vec<(String, String, usize)> {
        let mut found = Vec::new();
        for (index, object) in self.objects.iter().enumerate() {
            if object.class != TEXT_ASSET || object.size > MAX_TEXT_BYTES {
                continue;
            }
            let Ok(raw) = read(self.data_offset + object.start, object.size) else { continue };
            let Ok((name, script)) = text_asset(&raw) else { continue };
            let count = seen.entry(name.clone()).or_default();
            *count += 1;
            let name = if *count == 1 { name } else { format!("{name}#{count}") };
            found.push((name, script, index));
        }
        found
    }
}

/// Fails for binary TextAssets, which hold no text to translate.
fn text_asset(raw: &[u8]) -> Result<(String, String), String> {
    let mut cur = Cur::new(raw, 0);
    let mut string = || {
        let len = cur.u32()? as usize;
        let text = std::str::from_utf8(cur.take(len)?).map_err(|e| e.to_string())?.to_owned();
        cur.pos = cur.pos.next_multiple_of(4);
        Ok::<_, String>(text)
    };
    Ok((string()?, string()?))
}

pub(crate) fn push_string(out: &mut Vec<u8>, text: &str) {
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(text.as_bytes());
    out.resize(out.len().next_multiple_of(4), 0);
}

fn decrypt(script: &str) -> Option<String> {
    let mut raw = BASE64_STANDARD.decode(script.trim()).ok()?;
    if raw.is_empty() || raw.len() % 16 != 0 {
        return None;
    }
    let cipher = Aes256::new(SILKSONG_KEY.into());
    for chunk in raw.chunks_exact_mut(16) {
        let mut block = Block::try_from(&*chunk).ok()?;
        cipher.decrypt_block(&mut block);
        chunk.copy_from_slice(&block);
    }
    let padding = *raw.last()? as usize;
    raw.truncate(raw.len().checked_sub(padding).filter(|_| (1..=16).contains(&padding))?);
    String::from_utf8(raw).ok()
}

fn encrypt(text: &str) -> String {
    let mut raw = text.as_bytes().to_vec();
    let padding = 16 - raw.len() % 16;
    raw.resize(raw.len() + padding, padding as u8);
    let cipher = Aes256::new(SILKSONG_KEY.into());
    for chunk in raw.chunks_exact_mut(16) {
        let mut block = Block::try_from(&*chunk).expect("chunks hold 16 bytes");
        cipher.encrypt_block(&mut block);
        chunk.copy_from_slice(&block);
    }
    BASE64_STANDARD.encode(raw)
}

/// UnityFS archive; written back uncompressed.
pub(crate) struct Bundle {
    head: Vec<u8>,
    version: u32,
    flags: u32,
    hash: Vec<u8>,
    pub files: Vec<(String, u32, Vec<u8>)>,
}

impl Bundle {
    pub fn is(data: &[u8]) -> bool {
        data.starts_with(b"UnityFS\0")
    }

    pub fn parse(data: &[u8]) -> Result<Self, String> {
        fn text(data: &[u8], at: &mut usize) -> Result<String, String> {
            let rest = data.get(*at..).ok_or("unexpected end of data")?;
            let len = rest.iter().position(|b| *b == 0).ok_or("corrupt bundle")?;
            *at += len + 1;
            Ok(String::from_utf8_lossy(&rest[..len]).into_owned())
        }
        fn unpack(raw: &[u8], size: usize, kind: u32) -> Result<Vec<u8>, String> {
            match kind {
                0 => Ok(raw.to_vec()),
                2 | 3 if size as u64 <= MAX_BUNDLE_BYTES => {
                    lz4_flex::block::decompress(raw, size).map_err(|e| e.to_string())
                }
                _ => Err("the bundle uses LZMA compression".into()),
            }
        }
        if !Self::is(data) {
            return Err("not a Unity bundle".into());
        }
        let version = be32(data, 8)?;
        let mut at = 12;
        text(data, &mut at)?;
        text(data, &mut at)?;
        let head = data[..at].to_vec();
        let packed = be32(data, at + 8)? as usize;
        let unpacked = be32(data, at + 12)? as usize;
        let flags = be32(data, at + 16)?;
        at += 20;
        if version >= 7 {
            at = at.next_multiple_of(16);
        }
        let info_at = if flags & 0x80 != 0 {
            data.len().checked_sub(packed).ok_or("corrupt bundle")?
        } else {
            at += packed;
            at - packed
        };
        if flags & 0x200 != 0 {
            at = at.next_multiple_of(16);
        }
        let info = unpack(&slice(data, info_at as u64, packed)?, unpacked, flags & 0x3f)?;
        let hash = slice(&info, 0, 16)?;
        let blocks = be32(&info, 16)? as usize;
        let mut pos = 20;
        let mut stream = Vec::new();
        for _ in 0..blocks {
            let (size, packed) = (be32(&info, pos)? as usize, be32(&info, pos + 4)? as usize);
            let kind = be32(&info, pos + 6)? & 0x3f; // the low half is a 16-bit flag field
            stream.extend(unpack(&slice(data, at as u64, packed)?, size, kind)?);
            if stream.len() as u64 > MAX_BUNDLE_BYTES {
                return Err("the bundle is too large".into());
            }
            at += packed;
            pos += 10;
        }
        let count = be32(&info, pos)?;
        pos += 4;
        let mut files = Vec::new();
        for _ in 0..count {
            let (start, size, kind) = (be64(&info, pos)?, be64(&info, pos + 8)?, be32(&info, pos + 16)?);
            pos += 20;
            let name = text(&info, &mut pos)?;
            files.push((name, kind, slice(&stream, start, size as usize)?));
        }
        Ok(Self { head, version, flags, hash, files })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut stream = Vec::new();
        let mut nodes = Vec::new();
        for (name, kind, content) in &self.files {
            stream.resize(stream.len().next_multiple_of(16), 0);
            nodes.extend((stream.len() as u64).to_be_bytes());
            nodes.extend((content.len() as u64).to_be_bytes());
            nodes.extend(kind.to_be_bytes());
            nodes.extend(name.as_bytes());
            nodes.push(0);
            stream.extend(content);
        }
        let mut info = self.hash.clone();
        info.extend(1u32.to_be_bytes());
        info.extend((stream.len() as u32).to_be_bytes());
        info.extend((stream.len() as u32).to_be_bytes());
        info.extend(0u16.to_be_bytes());
        info.extend((self.files.len() as u32).to_be_bytes());
        info.extend(nodes);

        let mut out = self.head.clone();
        let size_at = out.len();
        out.extend(0u64.to_be_bytes());
        out.extend((info.len() as u32).to_be_bytes());
        out.extend((info.len() as u32).to_be_bytes());
        out.extend((0x40 | self.flags & 0x200).to_be_bytes());
        if self.version >= 7 {
            out.resize(out.len().next_multiple_of(16), 0);
        }
        out.extend(info);
        if self.flags & 0x200 != 0 {
            out.resize(out.len().next_multiple_of(16), 0);
        }
        out.extend(stream);
        let total = (out.len() as u64).to_be_bytes();
        out[size_at..size_at + 8].copy_from_slice(&total);
        out
    }
}

/// Every readable TextAsset of an `.assets` file or bundle, decrypted.
pub(crate) fn read_texts(path: &Path) -> Result<Vec<(String, String)>, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let mut magic = [0; 8];
    file.read_exact(&mut magic).map_err(|e| e.to_string())?;
    let mut seen = HashMap::new();
    let found = if Bundle::is(&magic) {
        if size > MAX_BUNDLE_BYTES {
            return Err("the bundle is too large".into());
        }
        let bundle = Bundle::parse(&std::fs::read(path).map_err(|e| e.to_string())?)?;
        let mut found = Vec::new();
        for (.., content) in &bundle.files {
            if let Ok(assets) = Assets::parse(content) {
                found.extend(assets.texts(&mut |at, len| slice(content, at, len), &mut seen));
            }
        }
        found
    } else {
        // Only the object table and the TextAssets are read: these files can be huge.
        let mut read = |at: u64, len: usize| {
            if at.checked_add(len as u64).is_none_or(|end| end > size) {
                return Err("unexpected end of data".to_owned());
            }
            let mut out = vec![0; len];
            file.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
            file.read_exact(&mut out).map_err(|e| e.to_string())?;
            Ok(out)
        };
        Assets::read(&mut read)?.texts(&mut read, &mut seen)
    };
    Ok(found
        .into_iter()
        .map(|(name, script, _)| (name, decrypt(&script).unwrap_or(script)))
        .collect())
}

/// Replace TextAssets by name. Every name must exist.
pub(crate) fn rewrite(original: &[u8], edits: &HashMap<String, String>) -> Result<Vec<u8>, String> {
    fn apply(
        data: &mut Vec<u8>, seen: &mut HashMap<String, usize>, edits: &HashMap<String, String>,
    ) -> Result<usize, String> {
        let assets = Assets::parse(data)?;
        let found = assets.texts(&mut |at, len| slice(data, at, len), seen);
        let mut done = 0;
        for (unique, script, index) in found {
            let Some(text) = edits.get(&unique) else { continue };
            let encrypted = decrypt(&script).is_some();
            let object = &assets.objects[index];
            let (name, _) = text_asset(assets.object(data, object)?)?;
            let mut content = Vec::new();
            push_string(&mut content, &name);
            push_string(&mut content, &if encrypted { encrypt(text) } else { text.clone() });
            assets.replace(data, object, &content)?;
            done += 1;
        }
        Ok(done)
    }
    let mut seen = HashMap::new();
    let (out, done) = if Bundle::is(original) {
        let mut bundle = Bundle::parse(original)?;
        let mut done = 0;
        for (.., content) in &mut bundle.files {
            if Assets::parse(content).is_ok() {
                done += apply(content, &mut seen, edits)?;
            }
        }
        (bundle.write(), done)
    } else {
        let mut data = original.to_vec();
        let done = apply(&mut data, &mut seen, edits)?;
        (data, done)
    };
    if done != edits.len() {
        return Err("the game has no text in the language to replace; choose another one".into());
    }
    Ok(out)
}

/// A small serialized file holding the given TextAssets.
#[cfg(test)]
pub(crate) fn sample(version: u32, texts: &[(&str, &str)]) -> Vec<u8> {
    let start = if version >= 22 { 48 } else { 20 };
    let mut meta = vec![0; start];
    meta.extend(b"2020.3.1f1\0");
    meta.extend(19u32.to_le_bytes());
    meta.push(0);
    meta.extend(1u32.to_le_bytes());
    meta.extend(TEXT_ASSET.to_le_bytes());
    meta.extend([0; 3 + 16]);
    meta.extend((texts.len() as u32).to_le_bytes());
    let mut data = Vec::new();
    for (index, (name, script)) in texts.iter().enumerate() {
        let mut content = Vec::new();
        push_string(&mut content, name);
        push_string(&mut content, script);
        meta.resize(meta.len().next_multiple_of(4), 0);
        meta.extend((index as u64 + 1).to_le_bytes());
        if version >= 22 {
            meta.extend((data.len() as u64).to_le_bytes());
        } else {
            meta.extend((data.len() as u32).to_le_bytes());
        }
        meta.extend((content.len() as u32).to_le_bytes());
        meta.extend(0u32.to_le_bytes());
        data.extend(content);
    }
    meta.extend([0; 12]);
    meta.resize(meta.len().next_multiple_of(16), 0);
    let (offset, total) = (meta.len(), meta.len() + data.len());
    meta[8..12].copy_from_slice(&version.to_be_bytes());
    if version >= 22 {
        meta[24..32].copy_from_slice(&(total as u64).to_be_bytes());
        meta[32..40].copy_from_slice(&(offset as u64).to_be_bytes());
    } else {
        meta[4..8].copy_from_slice(&(total as u32).to_be_bytes());
        meta[12..16].copy_from_slice(&(offset as u32).to_be_bytes());
    }
    meta.extend(data);
    meta
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(label: &str, data: &[u8]) -> Vec<(String, String)> {
        let path = std::env::temp_dir().join(format!("gtl-unity-{label}-{}", std::process::id()));
        std::fs::write(&path, data).unwrap();
        let texts = read_texts(&path);
        std::fs::remove_file(path).unwrap();
        texts.unwrap()
    }

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn text_assets_are_replaced_in_old_and_new_file_versions() {
        for version in [17, 21, 22] {
            let original = sample(version, &[("en", "{\"a\":\"Hi\"}"), ("ru", "{\"a\":\"Да\"}"), ("en", "x")]);
            let edits = HashMap::from([("ru".to_owned(), "{\"a\":\"أهلاً يا صديقي\"}".to_owned())]);
            let new = rewrite(&original, &edits).unwrap();
            let expected = [("en", "{\"a\":\"Hi\"}"), ("ru", "{\"a\":\"أهلاً يا صديقي\"}"), ("en#2", "x")];
            assert_eq!(read(&format!("v{version}"), &new), pairs(&expected));
            assert!(rewrite(&original, &HashMap::from([("fr".to_owned(), String::new())])).is_err());
        }
        assert!(Assets::parse(&sample(22, &[("a", "b")])[..60]).is_err());
    }

    #[test]
    fn encrypted_sheets_stay_encrypted() {
        let sheet = encrypt("<entries><entry name=\"A\">Hi</entry></entries>");
        let original = sample(22, &[("RU_UI", &sheet)]);
        assert!(read("enc1", &original)[0].1.starts_with("<entries>"));
        let edits = HashMap::from([("RU_UI".to_owned(), "<entries/>".to_owned())]);
        let new = rewrite(&original, &edits).unwrap();
        assert!(!new.windows(10).any(|w| w == b"<entries/>"));
        assert_eq!(read("enc2", &new), pairs(&[("RU_UI", "<entries/>")]));
    }

    #[test]
    fn bundles_are_read_from_lz4_and_written_back() {
        let content = sample(22, &[("en", "{\"a\":\"Hi\"}")]);
        let bundle = Bundle {
            head: b"UnityFS\0\0\0\0\x085.x.x\x002022.3.1f1\0".to_vec(),
            version: 8, flags: 0x240, hash: vec![0; 16],
            files: vec![("CAB-1".into(), 4, content), ("CAB-1.resS".into(), 0, vec![7; 33])],
        };
        let plain = bundle.write();
        let parsed = Bundle::parse(&plain).unwrap();
        assert_eq!(parsed.files, bundle.files);
        let edits = HashMap::from([("en".to_owned(), "{\"a\":\"أهلاً\"}".to_owned())]);
        let new = rewrite(&plain, &edits).unwrap();
        assert_eq!(read("bundle", &new), pairs(&[("en", "{\"a\":\"أهلاً\"}")]));
        assert_eq!(Bundle::parse(&new).unwrap().files[1], bundle.files[1]);
    }
}

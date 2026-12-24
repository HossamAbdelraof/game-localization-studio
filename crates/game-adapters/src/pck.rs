//! Godot `.pck` archives (formats 1 to 3).
use crate::pak::Cur;
use md5::{Digest, Md5};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
};

pub(crate) struct Entry {
    pub path: String,
    /// Where the entry's offset is stored in the archive.
    at: u64,
    offset: u64,
    size: u64,
}

/// Returns the entries and the base their stored offsets count from.
fn directory<R: Read + Seek>(file: &mut R) -> Result<(Vec<Entry>, u64), String> {
    fn take<R: Read>(file: &mut R, len: usize) -> Result<Vec<u8>, String> {
        let mut out = vec![0; len];
        file.read_exact(&mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }
    let head = take(file, 20)?;
    let mut cur = Cur::new(&head, 4);
    let version = cur.u32()?;
    if !head.starts_with(b"GDPC") || !(1..=3).contains(&version) {
        return Err("unsupported Godot archive".into());
    }
    let mut base = 0;
    if version >= 2 {
        let raw = take(file, 12)?;
        let mut cur = Cur::new(&raw, 0);
        if cur.u32()? & 1 != 0 {
            return Err("the Godot archive is encrypted".into());
        }
        base = cur.u64()?;
    }
    if version == 3 {
        let at = Cur::new(&take(file, 8)?, 0).u64()?;
        file.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
    } else {
        take(file, 64)?;
    }
    let count = Cur::new(&take(file, 4)?, 0).u32()?;
    let mut entries = Vec::new();
    for _ in 0..count {
        let len = Cur::new(&take(file, 4)?, 0).u32()? as usize;
        if len > 4096 {
            return Err("corrupt Godot archive".into());
        }
        let path = String::from_utf8_lossy(&take(file, len)?).trim_end_matches('\0').to_owned();
        let at = file.stream_position().map_err(|e| e.to_string())?;
        let raw = take(file, if version >= 2 { 36 } else { 32 })?;
        let mut cur = Cur::new(&raw, 0);
        let (offset, size) = (cur.u64()?, cur.u64()?);
        let encrypted = version >= 2 && raw[32] & 1 != 0;
        if !encrypted {
            entries.push(Entry { path, at, offset: base + offset, size });
        }
    }
    Ok((entries, base))
}

pub(crate) fn entries(path: &Path) -> Result<Vec<Entry>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    Ok(directory(&mut BufReader::new(file))?.0)
}

pub(crate) fn read(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let entry = entries(path)?.into_iter().find(|e| e.path == name).ok_or("file is not in the archive")?;
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(entry.offset)).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    file.take(entry.size).read_to_end(&mut out).map_err(|e| e.to_string())?;
    if out.len() as u64 != entry.size {
        return Err("unexpected end of data".into());
    }
    Ok(out)
}

/// Appends the new contents and points their entries at them.
pub(crate) fn rewrite(original: &[u8], edits: &HashMap<String, Vec<u8>>) -> Result<Vec<u8>, String> {
    let (entries, base) = directory(&mut std::io::Cursor::new(original))?;
    let mut out = original.to_vec();
    for (name, content) in edits {
        let entry = entries
            .iter()
            .find(|e| e.path == *name)
            .ok_or("the game has no text in the language to replace; choose another one")?;
        out.resize(out.len().next_multiple_of(32), 0);
        let at = entry.at as usize;
        let offset = out.len() as u64 - base;
        out[at..at + 8].copy_from_slice(&offset.to_le_bytes());
        out[at + 8..at + 16].copy_from_slice(&(content.len() as u64).to_le_bytes());
        out[at + 16..at + 32].copy_from_slice(&Md5::digest(content));
        out.extend(content);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) fn sample(version: u32, files: &[(&str, &str)]) -> Vec<u8> {
    let mut out = b"GDPC".to_vec();
    out.extend(version.to_le_bytes());
    out.extend([0; 12]);
    let base = if version >= 2 { 1024u64 } else { 0 };
    if version >= 2 {
        out.extend(0u32.to_le_bytes());
        out.extend(base.to_le_bytes());
    }
    if version == 3 {
        out.extend(200u64.to_le_bytes());
        out.resize(200, 0);
    } else {
        out.extend([0; 64]);
    }
    out.extend((files.len() as u32).to_le_bytes());
    let mut data: Vec<u8> = Vec::new();
    for (path, content) in files {
        let padded = path.len().next_multiple_of(4);
        out.extend((padded as u32).to_le_bytes());
        out.extend(path.as_bytes());
        out.resize(out.len() + padded - path.len(), 0);
        out.extend((1024 - base + data.len() as u64).to_le_bytes());
        out.extend((content.len() as u64).to_le_bytes());
        out.extend([0; 16]);
        if version >= 2 {
            out.extend(0u32.to_le_bytes());
        }
        data.extend(content.as_bytes());
    }
    out.resize(1024, 0);
    out.extend(data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_replaced_in_every_archive_format() {
        for version in 1..=3 {
            let original = sample(version, &[("res://en.po", "one"), ("res://ru.po", "two")]);
            let edits = HashMap::from([("res://ru.po".to_owned(), b"longer text".to_vec())]);
            let path = std::env::temp_dir().join(format!("gtl-pck-{version}-{}", std::process::id()));
            std::fs::write(&path, rewrite(&original, &edits).unwrap()).unwrap();
            assert_eq!(read(&path, "res://en.po").unwrap(), b"one");
            assert_eq!(read(&path, "res://ru.po").unwrap(), b"longer text");
            std::fs::remove_file(path).unwrap();
            assert!(rewrite(&original, &HashMap::from([("res://fr.po".to_owned(), vec![])])).is_err());
        }
    }
}

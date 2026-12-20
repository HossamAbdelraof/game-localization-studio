"""Pure-Python Unreal Engine 4/5 .pak reader (v4-v11) and uncompressed v7 ~mods writer."""

from __future__ import annotations

import hashlib
import os
import struct
import zlib
from dataclasses import dataclass

UE_PAK_MAGIC = 0x5A6F12E1


def _read_fstring(buf: bytes, pos: int) -> tuple[str, int]:
    length = struct.unpack_from("<i", buf, pos)[0]
    pos += 4
    if length == 0:
        return "", pos
    if length < 0:
        byte_len = (-length) * 2
        raw = buf[pos : pos + byte_len]
        pos += byte_len
        return raw.decode("utf-16-le", errors="replace").rstrip("\x00"), pos
    raw = buf[pos : pos + length]
    pos += length
    return raw.decode("utf-8", errors="replace").rstrip("\x00"), pos


def _write_fstring(text: str) -> bytes:
    if not text:
        return struct.pack("<i", 0)
    if all(ord(c) < 128 for c in text):
        enc = (text + "\x00").encode("ascii")
        return struct.pack("<i", len(enc)) + enc
    enc = (text + "\x00").encode("utf-16-le")
    return struct.pack("<i", -(len(enc) // 2)) + enc


@dataclass
class PakFileEntry:
    path: str
    offset: int
    size: int
    uncompressed_size: int
    compression_method: str
    is_encrypted: bool


class UEPakReader:
    """Read-only UE4/UE5 .pak index parser and extractor for unencrypted archives."""

    def __init__(self, pak_path: str) -> None:
        self.pak_path = pak_path
        self.version = 0
        self.mount_point = "../../../"
        self.encrypted = False
        self.compression_methods: list[str] = [""]
        self._entries: dict[str, PakFileEntry] = {}
        self._file_size = os.path.getsize(pak_path)
        if self._file_size < 64:
            return
        self._parse_index()

    def _parse_index(self) -> None:
        magic_bytes = struct.pack("<I", UE_PAK_MAGIC)
        with open(self.pak_path, "rb") as f:
            tail_len = min(self._file_size, 256)
            f.seek(self._file_size - tail_len)
            tail = f.read(tail_len)
            m_pos = tail.rfind(magic_bytes)
            if m_pos == -1:
                return

            footer = tail[m_pos:]
            if len(footer) < 44:
                return
            self.version, idx_off, idx_sz = struct.unpack_from("<IQQ", footer, 4)
            enc_idx = tail[m_pos - 1] if self.version >= 4 and m_pos >= 1 else 0
            if enc_idx != 0:
                self.encrypted = True
                return

            # Parse compression method names table (v8A: 4x32, v8B/v9/v11: 5x32)
            self.compression_methods = [""]
            if self.version >= 8 and len(footer) >= 44 + 128:
                slots = 5 if len(footer) >= 44 + 160 else 4
                for i in range(slots):
                    raw_name = footer[44 + i * 32 : 44 + (i + 1) * 32]
                    name = raw_name.split(b"\x00", 1)[0].decode("ascii", errors="ignore").strip()
                    if name:
                        self.compression_methods.append(name)
            else:
                # Legacy UE4 compression enum fallback
                self.compression_methods = ["", "Zlib", "Gzip", "Custom"]

            f.seek(idx_off)
            idx = f.read(idx_sz)
            self.mount_point, pos = _read_fstring(idx, 0)
            entry_count = struct.unpack_from("<i", idx, pos)[0]
            pos += 4

            if self.version >= 10:
                self._parse_index_v10_plus(f, idx, pos)
            else:
                self._parse_index_legacy(idx, pos, entry_count)

    def _parse_index_v10_plus(self, fh, idx: bytes, pos: int) -> None:
        # PathHashSeed (8)
        pos += 8
        has_ph = struct.unpack_from("<i", idx, pos)[0]
        pos += 4
        if has_ph:
            pos += 8 + 8 + 20
        has_fdi = struct.unpack_from("<i", idx, pos)[0]
        pos += 4
        if not has_fdi:
            return
        fdi_off, fdi_sz = struct.unpack_from("<QQ", idx, pos)
        pos += 16 + 20
        enc_len = struct.unpack_from("<i", idx, pos)[0]
        pos += 4
        enc_buf = idx[pos : pos + enc_len]

        fh.seek(fdi_off)
        fdi = fh.read(fdi_sz)
        dir_count = struct.unpack_from("<i", fdi, 0)[0]
        dp = 4
        for _ in range(dir_count):
            dname, dp = _read_fstring(fdi, dp)
            file_count = struct.unpack_from("<i", fdi, dp)[0]
            dp += 4
            for _ in range(file_count):
                fname, dp = _read_fstring(fdi, dp)
                eoff = struct.unpack_from("<i", fdi, dp)[0]
                dp += 4
                if eoff < 0 or eoff + 4 > len(enc_buf):
                    continue
                entry = self._decode_encoded_entry(enc_buf, eoff, dname + fname)
                if entry is not None:
                    self._entries[entry.path] = entry

    def _decode_encoded_entry(self, enc_buf: bytes, eoff: int, full_path: str) -> PakFileEntry | None:
        flags = struct.unpack_from("<I", enc_buf, eoff)[0]
        ep = eoff + 4
        comp_method_idx = (flags >> 23) & 0x3F
        is_off32 = bool((flags >> 31) & 1)
        is_uncomp32 = bool((flags >> 30) & 1)
        is_size32 = bool((flags >> 29) & 1)
        is_enc = bool((flags >> 22) & 1)

        if is_off32:
            offset = struct.unpack_from("<I", enc_buf, ep)[0]
            ep += 4
        else:
            offset = struct.unpack_from("<Q", enc_buf, ep)[0]
            ep += 8
        if is_uncomp32:
            uncomp_sz = struct.unpack_from("<I", enc_buf, ep)[0]
            ep += 4
        else:
            uncomp_sz = struct.unpack_from("<Q", enc_buf, ep)[0]
            ep += 8
        if comp_method_idx != 0:
            if is_size32:
                comp_sz = struct.unpack_from("<I", enc_buf, ep)[0]
                ep += 4
            else:
                comp_sz = struct.unpack_from("<Q", enc_buf, ep)[0]
                ep += 8
        else:
            comp_sz = uncomp_sz

        comp_name = (
            self.compression_methods[comp_method_idx]
            if comp_method_idx < len(self.compression_methods)
            else f"Method{comp_method_idx}"
        )
        norm_path = full_path.replace("\\", "/").lstrip("/")
        return PakFileEntry(
            path=norm_path,
            offset=offset,
            size=comp_sz,
            uncompressed_size=uncomp_sz,
            compression_method=comp_name,
            is_encrypted=is_enc,
        )

    def _parse_index_legacy(self, idx: bytes, pos: int, entry_count: int) -> None:
        for _ in range(entry_count):
            fname, pos = _read_fstring(idx, pos)
            offset, size, uncomp_sz, comp_method = struct.unpack_from("<QQQI", idx, pos)
            pos += 28
            # Hash (20)
            pos += 20
            if self.version >= 3 and comp_method != 0:
                num_blocks = struct.unpack_from("<I", idx, pos)[0]
                pos += 4 + num_blocks * 16
            is_enc = False
            if self.version >= 4:
                entry_flags = idx[pos]
                pos += 1
                is_enc = bool(entry_flags & 1)
                pos += 4  # compression block size

            comp_name = (
                self.compression_methods[comp_method]
                if comp_method < len(self.compression_methods)
                else f"Method{comp_method}"
            )
            norm_path = fname.replace("\\", "/").lstrip("/")
            self._entries[norm_path] = PakFileEntry(
                path=norm_path,
                offset=offset,
                size=size,
                uncompressed_size=uncomp_sz,
                compression_method=comp_name,
                is_encrypted=is_enc,
            )

    def list_files(self, suffixes: tuple[str, ...] = (".locres", ".po")) -> list[PakFileEntry]:
        if not suffixes:
            return list(self._entries.values())
        low_suf = tuple(s.lower() for s in suffixes)
        return [e for p, e in self._entries.items() if p.lower().endswith(low_suf)]

    def read_file(self, entry: PakFileEntry) -> bytes:
        if entry.is_encrypted:
            raise ValueError(f"الملف مشفّر داخل الأرشيف ولا يمكن قراءته تلقائياً: {entry.path}")
        with open(self.pak_path, "rb") as f:
            f.seek(entry.offset)
            hdr = f.read(48)
            if len(hdr) < 48:
                raise ValueError(f"ترويسة الملف تالفة داخل الأرشيف: {entry.path}")
            _off, _size, uncomp_sz, comp_method = struct.unpack_from("<QQQI", hdr, 0)
            blocks: list[tuple[int, int]] = []
            if comp_method != 0 and self.version >= 3:
                num_blocks = struct.unpack("<I", f.read(4))[0]
                for _ in range(num_blocks):
                    bs, be = struct.unpack("<QQ", f.read(16))
                    blocks.append((bs, be))
            if self.version >= 4:
                f.read(5)  # flags (1) + compression block size (4)

            if comp_method == 0:
                return f.read(uncomp_sz)

            method_name = (
                self.compression_methods[comp_method]
                if comp_method < len(self.compression_methods)
                else f"Method{comp_method}"
            )
            if method_name.lower() != "zlib":
                raise ValueError(
                    f"خوارزمية الضغط غير مدعومة حالياً ({method_name}) للملف: {entry.path}"
                )

            out = bytearray()
            for bs, be in blocks:
                abs_pos = entry.offset + bs if self.version >= 5 else bs
                f.seek(abs_pos)
                chunk = f.read(be - bs)
                out.extend(zlib.decompress(chunk))
            return bytes(out)


def write_ue_pak_v7(out_path: str, files: dict[str, bytes], mount_point: str = "../../../") -> None:
    """Write a standard uncompressed UE4/UE5 .pak v7 archive suitable for ~mods/*_P.pak."""
    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    index_entries: list[tuple[str, int, int, bytes]] = []

    with open(out_path, "wb") as f:
        for rel_path, payload in sorted(files.items()):
            norm_path = rel_path.replace("\\", "/").lstrip("/")
            offset = f.tell()
            size = len(payload)
            digest = hashlib.sha1(payload).digest()
            # Inline FPakEntry v7 (53 bytes): Offset(8=0) + Size(8) + UncompSize(8) + CompMethod(4=0) + Hash(20) + Flags(1=0) + CompBlockSize(4=0)
            entry_hdr = struct.pack("<QQQI", 0, size, size, 0) + digest + struct.pack("<BI", 0, 0)
            f.write(entry_hdr)
            f.write(payload)
            index_entries.append((norm_path, offset, size, digest))

        idx_buf = bytearray()
        idx_buf.extend(_write_fstring(mount_point))
        idx_buf.extend(struct.pack("<i", len(index_entries)))
        for norm_path, offset, size, digest in index_entries:
            idx_buf.extend(_write_fstring(norm_path))
            idx_buf.extend(struct.pack("<QQQI", offset, size, size, 0))
            idx_buf.extend(digest)
            idx_buf.extend(struct.pack("<BI", 0, 0))

        idx_offset = f.tell()
        idx_bytes = bytes(idx_buf)
        idx_size = len(idx_bytes)
        idx_hash = hashlib.sha1(idx_bytes).digest()
        f.write(idx_bytes)

        # v7 footer: Guid(16) + bEncryptedIndex(1) + Magic(4) + Version(4) + IndexOffset(8) + IndexSize(8) + IndexHash(20)
        footer = (
            b"\x00" * 16
            + struct.pack("<BIIQQ", 0, UE_PAK_MAGIC, 7, idx_offset, idx_size)
            + idx_hash
        )
        f.write(footer)

"""Generalized Unity SerializedFile, UnityFS bundle, and Windows BCrypt AES helpers."""

from __future__ import annotations

import base64
import ctypes
from ctypes import wintypes
import struct
from dataclasses import dataclass

_BCRYPT_AES_ALGORITHM = "AES"
_BCRYPT_CHAINING_MODE = "ChainingMode"
_BCRYPT_CHAIN_MODE_ECB = "ChainingModeECB"
_BCRYPT_BLOCK_PADDING = 0x00000001

_bcrypt = ctypes.WinDLL("bcrypt") if hasattr(ctypes, "WinDLL") else None


class BCryptAESCipher:
    """Fast native Windows BCrypt AES-256-ECB PKCS7 cipher wrapper."""

    def __init__(self, key: bytes) -> None:
        if _bcrypt is None:
            raise OSError("Windows BCrypt is only available on Windows hosts.")
        self._key = key

    def _run(self, data: bytes, encrypt: bool) -> bytes:
        assert _bcrypt is not None
        h_alg = ctypes.c_void_p()
        h_key = ctypes.c_void_p()
        status = _bcrypt.BCryptOpenAlgorithmProvider(
            ctypes.byref(h_alg), ctypes.c_wchar_p(_BCRYPT_AES_ALGORITHM), None, 0
        )
        if status != 0:
            raise OSError(f"BCryptOpenAlgorithmProvider failed: 0x{status:08x}")
        try:
            mode_bytes = (_BCRYPT_CHAIN_MODE_ECB + "\x00").encode("utf-16-le")
            status = _bcrypt.BCryptSetProperty(
                h_alg,
                ctypes.c_wchar_p(_BCRYPT_CHAINING_MODE),
                ctypes.c_char_p(mode_bytes),
                len(mode_bytes),
                0,
            )
            if status != 0:
                raise OSError(f"BCryptSetProperty failed: 0x{status:08x}")

            status = _bcrypt.BCryptGenerateSymmetricKey(
                h_alg,
                ctypes.byref(h_key),
                None,
                0,
                ctypes.c_char_p(self._key),
                len(self._key),
                0,
            )
            if status != 0:
                raise OSError(f"BCryptGenerateSymmetricKey failed: 0x{status:08x}")
            try:
                fn = _bcrypt.BCryptEncrypt if encrypt else _bcrypt.BCryptDecrypt
                in_buf = ctypes.create_string_buffer(data, len(data)) if data else None
                out_len = wintypes.ULONG(0)
                status = fn(
                    h_key,
                    in_buf,
                    len(data),
                    None,
                    None,
                    0,
                    None,
                    0,
                    ctypes.byref(out_len),
                    _BCRYPT_BLOCK_PADDING,
                )
                if status != 0:
                    raise OSError(f"BCrypt size query failed: 0x{status:08x}")

                out_buf = ctypes.create_string_buffer(out_len.value)
                written = wintypes.ULONG(0)
                status = fn(
                    h_key,
                    in_buf,
                    len(data),
                    None,
                    None,
                    0,
                    out_buf,
                    out_len.value,
                    ctypes.byref(written),
                    _BCRYPT_BLOCK_PADDING,
                )
                if status != 0:
                    raise OSError(f"BCrypt transform failed: 0x{status:08x}")
                return out_buf.raw[: written.value]
            finally:
                _bcrypt.BCryptDestroyKey(h_key)
        finally:
            _bcrypt.BCryptCloseAlgorithmProvider(h_alg, 0)

    def encrypt(self, plaintext: bytes) -> bytes:
        return self._run(plaintext, encrypt=True)

    def decrypt(self, ciphertext: bytes) -> bytes:
        return self._run(ciphertext, encrypt=False)

    def decrypt_b64_text(self, b64_text: str) -> str:
        raw = base64.b64decode(b64_text)
        return self.decrypt(raw).decode("utf-8")

    def encrypt_b64_text(self, text: str) -> str:
        enc = self.encrypt(text.encode("utf-8"))
        return base64.b64encode(enc).decode("ascii")


def parse_text_asset(obj_bytes: bytes) -> tuple[str, str]:
    """Parse a Unity ClassID 49 TextAsset into (m_Name, m_Script_text)."""
    nlen = struct.unpack_from("<I", obj_bytes, 0)[0]
    name = obj_bytes[4 : 4 + nlen].decode("utf-8")
    p = 4 + ((nlen + 3) & ~3)
    slen = struct.unpack_from("<I", obj_bytes, p)[0]
    script = obj_bytes[p + 4 : p + 4 + slen].decode("utf-8")
    return name, script


def parse_text_asset_safe(obj_bytes: bytes) -> tuple[str, str] | None:
    """Safely parse a Unity TextAsset, returning None for binary/invalid UTF-8 payloads."""
    try:
        if len(obj_bytes) < 8:
            return None
        nlen = struct.unpack_from("<I", obj_bytes, 0)[0]
        if nlen > 1024 or 4 + nlen > len(obj_bytes):
            return None
        name = obj_bytes[4 : 4 + nlen].decode("utf-8")
        p = 4 + ((nlen + 3) & ~3)
        if p + 4 > len(obj_bytes):
            return None
        slen = struct.unpack_from("<I", obj_bytes, p)[0]
        if p + 4 + slen > len(obj_bytes):
            return None
        script = obj_bytes[p + 4 : p + 4 + slen].decode("utf-8")
        return name, script
    except (UnicodeDecodeError, struct.error, ValueError):
        return None


def build_text_asset(name: str, script: str) -> bytes:
    """Serialize a Unity ClassID 49 TextAsset (4-byte aligned strings)."""
    nb = name.encode("utf-8")
    sb = script.encode("utf-8")
    npad = (4 - (len(nb) % 4)) % 4
    spad = (4 - (len(sb) % 4)) % 4
    return (
        struct.pack("<I", len(nb))
        + nb
        + (b"\x00" * npad)
        + struct.pack("<I", len(sb))
        + sb
        + (b"\x00" * spad)
    )


@dataclass
class SerializedObjectEntry:
    """Single object entry inside a Unity SerializedFile."""

    path_id: int
    byte_start: int
    byte_size: int
    type_id: int
    class_id: int
    raw_data: bytes


class SerializedFileV22:
    """Parser and exact-layout rebuilder for Unity SerializedFile v22+."""

    def __init__(self, data: bytes) -> None:
        self.raw = data
        self.meta_size, self.file_size, self.version, self.data_offset = struct.unpack_from(
            ">IIII", data, 0
        )
        if self.version < 22:
            raise ValueError(f"Expected SerializedFile v22+, got {self.version}")
        self.endian = "<" if data[16] == 0 else ">"
        self.meta_size, self.file_size, self.data_offset, self.unknown = struct.unpack_from(
            ">IQQQ", data, 20
        )
        off = 48
        end = data.index(b"\x00", off)
        self.unity_version = data[off:end].decode("ascii", "ignore")
        off = end + 1
        self.target_platform = struct.unpack_from(self.endian + "i", data, off)[0]
        off += 4
        self.enable_type_tree = data[off]
        off += 1
        type_count = struct.unpack_from(self.endian + "i", data, off)[0]
        off += 4

        self.types: list[tuple[int, int]] = []
        for _ in range(type_count):
            cid = struct.unpack_from(self.endian + "i", data, off)[0]
            off += 4
            off += 1  # m_IsStrippedType
            stype = struct.unpack_from(self.endian + "h", data, off)[0]
            off += 2
            off += 32 if cid == 114 else 16
            if self.enable_type_tree:
                nc, sbs = struct.unpack_from(self.endian + "II", data, off)
                off += 8 + nc * 32 + sbs
                dc = struct.unpack_from(self.endian + "I", data, off)[0]
                off += 4 + dc * 4
            self.types.append((cid, stype))

        obj_count = struct.unpack_from(self.endian + "i", data, off)[0]
        off += 4
        self.obj_table_offset = off
        self.objects: list[SerializedObjectEntry] = []
        for _ in range(obj_count):
            off = (off + 3) & ~3
            path_id, byte_start, byte_size, type_id = struct.unpack_from(
                self.endian + "qQIi", data, off
            )
            off += 24
            cid = self.types[type_id][0]
            obj_bytes = data[self.data_offset + byte_start : self.data_offset + byte_start + byte_size]
            self.objects.append(
                SerializedObjectEntry(path_id, byte_start, byte_size, type_id, cid, obj_bytes)
            )
        self.trailing_meta = data[off : self.data_offset]

    def rebuild(self, replacements: dict[int, bytes]) -> bytes:
        """Rebuild SerializedFile preserving header, TypeTrees, and untouched objects."""
        prefix_meta = self.raw[48 : self.obj_table_offset]
        obj_table = bytearray()
        data_blob = bytearray()

        for obj in self.objects:
            payload = replacements.get(obj.path_id, obj.raw_data)
            pad = (8 - (len(data_blob) % 8)) % 8
            if pad:
                data_blob.extend(b"\x00" * pad)
            new_start = len(data_blob)
            new_size = len(payload)
            data_blob.extend(payload)

            table_pad = (4 - ((self.obj_table_offset + len(obj_table)) % 4)) % 4
            if table_pad:
                obj_table.extend(b"\x00" * table_pad)
            obj_table.extend(
                struct.pack(self.endian + "qQIi", obj.path_id, new_start, new_size, obj.type_id)
            )

        meta_body = prefix_meta + bytes(obj_table) + self.trailing_meta
        expected_meta_len = len(meta_body)
        if 48 + expected_meta_len != self.data_offset:
            raise AssertionError(
                f"Metadata offset mismatch: {48 + expected_meta_len} != {self.data_offset}"
            )

        new_file_size = self.data_offset + len(data_blob)
        header = bytearray(self.raw[:48])
        struct.pack_into(">IQQQ", header, 20, self.meta_size, new_file_size, self.data_offset, self.unknown)
        return bytes(header) + meta_body + bytes(data_blob)


def lz4_decompress(src: bytes, uncomp_size: int) -> bytes:
    """Pure-Python LZ4 raw block decompressor."""
    out = bytearray()
    i = 0
    n = len(src)
    while i < n:
        token = src[i]
        i += 1
        lit_len = token >> 4
        if lit_len == 15:
            while True:
                b = src[i]
                i += 1
                lit_len += b
                if b != 255:
                    break
        out.extend(src[i : i + lit_len])
        i += lit_len
        if i >= n:
            break
        offset = src[i] | (src[i + 1] << 8)
        i += 2
        match_len = (token & 0x0F) + 4
        if match_len == 19:
            while True:
                b = src[i]
                i += 1
                match_len += b
                if b != 255:
                    break
        pos = len(out) - offset
        for _ in range(match_len):
            out.append(out[pos])
            pos += 1
    if len(out) != uncomp_size:
        raise ValueError(f"LZ4 decompressed size {len(out)} != expected {uncomp_size}")
    return bytes(out)


class UnityFSBundle:
    """Parser and uncompressed writer for UnityFS v8 bundles."""

    def __init__(self, data: bytes) -> None:
        pos = 0

        def read_cstr() -> str:
            nonlocal pos
            end = data.index(b"\x00", pos)
            s = data[pos:end].decode("utf-8")
            pos = end + 1
            return s

        self.signature = read_cstr()
        if self.signature != "UnityFS":
            raise ValueError(f"Unexpected bundle signature: {self.signature}")
        self.format_version = struct.unpack_from(">I", data, pos)[0]
        pos += 4
        self.unity_version = read_cstr()
        self.unity_revision = read_cstr()
        size, csize, usize, flags = struct.unpack_from(">QIII", data, pos)
        pos += 20
        self.flags = flags
        if self.format_version >= 7:
            pos = (pos + 15) & ~15

        comp_type = flags & 0x3F
        if flags & 0x80:
            binfo_raw = data[len(data) - csize :]
            blocks_start = pos
        else:
            binfo_raw = data[pos : pos + csize]
            blocks_start = pos + csize
            if flags & 0x200:
                blocks_start = (blocks_start + 15) & ~15

        if comp_type == 0:
            binfo = binfo_raw
        elif comp_type in (2, 3):
            binfo = lz4_decompress(binfo_raw, usize)
        else:
            raise ValueError(f"Unsupported blocksInfo compression type: {comp_type}")

        bp = 0
        self.uncompressed_data_hash = binfo[bp : bp + 16]
        bp += 16
        num_blocks = struct.unpack_from(">I", binfo, bp)[0]
        bp += 4
        blocks = []
        for _ in range(num_blocks):
            bu, bc, bf = struct.unpack_from(">IIH", binfo, bp)
            bp += 10
            blocks.append((bu, bc, bf))

        num_nodes = struct.unpack_from(">I", binfo, bp)[0]
        bp += 4
        self.nodes: list[tuple[int, int, int, str]] = []
        for _ in range(num_nodes):
            no, ns, nf = struct.unpack_from(">QQI", binfo, bp)
            bp += 20
            end = binfo.index(b"\x00", bp)
            nn = binfo[bp:end].decode("utf-8")
            bp = end + 1
            self.nodes.append((no, ns, nf, nn))

        stream = bytearray()
        cur = blocks_start
        for bu, bc, bf in blocks:
            ct = bf & 0x3F
            chunk = data[cur : cur + bc]
            cur += bc
            if ct == 0:
                stream.extend(chunk)
            elif ct in (2, 3):
                stream.extend(lz4_decompress(chunk, bu))
            else:
                raise ValueError(f"Unsupported block compression type: {ct}")

        self.node_blobs: list[tuple[str, int, bytes]] = []
        for no, ns, nf, nn in self.nodes:
            self.node_blobs.append((nn, nf, bytes(stream[no : no + ns])))

    def write(self) -> bytes:
        """Serialize bundle with uncompressed blocksInfo and 1 uncompressed data block."""
        stream = bytearray()
        dir_entries = []
        for idx, (name, nflags, blob) in enumerate(self.node_blobs):
            if idx > 0:
                pad = (16 - (len(stream) % 16)) % 16
                if pad:
                    stream.extend(b"\x00" * pad)
            offset = len(stream)
            stream.extend(blob)
            dir_entries.append((offset, len(blob), nflags, name))

        binfo = bytearray(self.uncompressed_data_hash)
        binfo.extend(struct.pack(">I", 1))
        binfo.extend(struct.pack(">IIH", len(stream), len(stream), 0))
        binfo.extend(struct.pack(">I", len(dir_entries)))
        for offset, size, nflags, name in dir_entries:
            binfo.extend(struct.pack(">QQI", offset, size, nflags))
            binfo.extend(name.encode("utf-8") + b"\x00")

        header_pre = (
            self.signature.encode("utf-8")
            + b"\x00"
            + struct.pack(">I", self.format_version)
            + self.unity_version.encode("utf-8")
            + b"\x00"
            + self.unity_revision.encode("utf-8")
            + b"\x00"
        )
        pre_len = len(header_pre) + 20
        align1 = (16 - (pre_len % 16)) % 16
        after_binfo = pre_len + align1 + len(binfo)
        align2 = (16 - (after_binfo % 16)) % 16
        total_size = after_binfo + align2 + len(stream)

        out_flags = 0x0240
        header_tail = struct.pack(">QIII", total_size, len(binfo), len(binfo), out_flags)
        return (
            header_pre
            + header_tail
            + (b"\x00" * align1)
            + bytes(binfo)
            + (b"\x00" * align2)
            + bytes(stream)
        )

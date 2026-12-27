//! Compact, zero-dependency RFC 1950 (zlib) + RFC 1951 (DEFLATE) decompressor
//! used to decrypt Kugou KRC word-level lyric streams offline with zero extra crates.

const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024; // 4 MB safety cap

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u32,
    bit_count: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn fill(&mut self, n: u8) -> Option<()> {
        while self.bit_count < n {
            let b = *self.data.get(self.pos)?;
            self.pos += 1;
            self.bit_buf |= (b as u32) << self.bit_count;
            self.bit_count += 8;
        }
        Some(())
    }

    fn read_bits(&mut self, n: u8) -> Option<u32> {
        if n == 0 {
            return Some(0);
        }
        self.fill(n)?;
        let mask = (1u32 << n) - 1;
        let val = self.bit_buf & mask;
        self.bit_buf >>= n;
        self.bit_count -= n;
        Some(val)
    }

    fn align_byte(&mut self) {
        let rem = self.bit_count % 8;
        if rem > 0 {
            self.bit_buf >>= rem;
            self.bit_count -= rem;
        }
    }

    fn read_u16_le(&mut self) -> Option<u16> {
        self.align_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Some(lo | (hi << 8))
    }

    fn read_exact_aligned(&mut self, len: usize, out: &mut Vec<u8>) -> Option<()> {
        self.align_byte();
        // Flush any buffered whole bytes first
        let mut remaining = len;
        while self.bit_count >= 8 && remaining > 0 {
            out.push((self.bit_buf & 0xFF) as u8);
            self.bit_buf >>= 8;
            self.bit_count -= 8;
            remaining -= 1;
        }
        if remaining > 0 {
            let end = self.pos.checked_add(remaining)?;
            let slice = self.data.get(self.pos..end)?;
            out.extend_from_slice(slice);
            self.pos = end;
        }
        Some(())
    }
}

struct HuffmanTree {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffmanTree {
    fn build(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize >= 16 {
                return None;
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }

        let mut offsets = [0u16; 16];
        let mut total = 0u16;
        for bits in 1..16 {
            offsets[bits] = total;
            total = total.checked_add(counts[bits])?;
        }

        let mut symbols = vec![0u16; total as usize];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[len as usize] as usize;
                offsets[len as usize] += 1;
                symbols[idx] = sym as u16;
            }
        }

        Some(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Option<u16> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for bits in 1..16 {
            code |= reader.read_bits(1)? as i32;
            let count = self.counts[bits] as i32;
            if code - count < first {
                return self.symbols.get((index + (code - first)) as usize).copied();
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        None
    }
}

fn fixed_trees() -> (HuffmanTree, HuffmanTree) {
    let mut lit_lens = [0u8; 288];
    lit_lens[0..=143].fill(8);
    lit_lens[144..=255].fill(9);
    lit_lens[256..=279].fill(7);
    lit_lens[280..=287].fill(8);
    let dist_lens = [5u8; 32];
    (
        HuffmanTree::build(&lit_lens).expect("valid fixed literal tree"),
        HuffmanTree::build(&dist_lens).expect("valid fixed distance tree"),
    )
}

fn decode_dynamic_trees(reader: &mut BitReader<'_>) -> Option<(HuffmanTree, HuffmanTree)> {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let hlit = reader.read_bits(5)? as usize + 257;
    let hdist = reader.read_bits(5)? as usize + 1;
    let hclen = reader.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return None;
    }

    let mut cl_lens = [0u8; 19];
    for i in 0..hclen {
        cl_lens[ORDER[i]] = reader.read_bits(3)? as u8;
    }
    let cl_tree = HuffmanTree::build(&cl_lens)?;

    let total = hlit + hdist;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let sym = cl_tree.decode(reader)?;
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let prev = *lengths.last()?;
                let rep = reader.read_bits(2)? as usize + 3;
                if lengths.len() + rep > total {
                    return None;
                }
                lengths.resize(lengths.len() + rep, prev);
            }
            17 => {
                let rep = reader.read_bits(3)? as usize + 3;
                if lengths.len() + rep > total {
                    return None;
                }
                lengths.resize(lengths.len() + rep, 0);
            }
            18 => {
                let rep = reader.read_bits(7)? as usize + 11;
                if lengths.len() + rep > total {
                    return None;
                }
                lengths.resize(lengths.len() + rep, 0);
            }
            _ => return None,
        }
    }

    let lit_tree = HuffmanTree::build(&lengths[..hlit])?;
    let dist_tree = HuffmanTree::build(&lengths[hlit..])?;
    Some((lit_tree, dist_tree))
}

fn inflate_huffman_block(
    reader: &mut BitReader<'_>,
    lit_tree: &HuffmanTree,
    dist_tree: &HuffmanTree,
    out: &mut Vec<u8>,
) -> Option<()> {
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];

    loop {
        let sym = lit_tree.decode(reader)?;
        if sym < 256 {
            if out.len() >= MAX_OUTPUT_BYTES {
                return None;
            }
            out.push(sym as u8);
        } else if sym == 256 {
            return Some(());
        } else {
            let l_idx = (sym as usize).checked_sub(257)?;
            if l_idx >= 29 {
                return None;
            }
            let length =
                LEN_BASE[l_idx] as usize + reader.read_bits(LEN_EXTRA[l_idx])? as usize;

            let d_sym = dist_tree.decode(reader)? as usize;
            if d_sym >= 30 {
                return None;
            }
            let dist =
                DIST_BASE[d_sym] as usize + reader.read_bits(DIST_EXTRA[d_sym])? as usize;
            if dist == 0 || dist > out.len() || out.len() + length > MAX_OUTPUT_BYTES {
                return None;
            }

            // Byte-by-byte copy handles overlapping RLE matches (length > dist)
            for _ in 0..length {
                let b = out[out.len() - dist];
                out.push(b);
            }
        }
    }
}

/// Decompresses a raw RFC 1951 DEFLATE stream.
pub fn inflate_raw(data: &[u8]) -> Option<Vec<u8>> {
    let mut reader = BitReader::new(data);
    let mut out = Vec::with_capacity((data.len() * 3).min(64 * 1024));

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => {
                let len = reader.read_u16_le()? as usize;
                let nlen = reader.read_u16_le()?;
                if (len as u16) != !nlen || out.len() + len > MAX_OUTPUT_BYTES {
                    return None;
                }
                reader.read_exact_aligned(len, &mut out)?;
            }
            1 => {
                let (lit, dist) = fixed_trees();
                inflate_huffman_block(&mut reader, &lit, &dist, &mut out)?;
            }
            2 => {
                let (lit, dist) = decode_dynamic_trees(&mut reader)?;
                inflate_huffman_block(&mut reader, &lit, &dist, &mut out)?;
            }
            _ => return None,
        }
        if bfinal != 0 {
            break;
        }
    }

    Some(out)
}

/// Decompresses an RFC 1950 zlib-wrapped stream (2-byte zlib header + DEFLATE payload).
pub fn decompress_zlib(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 6 {
        return None;
    }
    let cmf = data[0];
    let flg = data[1];
    // Compression method must be 8 (DEFLATE) and FCHECK checksum must be divisible by 31
    if (cmf & 0x0F) != 8 || (((cmf as u16) * 256 + (flg as u16)) % 31) != 0 {
        return None;
    }
    let has_dict = (flg & 0x20) != 0;
    let start = if has_dict { 6 } else { 2 };
    if data.len() <= start + 4 {
        return None;
    }
    inflate_raw(&data[start..data.len() - 4])
}

/// Decrypts a Kugou KRC binary blob (`krc1` magic + 16-byte cyclic XOR + zlib DEFLATE).
pub fn decrypt_kugou_krc_bytes(krc_bytes: &[u8]) -> Option<String> {
    const KRC_KEY: [u8; 16] = [
        0x40, 0x47, 0x61, 0x77, 0x5E, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2D, 0xCE, 0xD2, 0x6E,
        0x69,
    ];
    if krc_bytes.len() < 10 || &krc_bytes[0..4] != b"krc1" {
        return None;
    }
    let mut xored = Vec::with_capacity(krc_bytes.len() - 4);
    for (i, &b) in krc_bytes[4..].iter().enumerate() {
        xored.push(b ^ KRC_KEY[i % KRC_KEY.len()]);
    }
    let inflated = decompress_zlib(&xored)?;
    let text = String::from_utf8(inflated).ok()?;
    Some(text.trim_start_matches('\u{feff}').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_zlib_inflate_fixed_dynamic_and_krc() {
        // Real RFC 1950 zlib stream (fixed Huffman, BTYPE=1)
        let zlib_fixed: &[u8] = &[
            0x78, 0x9c, 0x8b, 0x36, 0xd0, 0x31, 0x34, 0x30, 0x30, 0x88, 0xb5, 0x31, 0xd0, 0x31,
            0x35, 0x30, 0xd0, 0x31, 0xb0, 0xf3, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xb0, 0x01, 0x71,
            0x20, 0x02, 0xe1, 0xf9, 0x45, 0x39, 0x29, 0x00, 0xb7, 0xf0, 0x09, 0xe5,
        ];
        let out = decompress_zlib(zlib_fixed).expect("zlib fixed huffman failed");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "[0,1000]<0,500,0>Hello <500,500,0>World"
        );

        // Real RFC 1950 zlib stream (dynamic Huffman, BTYPE=2) containing UTF-8 Vietnamese KRC
        let zlib_dynamic: &[u8] = &[
            0x78, 0x9c, 0x95, 0xd3, 0x31, 0x6a, 0xc3, 0x40, 0x10, 0x85, 0xe1, 0x7e, 0x4e, 0xa1,
            0x03, 0xa8, 0x98, 0x19, 0xed, 0x4a, 0x2b, 0x10, 0x01, 0xe3, 0x32, 0x95, 0x21, 0x24,
            0xc5, 0xe0, 0x42, 0x38, 0xa0, 0xa8, 0x88, 0x0d, 0xc6, 0x2e, 0x7c, 0x82, 0xb4, 0x3e,
            0x47, 0xba, 0xb4, 0x51, 0x91, 0x22, 0xb9, 0x88, 0x6e, 0x12, 0xa4, 0x5a, 0x4f, 0x30,
            0xe5, 0xee, 0xb2, 0xfb, 0xb1, 0xfc, 0x8c, 0x09, 0x33, 0xe7, 0xaa, 0xcc, 0xfb, 0x86,
            0xf3, 0xc0, 0x9c, 0xf3, 0xc3, 0xcb, 0xe9, 0xfc, 0xca, 0x9b, 0xac, 0x99, 0x56, 0x21,
            0x4e, 0x3b, 0x4f, 0xfd, 0xf8, 0xfd, 0x73, 0xec, 0x9e, 0xfb, 0x71, 0xf8, 0xb8, 0x70,
            0xd6, 0xa4, 0xc8, 0x79, 0x9c, 0x4f, 0xb6, 0xe3, 0xf0, 0x75, 0xd8, 0x5d, 0xdb, 0x63,
            0x97, 0x35, 0x32, 0x5d, 0x48, 0xf3, 0x13, 0x7f, 0xf7, 0xdf, 0xcf, 0xf7, 0xc7, 0xb7,
            0xeb, 0xad, 0x65, 0xb2, 0x22, 0x2e, 0x12, 0x82, 0x09, 0x71, 0x11, 0x42, 0x56, 0x2e,
            0xff, 0x42, 0x31, 0xa1, 0x2e, 0x42, 0xc9, 0xd2, 0xf2, 0x2f, 0x0a, 0x4c, 0x14, 0x2e,
            0xa2, 0x20, 0x13, 0x10, 0x23, 0x60, 0x23, 0xb8, 0x8c, 0x40, 0x26, 0xa0, 0x46, 0xc4,
            0x46, 0x74, 0x19, 0x91, 0x4c, 0x40, 0x8e, 0x12, 0x1b, 0xa5, 0xcb, 0x28, 0xc9, 0x04,
            0xf4, 0xa8, 0xb0, 0x51, 0xb9, 0x8c, 0x8a, 0x4c, 0x41, 0x8f, 0x84, 0x8d, 0xe4, 0x32,
            0x12, 0x99, 0x82, 0x1e, 0x35, 0x36, 0x6a, 0x97, 0x51, 0x93, 0x29, 0xe8, 0x21, 0x2b,
            0x53, 0x2e, 0xbe, 0x31, 0x17, 0x26, 0x53, 0x90, 0x44, 0xd6, 0x26, 0xdd, 0x39, 0xea,
            0xf2, 0x0f, 0x1e, 0x54, 0x79, 0xb2,
        ];
        let dyn_out = decompress_zlib(zlib_dynamic).expect("zlib dynamic huffman failed");
        let dyn_str = String::from_utf8(dyn_out).unwrap();
        assert!(dyn_str.contains("TiếngViệt0"));
        assert!(dyn_str.contains("ĐêmKhuya11"));

        // Wrap dynamic zlib bytes inside a valid krc1 + XOR envelope and test full Kugou decryption!
        const KRC_KEY: [u8; 16] = [
            0x40, 0x47, 0x61, 0x77, 0x5E, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2D, 0xCE, 0xD2,
            0x6E, 0x69,
        ];
        let mut fake_krc = b"krc1".to_vec();
        for (i, &b) in zlib_dynamic.iter().enumerate() {
            fake_krc.push(b ^ KRC_KEY[i % 16]);
        }
        let decrypted = decrypt_kugou_krc_bytes(&fake_krc).expect("KRC decrypt failed");
        assert_eq!(decrypted, dyn_str);
    }

    #[test]
    fn test_zlib_inflate_stored_block() {
        // Stored uncompressed block (BFINAL=1, BTYPE=00) for "abc"
        // Header 78 01 | 01 03 00 fc ff 'a' 'b' 'c' | Adler32 (dummy 4 bytes)
        let stored: &[u8] = &[0x78, 0x01, 0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c', 0, 0, 0, 0];
        let out = decompress_zlib(stored).expect("stored block failed");
        assert_eq!(out, b"abc");
    }
}

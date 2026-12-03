//! 最小 PNG 编码器：RGB8、无滤波、zlib stored block。
//!
//! 不引第三方 crate，只是为了把一帧真正写成能看的文件；
//! 压缩率为 0，文件会比正常 PNG 大，但字节级可验证。

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for b in data {
        crc ^= *b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for byte in data {
        a = (a + *byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut buf = Vec::with_capacity(4 + data.len());
    buf.extend_from_slice(kind);
    buf.extend_from_slice(data);
    out.extend_from_slice(&crc32(&buf).to_be_bytes());
}

/// RGB8 → PNG bytes。
pub fn encode_rgb(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    assert_eq!(rgb.len(), (width as usize) * (height as usize) * 3);
    let mut raw = Vec::with_capacity(rgb.len() + height as usize);
    for y in 0..height as usize {
        raw.push(0u8); // filter: None
        let start = y * width as usize * 3;
        raw.extend_from_slice(&rgb[start..start + width as usize * 3]);
    }

    let mut zlib = Vec::with_capacity(raw.len() + 16);
    zlib.extend_from_slice(&[0x78, 0x01]); // no compression, 32K window
    let mut offset = 0usize;
    while offset < raw.len() {
        let len = (raw.len() - offset).min(65535);
        let last = offset + len == raw.len();
        zlib.push(if last { 0x01 } else { 0x00 });
        zlib.extend_from_slice(&(len as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(len as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + len]);
        offset += len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
    chunk(&mut out, b"IHDR", &{
        let mut d = Vec::new();
        d.extend_from_slice(&width.to_be_bytes());
        d.extend_from_slice(&height.to_be_bytes());
        d.extend_from_slice(&[8, 2, 0, 0, 0]);
        d
    });
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// 只读校验：签名 + IHDR 尺寸。
pub fn peek_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    Some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_is_structurally_valid() {
        let rgb = vec![255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let png = encode_rgb(2, 2, &rgb);
        assert_eq!(peek_size(&png), Some((2, 2)));
        // 末尾必须是 IEND 的 CRC（固定值 AE 42 60 82）
        assert_eq!(&png[png.len() - 4..], &[0xAE, 0x42, 0x60, 0x82][..]);
    }

    #[test]
    fn adler_matches_known_value() {
        // "Wikipedia" 的 Adler-32 参考值
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }
}

//! 零依赖 PNG 编码器：用 zlib 的 stored（不压缩）块，够用且绝不会成为故障点。
//! 输出 RGB8、无滤波。写盘体积比压缩的大，但这是验证件，优先确定性。

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

fn crc32(data: &[u8]) -> u32 {
    let mut c: u32 = 0xFFFF_FFFF;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn zlib_store(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + raw.len() / 65535 * 5 + 16);
    out.push(0x78);
    out.push(0x01);
    let mut pos = 0usize;
    while pos < raw.len() {
        let n = (raw.len() - pos).min(65535);
        let last = pos + n >= raw.len();
        out.push(if last { 1 } else { 0 });
        out.push((n & 0xFF) as u8);
        out.push(((n >> 8) & 0xFF) as u8);
        let nlen = !(n as u16);
        out.push((nlen & 0xFF) as u8);
        out.push(((nlen >> 8) & 0xFF) as u8);
        out.extend_from_slice(&raw[pos..pos + n]);
        pos += n;
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = Vec::with_capacity(4 + data.len());
    body.extend_from_slice(kind);
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

pub fn write_rgb(path: &Path, w: usize, h: usize, rgb: &[u8]) -> std::io::Result<()> {
    assert_eq!(rgb.len(), w * h * 3);
    let mut raw = Vec::with_capacity(h * (1 + w * 3));
    for y in 0..h {
        raw.push(0u8); // filter: None
        raw.extend_from_slice(&rgb[y * w * 3..(y + 1) * w * 3]);
    }
    let mut out = Vec::with_capacity(raw.len() + 64);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib_store(&raw));
    chunk(&mut out, b"IEND", &[]);

    let mut f = BufWriter::new(File::create(path)?);
    f.write_all(&out)?;
    f.flush()
}

/// 纵向拼接（等宽面板），`gap` 像素分隔条。
pub fn vstack(w: usize, panels: &[&[u8]], h_each: usize, gap: usize, gap_rgb: [u8; 3]) -> (usize, usize, Vec<u8>) {
    let n = panels.len();
    let out_h = h_each * n + gap * (n.saturating_sub(1));
    let mut out = vec![0u8; w * out_h * 3];
    for (pi, panel) in panels.iter().enumerate() {
        let oy = pi * (h_each + gap);
        for y in 0..h_each {
            let src = &panel[y * w * 3..(y + 1) * w * 3];
            let dst = &mut out[((oy + y) * w) * 3..((oy + y) * w + w) * 3];
            dst.copy_from_slice(src);
        }
    }
    if gap > 0 {
        for pi in 1..n {
            let gy = pi * h_each + (pi - 1) * gap;
            for y in gy..gy + gap {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    out[i] = gap_rgb[0];
                    out[i + 1] = gap_rgb[1];
                    out[i + 2] = gap_rgb[2];
                }
            }
        }
    }
    (w, out_h, out)
}
pub fn hstack(w: usize, h: usize, panels: &[&[u8]], gap: usize, gap_rgb: [u8; 3]) -> (usize, usize, Vec<u8>) {
    let n = panels.len();
    let out_w = w * n + gap * (n.saturating_sub(1));
    let mut out = vec![0u8; out_w * h * 3];
    for (pi, panel) in panels.iter().enumerate() {
        let ox = pi * (w + gap);
        for y in 0..h {
            let src = &panel[y * w * 3..(y + 1) * w * 3];
            let dst = &mut out[(y * out_w + ox) * 3..(y * out_w + ox + w) * 3];
            dst.copy_from_slice(src);
        }
    }
    if gap > 0 {
        for pi in 1..n {
            let gx = pi * w + (pi - 1) * gap;
            for y in 0..h {
                for x in gx..gx + gap {
                    let i = (y * out_w + x) * 3;
                    out[i] = gap_rgb[0];
                    out[i + 1] = gap_rgb[1];
                    out[i + 2] = gap_rgb[2];
                }
            }
        }
    }
    (out_w, h, out)
}

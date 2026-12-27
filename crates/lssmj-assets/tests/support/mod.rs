//! 测试共享工具：PNG 编码、CRC/块修补、临时目录、GLB 构造器、示例资产生成器。
#![allow(dead_code)]

pub mod crystal;
pub mod glb;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// 用 `png` encoder 生成合法 PNG 字节。
pub fn encode_png(
    width: u32,
    height: u32,
    color: png::ColorType,
    depth: png::BitDepth,
    data: &[u8],
) -> Vec<u8> {
    encode_png_with_trns(width, height, color, depth, data, None)
}

/// 同上，可附加原始 tRNS 块内容。
pub fn encode_png_with_trns(
    width: u32,
    height: u32,
    color: png::ColorType,
    depth: png::BitDepth,
    data: &[u8],
    trns: Option<&[u8]>,
) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(depth);
        if let Some(trns) = trns {
            encoder.set_trns(trns.to_vec());
        }
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(data).expect("png image data");
        writer.finish().expect("png finish");
    }
    out
}

/// 8 位 RGBA PNG。
pub fn encode_rgba(width: u32, height: u32, data: &[u8]) -> Vec<u8> {
    encode_png(
        width,
        height,
        png::ColorType::Rgba,
        png::BitDepth::Eight,
        data,
    )
}

/// 8 位 RGB PNG。
pub fn encode_rgb(width: u32, height: u32, data: &[u8]) -> Vec<u8> {
    encode_png(
        width,
        height,
        png::ColorType::Rgb,
        png::BitDepth::Eight,
        data,
    )
}

/// 8 位灰度 PNG。
pub fn encode_gray(width: u32, height: u32, data: &[u8]) -> Vec<u8> {
    encode_png(
        width,
        height,
        png::ColorType::Grayscale,
        png::BitDepth::Eight,
        data,
    )
}

/// 标准反射式 CRC-32（PNG/IEEE）。
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// 一个 PNG 块的位置信息。
pub struct ChunkInfo {
    /// 块起始偏移（长度字段处）。
    pub offset: usize,
    /// 块类型。
    pub kind: [u8; 4],
    /// 数据长度。
    pub len: usize,
}

/// 解析 PNG 块列表（不校验 CRC）。
pub fn chunk_infos(png: &[u8]) -> Vec<ChunkInfo> {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "png signature");
    let mut chunks = Vec::new();
    let mut pos = 8;
    while pos + 12 <= png.len() {
        let mut len_bytes = [0u8; 4];
        len_bytes.copy_from_slice(&png[pos..pos + 4]);
        let len = u32::from_be_bytes(len_bytes) as usize;
        let mut kind = [0u8; 4];
        kind.copy_from_slice(&png[pos + 4..pos + 8]);
        chunks.push(ChunkInfo {
            offset: pos,
            kind,
            len,
        });
        pos += 12 + len;
    }
    chunks
}

/// 找到第一个指定类型的块。
pub fn find_chunk(png: &[u8], kind: &[u8; 4]) -> ChunkInfo {
    chunk_infos(png)
        .into_iter()
        .find(|chunk| &chunk.kind == kind)
        .unwrap_or_else(|| panic!("chunk {:?} not found", String::from_utf8_lossy(kind)))
}

/// 修改 IHDR 数据并重算 CRC。
pub fn patch_ihdr(png: &mut [u8], patch: impl FnOnce(&mut [u8])) {
    let info = find_chunk(png, b"IHDR");
    assert_eq!(info.len, 13);
    let data_start = info.offset + 8;
    patch(&mut png[data_start..data_start + 13]);
    let crc = crc32(&png[info.offset + 4..data_start + 13]);
    png[data_start + 13..data_start + 17].copy_from_slice(&crc.to_be_bytes());
}

/// 翻转指定块 CRC 字段的首字节。
pub fn corrupt_chunk_crc(png: &mut [u8], kind: &[u8; 4]) {
    let info = find_chunk(png, kind);
    let crc_offset = info.offset + 8 + info.len;
    png[crc_offset] ^= 0xFF;
}

/// 带 RAII 清理的临时目录（位于系统临时目录之下）。
pub struct TempDir {
    base: PathBuf,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

impl TempDir {
    /// 创建唯一的临时根目录。
    pub fn new(label: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "lssmj-assets-{label}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&base).expect("create temp dir");
        Self { base }
    }

    /// 临时根路径。
    pub fn base(&self) -> &Path {
        &self.base
    }

    /// 资产根路径（`base/root`，未必已创建）。
    pub fn root(&self) -> PathBuf {
        self.base.join("root")
    }

    /// 创建资产根并返回。
    pub fn ensure_root(&self) -> PathBuf {
        let root = self.root();
        fs::create_dir_all(&root).expect("create asset root");
        root
    }

    /// 相对 `base` 写文件（自动建父目录）。
    pub fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let target = self.base.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&target, bytes).expect("write temp file");
        target
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

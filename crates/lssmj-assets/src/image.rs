//! PNG → RGBA8 严格解码。
//!
//! 解码策略：
//! - 使用 `png` crate 的变换 API（`EXPAND | STRIP_16`）：调色板/低位深灰度展开为 8 位，
//!   16 位样本截取高字节，`tRNS` 展开为 alpha；无 alpha 通道的输入补 255。
//! - 交织（Adam7）图像由 `png` crate 直接解交织，本 crate 不做额外处理。
//! - 开启 CRC 与 Adler-32 校验、辅助块 CRC 失败不容忍，截断/损坏一律报错。
//! - 尺寸与字节上限在分配输出缓冲之前检查，错误载荷有界。

use std::fmt;
use std::io::Cursor;

use crate::error::{AssetError, AssetResult, Detail};

/// 图像尺寸与解码字节上限。
///
/// 默认 4096×4096 像素、解码后 64 MiB。上限同时约束解码输出与
/// `png` 解码器的内部分配（内部分配下限保留 64 KiB 以便解析文件头）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageLimits {
    /// 单边最大宽度（像素）。
    pub max_width: u32,
    /// 单边最大高度（像素）。
    pub max_height: u32,
    /// 解码后 RGBA8 总字节上限。
    pub max_bytes: u64,
}

impl ImageLimits {
    /// 默认最大宽度：4096 像素。
    pub const DEFAULT_MAX_WIDTH: u32 = 4096;
    /// 默认最大高度：4096 像素。
    pub const DEFAULT_MAX_HEIGHT: u32 = 4096;
    /// 默认解码字节上限：64 MiB。
    pub const DEFAULT_MAX_BYTES: u64 = 64 * 1024 * 1024;

    /// 构造自定义上限。
    pub const fn new(max_width: u32, max_height: u32, max_bytes: u64) -> Self {
        Self {
            max_width,
            max_height,
            max_bytes,
        }
    }
}

impl Default for ImageLimits {
    fn default() -> Self {
        Self {
            max_width: Self::DEFAULT_MAX_WIDTH,
            max_height: Self::DEFAULT_MAX_HEIGHT,
            max_bytes: Self::DEFAULT_MAX_BYTES,
        }
    }
}

/// 解码后的 RGBA8 图像。
///
/// `rgba8` 为行优先、紧密排列的 `width * height * 4` 字节。`Debug` 只打印尺寸，
/// 不会把像素数据写进日志。
#[derive(Clone, PartialEq, Eq)]
pub struct ImageAsset {
    /// 像素宽度。
    pub width: u32,
    /// 像素高度。
    pub height: u32,
    /// RGBA8 像素数据。
    pub rgba8: Vec<u8>,
}

impl fmt::Debug for ImageAsset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImageAsset")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

impl ImageAsset {
    /// 从已有 RGBA8 数据构造。
    ///
    /// 校验：宽高均非 0，`width * height * 4` 不溢出，且 `rgba8.len()` 恰好等于该值。
    /// 若要同时限制尺寸/字节，请改用 [`ImageAsset::from_png_with_limits`] 或先调用
    /// [`ImageAsset::validate`] 并配合 [`ImageLimits`] 自行判断。
    pub fn new_rgba(width: u32, height: u32, rgba8: Vec<u8>) -> AssetResult<Self> {
        if width == 0 || height == 0 {
            return Err(AssetError::InvalidDimensions { width, height });
        }
        let expected = checked_rgba_len(width, height)?;
        if rgba8.len() != expected {
            return Err(AssetError::LengthMismatch {
                expected,
                actual: rgba8.len(),
            });
        }
        Ok(Self {
            width,
            height,
            rgba8,
        })
    }

    /// 用默认 [`ImageLimits`] 从 PNG 字节解码。
    pub fn from_png(bytes: &[u8]) -> AssetResult<Self> {
        Self::from_png_with_limits(bytes, &ImageLimits::default())
    }

    /// 用指定上限从 PNG 字节解码为 RGBA8。
    ///
    /// 接受灰度、灰度+alpha、RGB、RGBA、调色板输入（经 `png` 变换统一为 8 位），
    /// 输出总是 RGBA8。任何截断、CRC/Adler-32 失败、缺失调色板、超出尺寸或字节
    /// 上限的输入都返回 [`AssetError`]。
    pub fn from_png_with_limits(bytes: &[u8], limits: &ImageLimits) -> AssetResult<Self> {
        if bytes.is_empty() {
            return Err(AssetError::PngFormat(Detail::new("empty input")));
        }

        let mut options = png::DecodeOptions::default();
        options.set_ignore_checksums(false);
        options.set_skip_ancillary_crc_failures(false);
        let mut decoder = png::Decoder::new_with_options(Cursor::new(bytes), options);
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        decoder.set_limits(png::Limits {
            bytes: decoder_byte_budget(limits.max_bytes),
        });

        let mut reader = decoder.read_info().map_err(map_png_error)?;
        let (width, height) = {
            let info = reader.info();
            (info.width, info.height)
        };
        if width == 0 || height == 0 {
            return Err(AssetError::InvalidDimensions { width, height });
        }
        if width > limits.max_width || height > limits.max_height {
            return Err(AssetError::DimensionLimit {
                width,
                height,
                max_width: limits.max_width,
                max_height: limits.max_height,
            });
        }
        let pixels = checked_pixels(width, height)?;
        let expected_rgba = pixels.checked_mul(4).ok_or(AssetError::Overflow)?;
        let expected_bytes = u64::try_from(expected_rgba).map_err(|_| AssetError::Overflow)?;
        if expected_bytes > limits.max_bytes {
            return Err(AssetError::ByteLimit {
                bytes: expected_bytes,
                max: limits.max_bytes,
            });
        }

        let (color_type, bit_depth) = reader.output_color_type();
        let samples = color_type.samples();
        let expected_decoded = pixels.checked_mul(samples).ok_or(AssetError::Overflow)?;
        let required = reader.output_buffer_size().ok_or(AssetError::Overflow)?;
        if required != expected_decoded {
            return Err(AssetError::LengthMismatch {
                expected: expected_decoded,
                actual: required,
            });
        }

        let mut buffer = vec![0u8; required];
        let frame = reader.next_frame(&mut buffer).map_err(map_png_error)?;
        if frame.width != width || frame.height != height {
            return Err(AssetError::LengthMismatch {
                expected: expected_decoded,
                actual: frame.buffer_size(),
            });
        }
        reader.finish().map_err(map_png_error)?;

        let rgba8 = convert_to_rgba(color_type, bit_depth, buffer, pixels, expected_rgba)?;
        Ok(Self {
            width,
            height,
            rgba8,
        })
    }

    /// 校验结构一致性（宽高非 0、长度匹配、乘法不溢出）。
    ///
    /// 字段是公开的，因此从外部直接构造的 [`ImageAsset`] 可能不一致；库入册前会调用本方法。
    pub fn validate(&self) -> AssetResult<()> {
        if self.width == 0 || self.height == 0 {
            return Err(AssetError::InvalidDimensions {
                width: self.width,
                height: self.height,
            });
        }
        let expected = checked_rgba_len(self.width, self.height)?;
        if self.rgba8.len() != expected {
            return Err(AssetError::LengthMismatch {
                expected,
                actual: self.rgba8.len(),
            });
        }
        Ok(())
    }

    /// RGBA8 字节数。
    pub fn byte_len(&self) -> usize {
        self.rgba8.len()
    }

    /// 像素数。
    pub fn pixel_count(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

fn checked_pixels(width: u32, height: u32) -> AssetResult<usize> {
    let pixels = u64::from(width) * u64::from(height);
    usize::try_from(pixels).map_err(|_| AssetError::Overflow)
}

fn checked_rgba_len(width: u32, height: u32) -> AssetResult<usize> {
    checked_pixels(width, height)?
        .checked_mul(4)
        .ok_or(AssetError::Overflow)
}

fn decoder_byte_budget(max_bytes: u64) -> usize {
    const MIN_HEADER_BUDGET: u64 = 64 * 1024;
    let budget = max_bytes.max(MIN_HEADER_BUDGET);
    usize::try_from(budget).unwrap_or(usize::MAX)
}

fn map_png_error(error: png::DecodingError) -> AssetError {
    match error {
        png::DecodingError::IoError(error) => AssetError::Io { kind: error.kind() },
        png::DecodingError::Format(error) => AssetError::PngFormat(Detail::new(&error.to_string())),
        png::DecodingError::Parameter(error) => {
            AssetError::PngParameter(Detail::new(&error.to_string()))
        }
        png::DecodingError::LimitsExceeded => AssetError::PngLimitExceeded,
    }
}

fn convert_to_rgba(
    color_type: png::ColorType,
    bit_depth: png::BitDepth,
    buffer: Vec<u8>,
    pixels: usize,
    expected_rgba: usize,
) -> AssetResult<Vec<u8>> {
    if bit_depth != png::BitDepth::Eight {
        return Err(AssetError::UnsupportedColor(Detail::new(&format!(
            "{bit_depth:?} bit depth after normalize"
        ))));
    }
    let expected = pixels
        .checked_mul(color_type.samples())
        .ok_or(AssetError::Overflow)?;
    if buffer.len() != expected {
        return Err(AssetError::LengthMismatch {
            expected,
            actual: buffer.len(),
        });
    }

    match color_type {
        png::ColorType::Rgba => Ok(buffer),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(expected_rgba);
            for pixel in buffer.as_chunks::<3>().0 {
                out.extend_from_slice(pixel);
                out.push(u8::MAX);
            }
            Ok(out)
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(expected_rgba);
            for pixel in buffer.as_chunks::<2>().0 {
                out.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
            Ok(out)
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(expected_rgba);
            for &luma in &buffer {
                out.extend_from_slice(&[luma, luma, luma, u8::MAX]);
            }
            Ok(out)
        }
        png::ColorType::Indexed => Err(AssetError::UnsupportedColor(Detail::new(
            "indexed color survived EXPAND transform",
        ))),
    }
}

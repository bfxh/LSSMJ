//! 内容清单热重载：基于内容指纹的轮询（无后台线程）与候选/提交两阶段切换。
//!
//! [`AssetHotReload::new`] 先校验并加载初始清单，记录资产根、清单相对路径与内容指纹。
//! 之后由调用方按合适节奏调用 [`AssetHotReload::poll`]（本模块不创建线程、不依赖
//! 文件系统通知）：
//!
//! - **指纹**：每次 `poll` 重新读取清单字节，并按清单引用顺序读取全部 PNG/GLB 文件，
//!   逐字节计算 FNV-1a 64 内容哈希（不依赖 mtime/文件大小；文件缺失、越界、过大或
//!   I/O 错误以带域分隔的错误标记计入）。因此以下变化都会被识别：清单内容变化
//!   （含新增/删除引用、仅空白变化）、引用文件内容变化（哪怕 mtime 未变）、引用文件
//!   被删除/不可读、清单本身被删除/损坏。
//! - **无变化**：指纹与已提交快照一致 → `Ok(None)`，同时清空 `last_error`。
//! - **有变化且重载成功**：通过 [`AssetManifest::load_under`] 得到完整新库，返回
//!   **候选** [`ReloadCandidate`]（含新库与本次变化后的指纹），**不**替换当前库。
//!   调用方先把候选库应用到渲染后端；应用成功后调用 [`AssetHotReload::commit`]，
//!   当前库与指纹快照一起原子替换。若应用失败，直接丢弃候选即可：旧库与旧指纹
//!   保持不变，下次 `poll` 仍会因指纹差异再次返回候选（不会丢变更、也不会出现
//!   “新库已加载但应用失败导致旧库丢失”）。
//! - **有变化但重载失败**：返回 `Err` 并记录到 [`AssetHotReload::last_error`]；当前库、
//!   已提交指纹全部保留。由于指纹快照未更新，下次 `poll` 仍会检测到同一差异并重试，
//!   直到文件修好（修回与已提交快照完全一致的内容时指纹复原，直接返回 `Ok(None)`）。
//!
//! # 限制
//!
//! - 需要调用方轮询；没有后台线程、防抖或文件系统事件。
//! - 每次 `poll` 都会完整读取并哈希清单与全部引用文件（上限同默认库：单纹理读取
//!   上限 256 MiB、单模型 64 MiB、清单 256 KiB）；大资产请降低轮询频率。
//! - 指纹为 FNV-1a 64 非加密摘要，只用于变更检测，不用于安全或篡改防护；理论上存在碰撞。
//! - `poll` 的“计算指纹 → 加载”不是对并发写者的原子快照（TOCTOU，同
//!   [`resolve_under_root`]）。若加载期间文件被改动，候选内容与候选指纹可能来自不同
//!   瞬间：提交后下次 `poll` 会发现指纹差异并再次重载。推荐写入方先写临时文件再原子
//!   重命名，并在写入完成后再轮询。
//! - 不做依赖图/增量更新：任何变化都整体重载出一个新的 [`AssetLibrary`]，GPU 侧资源
//!   增量上传由调用方决定。

use std::fmt;
use std::path::{Path, PathBuf};

use crate::error::{AssetError, AssetResult};
use crate::library::AssetLibrary;
use crate::manifest::AssetManifest;
use crate::model::ModelLimits;
use crate::path_guard::resolve_under_root;
use crate::texture::{TextureLimits, read_file_capped};

/// FNV-1a 64 偏移基。
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64 质数。
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
/// 指纹域分隔串（随指纹算法版本变化）。
const FINGERPRINT_DOMAIN: &[u8] = b"lssmj-assets-fingerprint-v1";
/// 清单读取成功。
const TAG_MANIFEST_OK: u8 = 0x01;
/// 清单读取失败（缺失、越界、过大、I/O 等）。
const TAG_MANIFEST_ERROR: u8 = 0x02;
/// 清单可解析，随后跟随引用条目。
const TAG_REFS_PARSED: u8 = 0x03;
/// 清单不可解析或条目超限，无引用条目。
const TAG_REFS_UNPARSED: u8 = 0x04;
/// 纹理引用条目。
const TAG_TEXTURE_REF: u8 = 0x10;
/// 模型引用条目。
const TAG_MODEL_REF: u8 = 0x11;
/// 引用文件读取成功。
const TAG_FILE_OK: u8 = 0x20;
/// 引用文件读取失败（缺失、越界、过大、I/O 等）。
const TAG_FILE_ERROR: u8 = 0x21;

/// 一次成功加载对应的内容指纹（FNV-1a 64）。
///
/// 覆盖清单文件字节与清单引用的全部 PNG/GLB 文件内容；任何一项变化（或读取错误状态
/// 变化）都会得到不同指纹。只用于变更检测，不是加密摘要。`Display` 输出 16 位小写
/// 十六进制。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssetFingerprint(u64);

impl AssetFingerprint {
    /// 原始 64 位摘要。
    pub const fn digest(self) -> u64 {
        self.0
    }
}

impl fmt::Display for AssetFingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:016x}", self.0)
    }
}

/// `poll` 产生的重载候选：已完整加载并通过闭环校验的新库，但尚未替换
/// [`AssetHotReload`] 的当前库。
///
/// 调用方通过 [`ReloadCandidate::library`] 取候选库应用到渲染后端，成功后把它交回
/// [`AssetHotReload::commit`]；应用失败或决定不切换时直接丢弃即可（旧库与旧指纹
/// 保持不变，下次 `poll` 会再次返回候选）。
#[derive(Debug, Clone)]
#[must_use = "候选库不会自动生效：应用到后端成功后请调用 AssetHotReload::commit"]
pub struct ReloadCandidate {
    library: AssetLibrary,
    fingerprint: AssetFingerprint,
}

impl ReloadCandidate {
    /// 候选资产库（完整、已闭环校验）。
    pub fn library(&self) -> &AssetLibrary {
        &self.library
    }

    /// 候选对应的内容指纹。
    pub fn fingerprint(&self) -> AssetFingerprint {
        self.fingerprint
    }

    /// 取出候选资产库。
    pub fn into_library(self) -> AssetLibrary {
        self.library
    }
}

/// 资产清单热重载器：保存资产根、清单相对路径、当前已提交库与内容指纹快照。
///
/// 典型循环：
///
/// ```no_run
/// use lssmj_assets::{AssetError, AssetHotReload};
///
/// # fn apply_to_backend(_library: &lssmj_assets::AssetLibrary) -> Result<(), ()> { Ok(()) }
/// # fn frame(hot: &mut AssetHotReload) -> Result<(), AssetError> {
/// if let Some(candidate) = hot.poll()? {
///     if apply_to_backend(candidate.library()).is_ok() {
///         hot.commit(candidate);
///     }
///     // 应用失败：丢弃候选，旧库与旧指纹保持不变，下次 poll 会再次给出候选。
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct AssetHotReload {
    root: PathBuf,
    manifest: PathBuf,
    library: AssetLibrary,
    fingerprint: AssetFingerprint,
    last_error: Option<AssetError>,
}

impl AssetHotReload {
    /// 校验并加载初始清单，保存 `root` 与清单相对路径 `manifest`。
    ///
    /// 初始加载等价于 [`AssetManifest::load_under`]：清单缺失/越界/非法、引用文件
    /// 缺失/解码失败、引用未闭环或超出库上限都直接返回 `Err`，不会创建实例。
    /// `root` 与 `manifest` 原样保存（不复制文件内容；`manifest` 必须是相对路径，
    /// 越界/绝对路径在加载时由 [`resolve_under_root`] 拒绝）。
    pub fn new(root: impl AsRef<Path>, manifest: impl AsRef<Path>) -> AssetResult<Self> {
        let root = root.as_ref().to_path_buf();
        let manifest = manifest.as_ref().to_path_buf();
        // 先算指纹再加载：若加载期间文件稳定，快照指纹精确描述库内容；若加载期间
        // 文件被并发改动，下次 poll 会看到指纹差异并再次重载（自愈）。
        let fingerprint = compute_fingerprint(&root, &manifest);
        let library = AssetManifest::load_under(&root, &manifest)?;
        Ok(Self {
            root,
            manifest,
            library,
            fingerprint,
            last_error: None,
        })
    }

    /// 当前已提交的资产库（初始为 `new` 加载的库；`commit` 后为最后一次提交的候选库）。
    pub fn library(&self) -> &AssetLibrary {
        &self.library
    }

    /// 当前已提交快照的内容指纹。
    pub fn fingerprint(&self) -> AssetFingerprint {
        self.fingerprint
    }

    /// 资产根路径（`new` 传入的原始形式）。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 清单相对路径（`new` 传入的原始形式）。
    pub fn manifest_path(&self) -> &Path {
        &self.manifest
    }

    /// 最近一次 `poll` 返回的错误；成功 `poll`（`Ok(None)` / `Ok(Some(_))`）或
    /// `commit` 后清空。
    pub fn last_error(&self) -> Option<&AssetError> {
        self.last_error.as_ref()
    }

    /// 轮询清单及引用文件是否变化并尝试重载。
    ///
    /// 返回值语义：
    /// - `Ok(None)`：内容指纹与已提交快照一致，无变化（清空 `last_error`）。
    /// - `Ok(Some(candidate))`：指纹变化且整体重载成功；**当前库不变**，调用方应用
    ///   候选成功后调用 [`AssetHotReload::commit`]。在 `commit` 之前再次 `poll` 仍会
    ///   返回指纹相同的候选。
    /// - `Err(error)`：指纹变化但重载失败（清单/文件缺失、越界、JSON/PNG/GLB 错误、
    ///   闭环失败等）；当前库与已提交指纹保持不变，`error` 同时记录到
    ///   [`AssetHotReload::last_error`]。指纹快照不更新，下次 `poll` 会继续重试。
    ///
    /// 每次调用都会完整读取并哈希清单与全部引用文件（不依赖 mtime）。
    pub fn poll(&mut self) -> AssetResult<Option<ReloadCandidate>> {
        let fingerprint = compute_fingerprint(&self.root, &self.manifest);
        if fingerprint == self.fingerprint {
            self.last_error = None;
            return Ok(None);
        }
        match AssetManifest::load_under(&self.root, &self.manifest) {
            Ok(library) => {
                self.last_error = None;
                Ok(Some(ReloadCandidate {
                    library,
                    fingerprint,
                }))
            }
            Err(error) => {
                self.last_error = Some(error.clone());
                Err(error)
            }
        }
    }

    /// 提交候选：把当前库与指纹快照替换为候选携带的新库与新指纹。
    ///
    /// 应在候选库已成功应用到渲染后端之后调用；若应用失败则不要提交，丢弃候选即可，
    /// 旧库与旧指纹保持不变，下次 `poll` 会再次给出候选。
    pub fn commit(&mut self, candidate: ReloadCandidate) {
        self.library = candidate.library;
        self.fingerprint = candidate.fingerprint;
        self.last_error = None;
    }
}

/// FNV-1a 64 增量哈希。
#[derive(Debug, Clone, Copy)]
struct Fnv1a64(u64);

impl Fnv1a64 {
    const fn new() -> Self {
        Self(FNV_OFFSET_BASIS)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
    }

    fn update_u8(&mut self, value: u8) {
        self.update(&[value]);
    }

    fn update_u64(&mut self, value: u64) {
        self.update(&value.to_le_bytes());
    }

    /// 写入长度前缀（u64 小端）+ 原始字节，避免拼接歧义。
    fn update_bytes(&mut self, bytes: &[u8]) {
        self.update_u64(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        self.update(bytes);
    }

    /// 写入错误标记（用有界的 `Display` 文本区分错误类别/参数）。
    fn update_error(&mut self, error: &AssetError) {
        self.update_bytes(error.to_string().as_bytes());
    }

    const fn finish(self) -> u64 {
        self.0
    }
}

/// 计算清单及引用文件的内容指纹；不会失败，错误/缺失状态以标记形式计入。
fn compute_fingerprint(root: &Path, manifest_relative: &Path) -> AssetFingerprint {
    let mut hasher = Fnv1a64::new();
    hasher.update(FINGERPRINT_DOMAIN);

    let manifest = match resolve_under_root(root, manifest_relative)
        .and_then(|resolved| read_file_capped(&resolved, AssetManifest::MAX_JSON_BYTES as u64))
    {
        Ok(bytes) => {
            hasher.update_u8(TAG_MANIFEST_OK);
            hasher.update_bytes(&bytes);
            parse_manifest_for_references(&bytes)
        }
        Err(error) => {
            hasher.update_u8(TAG_MANIFEST_ERROR);
            hasher.update_error(&error);
            None
        }
    };

    let Some(manifest) = manifest else {
        hasher.update_u8(TAG_REFS_UNPARSED);
        return AssetFingerprint(hasher.finish());
    };

    hasher.update_u8(TAG_REFS_PARSED);
    for entry in &manifest.textures {
        fingerprint_file(
            &mut hasher,
            root,
            TAG_TEXTURE_REF,
            entry.id,
            &entry.path,
            TextureLimits::DEFAULT_MAX_TOTAL_BYTES,
        );
    }
    for entry in &manifest.models {
        fingerprint_file(
            &mut hasher,
            root,
            TAG_MODEL_REF,
            entry.id,
            &entry.path,
            ModelLimits::DEFAULT_MAX_FILE_BYTES,
        );
    }
    AssetFingerprint(hasher.finish())
}

/// 仅用于发现引用条目：解析但不做语义校验（语义错误会在重载时报出；清单字节本身
/// 已计入指纹）。条目数超过清单上限时放弃枚举，保证每次 `poll` 的工作量有界。
fn parse_manifest_for_references(bytes: &[u8]) -> Option<AssetManifest> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let manifest: AssetManifest = serde_json::from_str(text).ok()?;
    if manifest.textures.len() > AssetManifest::MAX_TEXTURES
        || manifest.models.len() > AssetManifest::MAX_MODELS
        || manifest.materials.len() > AssetManifest::MAX_MATERIALS
    {
        return None;
    }
    Some(manifest)
}

fn fingerprint_file(
    hasher: &mut Fnv1a64,
    root: &Path,
    kind: u8,
    id: u64,
    relative: &str,
    max_bytes: u64,
) {
    hasher.update_u8(kind);
    hasher.update_u64(id);
    hasher.update_bytes(relative.as_bytes());
    let read = resolve_under_root(root, Path::new(relative))
        .and_then(|resolved| read_file_capped(&resolved, max_bytes));
    match read {
        Ok(bytes) => {
            hasher.update_u8(TAG_FILE_OK);
            hasher.update_bytes(&bytes);
        }
        Err(error) => {
            hasher.update_u8(TAG_FILE_ERROR);
            hasher.update_error(&error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Fnv1a64;

    #[test]
    fn fnv1a64_matches_reference_vectors() {
        assert_eq!(Fnv1a64::new().finish(), 0xcbf2_9ce4_8422_2325);

        let mut hasher = Fnv1a64::new();
        hasher.update(b"a");
        assert_eq!(hasher.finish(), 0xaf63_dc4c_8601_ec8c);

        let mut hasher = Fnv1a64::new();
        hasher.update(b"foobar");
        assert_eq!(hasher.finish(), 0x8594_4171_f739_67e8);

        // 单字节分次写入与整段写入等价。
        let mut split = Fnv1a64::new();
        for byte in b"foobar" {
            split.update(&[*byte]);
        }
        assert_eq!(split.finish(), hasher.finish());
    }
}

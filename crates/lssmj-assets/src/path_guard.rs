//! 资产根目录约束（词法 + canonicalize 双重校验）。
//!
//! 防御目标：拒绝空路径、绝对路径（含 Windows 盘符前缀）、任何 `..` 组件，
//! 以及 canonicalize 后落在资产根之外的符号链接。允许指向根内的符号链接。
//!
//! 已知边界：本模块不防御“检查与打开之间”的并发写者（TOCTOU）。
//! 若资产根可被不可信进程并发修改，需要额外的句柄级校验（本 crate 不提供）。

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::error::{AssetError, AssetResult};

/// 将 `relative` 解析为 `root` 之下的真实文件路径。
///
/// 成功时返回 canonicalize 后的绝对路径，保证：
/// 1. `relative` 非空且为相对路径（词法上拒绝 `Prefix`/`RootDir`）；
/// 2. 不含 `..` 组件（即使 `..` 后仍留在根内也拒绝，保持保守）；
/// 3. `root` 存在且为目录；
/// 4. 目标经 canonicalize 后仍以 canonical 的 `root` 为前缀（阻止符号链接逃逸）。
///
/// 错误：空路径 [`AssetError::EmptyPath`]、绝对路径 [`AssetError::AbsolutePath`]、
/// `..` 或越界 [`AssetError::PathEscape`]、根不可用 [`AssetError::RootUnavailable`]、
/// 文件不存在 [`AssetError::FileNotFound`]，其余 I/O 错误为 [`AssetError::Io`]。
pub fn resolve_under_root(root: &Path, relative: &Path) -> AssetResult<PathBuf> {
    if relative.as_os_str().is_empty() {
        return Err(AssetError::EmptyPath);
    }
    if relative.is_absolute() {
        return Err(AssetError::AbsolutePath);
    }
    for component in relative.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => return Err(AssetError::AbsolutePath),
            Component::ParentDir => return Err(AssetError::PathEscape),
            Component::CurDir | Component::Normal(_) => {}
        }
    }

    let canonical_root = fs::canonicalize(root).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => AssetError::RootUnavailable,
        kind => AssetError::Io { kind },
    })?;
    if !canonical_root.is_dir() {
        return Err(AssetError::RootUnavailable);
    }

    let candidate = canonical_root.join(relative);
    let canonical_file = fs::canonicalize(&candidate).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => AssetError::FileNotFound,
        kind => AssetError::Io { kind },
    })?;
    if !canonical_file.starts_with(&canonical_root) {
        return Err(AssetError::PathEscape);
    }
    Ok(canonical_file)
}

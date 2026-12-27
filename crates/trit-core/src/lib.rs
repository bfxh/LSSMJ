//! `trit-core` 的最小 vendored 子集：只包含 LSSMJ `gauss2mesh` 用到的三值符号场。
//!
//! 原依赖是工作区外的同级仓 `../../../trit-cap/crates/trit-core`，CI 与独立克隆
//! 都拿不到它；这里把 `signfield` 所需 API 收进仓库，保证构建可复现。

pub mod signfield;

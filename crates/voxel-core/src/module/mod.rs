//! 模块定义（V3：兼容 Block 规则块 + Cells 形状各异）。
//!
//! 2026-10-11 按域拆四只（原 505 生产行，白名单到期条款；代行裁决 68）：
//! `mount` 六面/类别/挂点互认掩码/连接点/占用形状 · `stats` 驱动与减伤数据 ·
//! `def` ModuleDef 字段表 + 注册标准检查 · `tests` 同域测试。
//! 符号面不变：外部一律走 `crate::module::*`。

pub use crate::grid::Vec3i;

mod def;
mod mount;
mod stats;
#[cfg(test)]
mod tests;

pub use def::*;
pub use mount::*;
pub use stats::*;

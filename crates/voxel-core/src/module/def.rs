//! [`ModuleDef`]：字段表 + validate / check_global / check_category / check_standards
//! 注册标准，含标准约束 S1 形状连通性。

use serde::{Deserialize, Serialize};

use crate::grid::Vec3i;

use super::mount::{Category, MountPoint, Shape};
use super::stats::{ArmorDef, DriveDef};

/// 模块定义
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleDef {
    pub id: String,
    pub name: String,
    pub corp: String,
    /// 引擎类别（可省略 = Structure；mod 自定义分组走 tags + MountMask tags 臂）
    #[serde(default)]
    pub category: Category,
    pub mass: f32,
    pub hp: u32,
    pub shape: Shape,
    #[serde(default)]
    pub mount_points: Vec<MountPoint>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// 可选 GLB 模型路径（assets 相对路径，如 "models/nexus.b.glb"）；None = 程序化 cube
    #[serde(default)]
    pub model_path: Option<String>,
    /// 建造价值（经济系统，阶段9）：出售该模块入账的资金数；旧数据缺省 0
    /// （可出售但零收益——数据作者显式定价）
    #[serde(default)]
    pub value: u32,
    /// 可选脚本名（经济/玩法钩子，阶段9）：指向 mod 包 scripts/<名>.rhai，
    /// 服务端在 placed/removed/damaged 事件时调用同名钩子函数；None = 无脚本
    #[serde(default)]
    pub script: Option<String>,
    /// 驱动数据（阶段14）：该模块作为推进源的贡献；None = 非推进模块。
    /// 旧数据缺省 None——纯轮式载具行为零变化（向后兼容）。
    #[serde(default)]
    pub drive: Option<DriveDef>,
    /// 伤害规则数据（阶段16）：该模块的受伤减免乘数；None = 全额受伤。
    /// 旧数据缺省 None——行为零变化（向后兼容）。
    #[serde(default)]
    pub armor: Option<ArmorDef>,
}

impl ModuleDef {
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty() || !self.id.contains('.') {
            return Err(format!("id 非法: {:?}", self.id));
        }
        let cells = self.shape.local_cells();
        if cells.is_empty() {
            return Err("shape 无占用格".into());
        }
        if cells.len() > 4096 {
            return Err("占用格超上限".into());
        }
        // mass<=0 会让 compound 质心除零变 NaN，污染整个物理世界——在数据入口拦死
        if !self.mass.is_finite() || self.mass <= 0.0 {
            return Err(format!("mass 必须为有限正数: {}", self.mass));
        }
        let occupied: std::collections::HashSet<Vec3i> = cells.iter().copied().collect();
        for mp in &self.mount_points {
            if !self.shape.contains_local(mp.cell) {
                return Err(format!("挂点 {:?} 在形状外", mp.cell));
            }
            if occupied.contains(&mp.face.neighbor(mp.cell)) {
                return Err(format!("挂点 {:?}/{:?} 位于模块内部", mp.cell, mp.face));
            }
            if mp.strength <= 0.0 {
                return Err("挂点强度必须 > 0".into());
            }
        }
        Ok(())
    }

    /// 武器属性读取（阶段17，裁决㉝）：tags 里 `wpn:key:value` 的 value。
    /// 四键：`damage`（单发伤害）/ `rate`（每秒发次）/ `range`（射程）/
    /// `speed`（弹速，客户端弹道表现预留，权威结算不消费）。
    /// 无该键 / 数值段非法 → None——调用方决定缺省语义。
    pub fn wpn(&self, key: &str) -> Option<f32> {
        Self::tag_num(&self.tags, "wpn", key)
    }

    /// `ns:key:value` 标签数值解析共用体（wpn 等命名空间同一设计语言）
    fn tag_num(tags: &[String], ns: &str, key: &str) -> Option<f32> {
        tags.iter().find_map(|t| {
            let rest = t.strip_prefix(ns)?;
            let rest = rest.strip_prefix(':')?;
            let (k, v) = rest.split_once(':')?;
            if k != key {
                return None;
            }
            v.parse::<f32>().ok()
        })
    }

    /// 全局硬约束：hp/mass 上限、model_path 约定、武器 wpn: 声明合法
    fn check_global(&self) -> Result<(), String> {
        if self.hp == 0 || self.hp > 100_000 {
            return Err(format!("HP 必须在 1..=100000: {}", self.hp));
        }
        if !self.mass.is_finite() || self.mass > 5000.0 {
            return Err(format!("mass 上限 5000: {}", self.mass));
        }
        if let Some(d) = &self.drive {
            d.validate()
                .map_err(|e| format!("{e} (模块 {})", self.id))?;
        }
        if let Some(a) = &self.armor {
            a.validate()
                .map_err(|e| format!("{e} (模块 {})", self.id))?;
        }
        if let Some(p) = &self.model_path
            && (p.is_empty() || (!p.starts_with("models/") && !p.starts_with("thumbnails/")))
        {
            return Err(format!("model_path 应为 assets 相对路径 models/*: {:?}", p));
        }
        for tag in &self.tags {
            if let Some(v) = tag.strip_prefix("wpn:") {
                let parts: Vec<&str> = v.split(':').collect();
                if parts.len() != 2 {
                    return Err(format!("武器声明格式应为 wpn:key:value: {:?}", tag));
                }
                if !["damage", "rate", "range", "speed"].contains(&parts[0]) {
                    return Err(format!(
                        "未知武器属性 wpn:{}（合法: damage/rate/range/speed）",
                        parts[0]
                    ));
                }
                let num: f32 = parts[1]
                    .parse()
                    .map_err(|_| format!("wpn 数值非法: {:?}", tag))?;
                if !num.is_finite() || num < 0.0 {
                    return Err(format!("wpn 数值必须非负有限: {:?}", tag));
                }
            }
        }
        Ok(())
    }

    /// 玩家语言判据（SPEC-DESIGN-RULES §1.2#1，数据侧单源在 `crate::lang`）：
    /// id 与展示名都是 mod 作者写的、会直接进建造菜单的字，装载时一次判掉。
    fn check_player_language(&self) -> Result<(), String> {
        crate::lang::check_player_language("模块 id", &self.id)?;
        crate::lang::check_player_language("模块名", &self.name)
    }

    /// 分类专属标准（docs/STANDARDS.md 的代码化执行；注册前强制）
    fn check_category(&self) -> Result<(), String> {
        let cells = self.shape.local_cells();
        match self.category {
            // 轮胎标准：单格、只接结构/驾驶舱。
            // Top 挂点允许（轮子底挂在结构下方时，连接判定需要轮的 Top 挂点
            // 与结构 Bottom 挂点互认——旧规则禁 Top 挂点导致轮子只能侧挂，
            // "轮子没有一个东西挂着"的规则层根因）；叠轮由"只接 结构/驾驶舱"
            // 的 accepts 天然挡住（轮类被拒）。
            Category::Wheel => {
                if cells.len() != 1 {
                    return Err("轮胎标准: 必须恰好 1 格".into());
                }
                for mp in &self.mount_points {
                    if !mp.accepts.accepts(Category::Structure, &[])
                        && !mp.accepts.accepts(Category::Cab, &[])
                    {
                        return Err("轮胎标准: 轮子只接受 结构/驾驶舱 连接".into());
                    }
                }
                if !(1.0..=30.0).contains(&self.mass) {
                    return Err(format!("轮胎标准: mass 应在 1..30 ({})", self.mass));
                }
            }
            // 驾驶舱标准：小体量高血量
            Category::Cab => {
                if cells.len() > 8 {
                    return Err("驾驶舱标准: 占格 ≤ 8".into());
                }
                if self.hp < 200 {
                    return Err(format!("驾驶舱标准: HP ≥ 200 ({})", self.hp));
                }
                if !self
                    .mount_points
                    .iter()
                    .any(|mp| mp.accepts.accepts(Category::Structure, &[]))
                {
                    return Err("驾驶舱标准: 至少一个挂点接受结构块".into());
                }
                if !(5.0..=200.0).contains(&self.mass) {
                    return Err(format!("驾驶舱标准: mass 应在 5..200 ({})", self.mass));
                }
            }
            // 武器标准：有外向挂点、只装到结构/驾驶舱；数值声明走 wpn: 标签
            Category::Weapon => {
                if self.mount_points.is_empty() {
                    return Err("武器标准: 至少 1 个挂点".into());
                }
                if !self.mount_points.iter().any(|mp| {
                    mp.accepts.accepts(Category::Structure, &[])
                        || mp.accepts.accepts(Category::Cab, &[])
                }) {
                    return Err("武器标准: 武器只安装到 结构/驾驶舱".into());
                }
                if !(1.0..=100.0).contains(&self.mass) {
                    return Err(format!("武器标准: mass 应在 1..100 ({})", self.mass));
                }
            }
            Category::Engine => {
                if self.mass < 5.0 {
                    return Err(format!("引擎标准: mass ≥ 5 ({})", self.mass));
                }
                if self.mount_points.is_empty() {
                    return Err("引擎标准: 至少 1 个挂点".into());
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// 注册前完整标准检查：基础几何 + 全局域 + 分类专属 + 形状连通性
    pub fn check_standards(&self) -> Result<(), String> {
        self.validate()?;
        self.check_global()?;
        self.check_player_language()?;
        self.check_category()?;
        check_connected(&self.shape.local_cells())?;
        Ok(())
    }
}

/// 标准约束 S1：形状自身必须 6 向连通（断开的拼图 → 渲染/碰撞视觉漂移分离）
fn check_connected(cells: &[Vec3i]) -> Result<(), String> {
    use std::collections::HashSet;
    let set: HashSet<Vec3i> = cells.iter().copied().collect();
    let start = cells.first().copied().unwrap(); // PANIC-OK: 不变量——形状校验拒绝零维（dims 任一为 0 即拒），cells 非空
    let mut seen: HashSet<Vec3i> = std::iter::once(start).collect();
    let mut stack = vec![start];
    while let Some(c) = stack.pop() {
        for d in [
            Vec3i(1, 0, 0),
            Vec3i(-1, 0, 0),
            Vec3i(0, 1, 0),
            Vec3i(0, -1, 0),
            Vec3i(0, 0, 1),
            Vec3i(0, 0, -1),
        ] {
            let n = c + d;
            if set.contains(&n) && seen.insert(n) {
                stack.push(n);
            }
        }
    }
    if seen.len() != cells.len() {
        return Err(format!(
            "形状必须连通: {} 格中仅 {} 格可达",
            cells.len(),
            seen.len()
        ));
    }
    Ok(())
}

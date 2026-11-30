//! 格坐标类型（从 `module.rs` 拆出：AUDIT-V2 P1-4 的格→世界换算真源在此，
//! 挂在模块定义文件里会让那只上帝对象继续长）。

use serde::{Deserialize, Serialize};

/// 整数三维坐标（格坐标）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub struct Vec3i(pub i32, pub i32, pub i32);

impl Vec3i {
    /// 格中心（几何约定：格 (i,j,k) 占 [i,i+1]×[j,j+1]×[k,k+1] ⇒ 中心 = 坐标 + 0.5）。
    /// 全仓唯一的格→世界换算落点：任何渲染/物理侧要格中心一律走这里，
    /// 不再各自手抄 `+ 0.5`（AUDIT-V2 P1-4）。
    pub fn center(self) -> [f32; 3] {
        [
            self.0 as f32 + 0.5,
            self.1 as f32 + 0.5,
            self.2 as f32 + 0.5,
        ]
    }
}

impl std::ops::Add for Vec3i {
    type Output = Vec3i;
    fn add(self, o: Vec3i) -> Vec3i {
        Vec3i(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
}
impl std::ops::Sub for Vec3i {
    type Output = Vec3i;
    fn sub(self, o: Vec3i) -> Vec3i {
        Vec3i(self.0 - o.0, self.1 - o.1, self.2 - o.2)
    }
}

//! 引擎接口契约：自研渲染器只要实现 `RenderBackend`，就能吃 `RenderPlan`。
//!
//! 这是"拆 bevy"的落点：游戏侧不再直接操作引擎的灯光/雾/材质，而是
//! 每帧产出 `RenderPlan` + 一次性上传材质表；后端负责把它变成资源。
//!
//! 契约只要求两个动作：
//! 1. `apply_plan`：按计划落实本帧的全局项（光照、雾、调色、后处理开关、阴影）；
//! 2. `upload_material`：把一套 `MatParams` 变成后端的材质句柄。
//!
//! 网格、纹理、命令缓冲、GPU 资源生命周期**不在契约里**——那是后端自己的事。

use crate::materials::{MatKey, MatParams, build_material};
use crate::plan::RenderPlan;

/// 后端必须实现的两个动作。
pub trait RenderBackend {
    /// 材质句柄（自研引擎可以是索引、`Arc<GpuMaterial>`、槽位号……）
    type Material;

    /// 落实一帧的全局渲染状态。实现方应按字段与上一帧做差，只改变化的项。
    fn apply_plan(&mut self, plan: &RenderPlan);

    /// 上传一套材质参数，返回句柄。同一 `key` 重复上传应复用/覆盖，不要每帧新建。
    fn upload_material(&mut self, key: MatKey, params: &MatParams) -> Self::Material;

    /// 释放材质句柄（默认空实现：有的后端靠代际回收）
    fn release_material(&mut self, _handle: Self::Material) {}
}

/// 一套默认材质表：启动时上传一遍，之后场景只按 `MatKey` 取句柄。
///
/// 带参数的 key（`Highlight` / `GridFrame` / `Ghost`）给代表值，运行期按需换参数。
pub fn material_table() -> Vec<(MatKey, MatParams)> {
    let keys = [
        MatKey::Terrain,
        MatKey::Cab,
        MatKey::Structure,
        MatKey::Engine,
        MatKey::Wheel,
        MatKey::Weapon,
        MatKey::FuelTank,
        MatKey::Light,
        MatKey::Water,
        MatKey::Damaged,
        MatKey::Highlight(true),
        MatKey::Highlight(false),
        MatKey::GridFrame(true),
        MatKey::GridFrame(false),
    ];
    keys.into_iter()
        .map(|k| (k, build_material(k)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::key_for_category;
    use voxel_core::module::Category;

    /// 七个模块类别都必须能在默认材质表里找到对应 key——否则装出来的车有一部分是白模
    #[test]
    fn every_category_has_a_material() {
        let table = material_table();
        for cat in [
            Category::Structure,
            Category::Wheel,
            Category::Cab,
            Category::Engine,
            Category::Weapon,
            Category::FuelTank,
            Category::Light,
        ] {
            let k = key_for_category(cat);
            assert!(
                table.iter().any(|(key, _)| *key == k),
                "类别 {cat:?} → {k:?} 不在材质表里"
            );
        }
    }

    /// 材质表里全是合法数值：没有 NaN、没有负值、透射/折射在物理范围内
    #[test]
    fn material_table_is_finite_and_physical() {
        for (key, p) in material_table() {
            for v in [
                p.alpha,
                p.metallic,
                p.perceptual_roughness,
                p.reflectance,
                p.clearcoat,
                p.specular_transmission,
                p.thickness,
                p.ior,
            ] {
                assert!(v.is_finite() && v >= 0.0, "{key:?} 出现非法数值 {v}");
            }
            assert!((0.0..=1.0).contains(&p.metallic), "{key:?} 金属度越界");
            assert!((0.0..=1.0).contains(&p.perceptual_roughness), "{key:?} 粗糙度越界");
            assert!(p.ior >= 1.0, "{key:?} 折射率低于 1");
            assert!(
                (0.0..=1.0).contains(&p.alpha),
                "{key:?} 不透明度越界"
            );
        }
    }

    /// 灯与水面这两类必须"像现实"的关键项：灯要过 1 才被 Bloom 咬，水要走物理透射
    #[test]
    fn light_and_water_have_the_real_bits() {
        let light = build_material(MatKey::Light);
        assert!(
            light.emissive.iter().any(|c| *c > 1.0),
            "灯牌自发光必须过 1（否则 Bloom 咬不到）"
        );
        let water = build_material(MatKey::Water);
        assert!(water.specular_transmission > 0.0, "水必须走屏幕空间透射");
        assert!(water.thickness > 0.0, "水必须有厚度");
        assert!((water.ior - 1.333).abs() < 1e-3, "水折射率应为 1.333");
        assert!(water.attenuation_distance > 0.0, "水必须有吸收距离");
    }
}
